//! 内存 holder：按命令持有匿名页；每 tick 读自身 RSS，缺多少补 touch 多少（定案 H2）。

use std::io::{self, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::lines::Line;
use super::region::HoldRegion;

/// Linux：内存紧张时第一个被 OOM 杀，不误伤业务（架构说明 §4.4）。
pub const OOM_SCORE_ADJ: i32 = 1000;
const MIB: u64 = 1 << 20;

/// holder 每个 tick 向 stdout 回报一行。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HolderReport {
    pub resident: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HolderExit {
    /// stdin 关闭：父进程不在了，或不再需要持有。
    TargetGone,
    HeartbeatLost,
    /// 申请不到内存。交给守护进程按定案 M1 处理。
    Failed,
}

#[derive(Deserialize)]
struct TargetFrame {
    target_bytes: u64,
}

/// 驻留量比持有量少多少才补 touch。RSS 的统计粒度与瞬时回收都会带来小幅波动，不为之补页。
pub fn refill_tolerance(held_bytes: u64) -> u64 {
    (held_bytes / 50).max(MIB)
}

/// 本 tick 需要补 touch 的字节数。
pub fn refill_plan(resident: u64, target: u64) -> u64 {
    if resident + refill_tolerance(target) < target {
        target - resident
    } else {
        0
    }
}

/// holder 用到的内存操作。`HoldRegion` 是真实实现，测试用假实现。
pub trait ResidentMemory {
    fn bytes(&self) -> u64;
    fn resize(&mut self, target_bytes: u64) -> io::Result<u64>;
    fn touch(&mut self, count: u64) -> u64;
    fn resident_bytes(&self) -> u64;
}

impl ResidentMemory for HoldRegion {
    fn bytes(&self) -> u64 {
        HoldRegion::bytes(self)
    }

    fn resize(&mut self, target_bytes: u64) -> io::Result<u64> {
        HoldRegion::resize(self, target_bytes)
    }

    fn touch(&mut self, count: u64) -> u64 {
        HoldRegion::touch(self, count)
    }

    fn resident_bytes(&self) -> u64 {
        HoldRegion::resident_bytes(self)
    }
}

/// 一个 tick：先把持有量调到命令值，再看实际驻留量缺多少、补 touch 多少。返回 (持有量, 驻留量)。
pub fn tick(region: &mut dyn ResidentMemory, target_bytes: u64) -> io::Result<(u64, u64)> {
    region.resize(target_bytes)?;
    let missing = refill_plan(region.resident_bytes(), region.bytes());
    region.touch(missing);
    Ok((region.bytes(), region.resident_bytes()))
}

/// 主循环。stdin 每行一个 `{"target_bytes": N}`，每 tick 向 stdout 回报一行 `{"resident": R}`。
/// 任何一行都算心跳；`heartbeat_timeout` 内没有任何帧就自退。
pub fn run_holder(
    region: &mut dyn ResidentMemory,
    control: &Receiver<Line>,
    output: &mut dyn Write,
    tick_every: Duration,
    heartbeat_timeout: Duration,
) -> HolderExit {
    let mut target_bytes = 0;
    let mut last_frame = Instant::now();
    let mut last_tick = Instant::now();
    loop {
        let wait = tick_every.saturating_sub(last_tick.elapsed());
        match control.recv_timeout(wait) {
            Ok(Line::Eof) | Err(RecvTimeoutError::Disconnected) => return HolderExit::TargetGone,
            Ok(Line::Data(text)) => {
                if let Ok(frame) = serde_json::from_str::<TargetFrame>(&text) {
                    target_bytes = frame.target_bytes;
                }
                last_frame = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if last_tick.elapsed() < tick_every {
            continue;
        }
        last_tick = Instant::now();
        if last_frame.elapsed() > heartbeat_timeout {
            return HolderExit::HeartbeatLost;
        }
        let (_, resident) = match tick(region, target_bytes) {
            Ok(report) => report,
            Err(e) => {
                eprintln!("resguard: 内存操作失败：{e}");
                return HolderExit::Failed;
            }
        };
        // stdout 写不出去说明父进程已经不在了
        if writeln!(output, "{}", HolderReport { resident }).is_err() {
            return HolderExit::TargetGone;
        }
    }
}

impl std::fmt::Display for HolderReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            serde_json::to_string(self).unwrap_or_else(|_| "{\"resident\":0}".into())
        )
    }
}

/// Linux：把本进程的 `oom_score_adj` 抬到 1000。其他平台没有这个机制，直接成功。
#[cfg(target_os = "linux")]
pub fn apply_oom_score_adj() -> io::Result<()> {
    std::fs::write("/proc/self/oom_score_adj", OOM_SCORE_ADJ.to_string())
}

#[cfg(not(target_os = "linux"))]
pub fn apply_oom_score_adj() -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::lines::spawn_line_reader;
    use std::net::TcpStream;
    use std::time::Duration;

    const MIB: u64 = 1 << 20;

    /// 跨平台的管道对：回环 TCP（unix 的 UnixStream 在 Windows 上没有对应物）。
    fn pipe_pair() -> (TcpStream, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let writer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (reader, _) = listener.accept().unwrap();
        (writer, reader)
    }

    /// 假的内存区：只记账，不真的申请内存。
    #[derive(Default)]
    struct FakeRegion {
        bytes: u64,
        resident: u64,
        touched: u64,
    }

    impl ResidentMemory for FakeRegion {
        fn bytes(&self) -> u64 {
            self.bytes
        }

        fn resize(&mut self, target_bytes: u64) -> std::io::Result<u64> {
            self.bytes = target_bytes;
            self.resident = self.resident.min(target_bytes);
            Ok(self.bytes)
        }

        fn touch(&mut self, count: u64) -> u64 {
            self.touched += count;
            self.resident = (self.resident + count).min(self.bytes);
            count
        }

        fn resident_bytes(&self) -> u64 {
            self.resident
        }
    }

    /// 什么都申请不到的内存区。
    struct FaultyRegion;

    impl ResidentMemory for FaultyRegion {
        fn bytes(&self) -> u64 {
            0
        }

        fn resize(&mut self, _target_bytes: u64) -> std::io::Result<u64> {
            Err(std::io::Error::other("mmap 失败"))
        }

        fn touch(&mut self, _count: u64) -> u64 {
            0
        }

        fn resident_bytes(&self) -> u64 {
            0
        }
    }

    #[test]
    fn refill_only_covers_the_missing_pages() {
        // 命令 1 GiB、驻留 600 MiB：容差约 20 MiB（持有量的 2%），缺口 424 MiB
        assert_eq!(refill_plan(600 * MIB, 1024 * MIB), 424 * MIB);
        assert_eq!(refill_plan(1010 * MIB, 1024 * MIB), 0, "容差之内不补");
        assert_eq!(refill_plan(0, 0), 0);
    }

    #[test]
    fn a_tick_resizes_then_fills_only_what_is_missing() {
        let mut region = FakeRegion::default();
        assert_eq!(
            tick(&mut region, 1024 * MIB).unwrap(),
            (1024 * MIB, 1024 * MIB)
        );
        // 400 MiB 被换出
        region.resident = 600 * MIB;
        region.touched = 0;
        assert_eq!(
            tick(&mut region, 1024 * MIB).unwrap(),
            (1024 * MIB, 1024 * MIB)
        );
        assert_eq!(region.touched, 424 * MIB, "只补缺的页（定案 H2）");
        region.touched = 0;
        assert_eq!(
            tick(&mut region, 256 * MIB).unwrap(),
            (256 * MIB, 256 * MIB)
        );
        assert_eq!(region.touched, 0, "释放不需要 touch");
    }

    #[test]
    fn the_holder_follows_targets_from_stdin_and_reports_residency() {
        let (mut writer, reader) = pipe_pair();
        writer
            .write_all(b"{\"target_bytes\":1048576}\n{\"target_bytes\":2097152}\n")
            .unwrap();
        let closer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            drop(writer);
        });
        let control = spawn_line_reader(reader);
        let mut output = Vec::new();
        let exit = run_holder(
            &mut FakeRegion::default(),
            &control,
            &mut output,
            Duration::from_millis(5),
            Duration::from_secs(5),
        );
        closer.join().unwrap();
        assert_eq!(exit, HolderExit::TargetGone);
        let reports: Vec<HolderReport> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).expect("报告应是 JSON"))
            .collect();
        assert!(!reports.is_empty(), "stdin 关闭之前应至少上报一次");
        assert!(
            reports.iter().all(|r| r.resident == 2 * 1024 * 1024),
            "{reports:?}"
        );
    }

    #[test]
    fn the_holder_exits_when_heartbeats_stop() {
        let (writer, reader) = pipe_pair();
        let control = spawn_line_reader(reader);
        let mut output = Vec::new();
        let exit = run_holder(
            &mut FakeRegion::default(),
            &control,
            &mut output,
            Duration::from_millis(10),
            Duration::from_millis(50),
        );
        assert_eq!(exit, HolderExit::HeartbeatLost);
        drop(writer);
    }

    #[test]
    fn a_failed_memory_operation_ends_the_holder() {
        let (mut writer, reader) = pipe_pair();
        writer.write_all(b"{\"target_bytes\":1048576}\n").unwrap();
        let control = spawn_line_reader(reader);
        let mut output = Vec::new();
        let exit = run_holder(
            &mut FaultyRegion,
            &control,
            &mut output,
            Duration::from_millis(5),
            Duration::from_secs(5),
        );
        assert_eq!(exit, HolderExit::Failed);
        assert!(output.is_empty(), "出错时不回报驻留量");
        drop(writer);
    }

    #[test]
    fn a_real_region_grows_to_the_command_and_back_to_zero() {
        let mut region = HoldRegion::new(1024 * 1024, 0).unwrap();
        let (bytes, resident) = tick(&mut region, 3 * MIB).unwrap();
        assert_eq!(bytes, 3 * MIB);
        assert!(resident >= 3 * MIB, "新申请的页已 touch：{resident}");
        assert_eq!(tick(&mut region, 0).unwrap().0, 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_holder_is_first_in_line_for_the_oom_killer() {
        apply_oom_score_adj().unwrap();
        assert_eq!(
            std::fs::read_to_string("/proc/self/oom_score_adj")
                .unwrap()
                .trim(),
            "1000"
        );
    }
}
