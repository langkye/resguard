//! 真正的 `resguard worker` 子进程（规格 §8：load 用真实 spawn 测）：按命令吃 CPU、报告驻留量、收不到心跳自退。
//!
//! 门控 unix：本文件按 unix 的 spawn/管道形态写；Windows 的真二进制覆盖在 `tests/windows_load.rs`
//! （worker 生命周期、Job Object 孤儿清理、采集器对拍）。
#![cfg(unix)]

use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use resguard_core::load::lines::{spawn_line_reader, Line};

const MIB: u64 = 1 << 20;

struct Worker(Option<Child>);

impl Worker {
    fn spawn(args: &[&str]) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_resguard"))
            .arg("worker")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("拉起 worker");
        Self(Some(child))
    }

    fn pid(&self) -> u32 {
        self.0.as_ref().expect("worker 还在").id()
    }

    fn stdin(&mut self) -> &mut ChildStdin {
        self.0
            .as_mut()
            .expect("worker 还在")
            .stdin
            .as_mut()
            .expect("stdin 已接通")
    }

    /// 关闭 stdin：对子进程来说就是"父进程不在了"。
    fn close_stdin(&mut self) {
        self.0.as_mut().expect("worker 还在").stdin.take();
    }

    /// 接管 stdout，放进读线程。
    fn stdout(&mut self) -> Receiver<Line> {
        let stdout = self
            .0
            .as_mut()
            .expect("worker 还在")
            .stdout
            .take()
            .expect("stdout 已接通");
        spawn_line_reader(stdout)
    }

    /// 最多等 `limit` 这么久让它自己退出；返回它的退出码。
    fn exit_code_within(&mut self, limit: Duration) -> Option<i32> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if let Some(status) = self
                .0
                .as_mut()
                .expect("worker 还在")
                .try_wait()
                .expect("查询 worker 状态")
            {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }

    /// 等它退出，返回 (退出码, 它用掉的 CPU 秒数)。
    fn finish(mut self) -> (i32, f64) {
        wait_and_measure(self.0.take().expect("worker 还在").id())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// 等子进程退出，返回 (退出码, CPU 秒数)。用 `wait4` 而不是 `Child::wait`：后者拿不到 rusage。
fn wait_and_measure(pid: u32) -> (i32, f64) {
    let mut status: libc::c_int = 0;
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 rusage 的合法初值
                                                                 // SAFETY: pid 是本测试拉起的子进程；status 与 usage 指向有效的缓冲区。
    let waited = unsafe { libc::wait4(pid as libc::pid_t, &mut status, 0, &mut usage) };
    assert_eq!(
        waited as u32,
        pid,
        "等待子进程失败：{}",
        std::io::Error::last_os_error()
    );
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    (
        libc::WEXITSTATUS(status),
        seconds(usage.ru_utime) + seconds(usage.ru_stime),
    )
}

/// 依次读 holder 的报告，直到 `accept` 认可；返回那个驻留量。最多等 15 秒。
/// holder 每 1 秒才回报一次，而且它的节拍比这边的等待起步晚：单次等满 1 秒没有报告是正常的，接着等。
/// 只有 holder 退出或报告通道断开才算失败。
fn wait_for_report(reports: &Receiver<Line>, accept: impl Fn(u64) -> bool) -> u64 {
    for _ in 0..15 {
        match reports.recv_timeout(Duration::from_secs(1)) {
            Ok(Line::Data(text)) => {
                let report: serde_json::Value = serde_json::from_str(&text).expect("报告是 JSON");
                let resident = report["resident"].as_u64().expect("报告里有 resident");
                if accept(resident) {
                    return resident;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Line::Eof) | Err(RecvTimeoutError::Disconnected) => {
                panic!("holder 退出或报告通道断开，没有等到符合条件的报告")
            }
        }
    }
    panic!("15 秒内没有等到符合条件的报告");
}

#[test]
fn a_cpu_worker_burns_roughly_the_granted_duty_and_leaves_when_stdin_closes() {
    let mut worker = Worker::spawn(&["--role", "cpu"]);
    let started = Instant::now();
    writeln!(worker.stdin(), "{{\"duty\":0.5}}").unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    // 规格说明 §7：worker 默认 nice 10
    // SAFETY: getpriority 只读取指定进程的优先级。
    assert_eq!(
        unsafe { libc::getpriority(libc::PRIO_PROCESS, worker.pid() as libc::id_t) },
        10
    );
    let wall = started.elapsed().as_secs_f64();
    worker.close_stdin();
    let (code, cpu) = worker.finish();
    let duty = cpu / wall;
    assert_eq!(code, 0);
    assert!(
        (0.35..=0.65).contains(&duty),
        "占空比 0.5 实测 {duty}（CPU {cpu:.2} s / 墙钟 {wall:.2} s）"
    );
}

#[test]
fn a_holder_reports_its_residency_and_releases_on_command() {
    let mut worker = Worker::spawn(&["--role", "mem", "--block-size", &(4 * MIB).to_string()]);
    let reports = worker.stdout();
    writeln!(worker.stdin(), "{{\"target_bytes\":{}}}", 32 * MIB).unwrap();
    let held = wait_for_report(&reports, |resident| resident >= 28 * MIB);
    assert!(held <= 64 * MIB, "持有 32 MiB 时驻留量 {held}");
    writeln!(worker.stdin(), "{{\"target_bytes\":0}}").unwrap();
    let released = wait_for_report(&reports, |resident| resident + 16 * MIB <= held);
    assert!(released < held, "释放后驻留量应明显下降：{released}");
    worker.close_stdin();
    assert_eq!(worker.finish().0, 0);
}

#[test]
fn a_worker_exits_by_itself_when_the_heartbeat_stops() {
    // 孤儿保护的心跳兜底（架构说明 §5）：占空比 0，只等心跳；10 秒收不到任何帧就自退
    let mut worker = Worker::spawn(&["--role", "cpu"]);
    writeln!(worker.stdin(), "{{\"duty\":0}}").unwrap();
    assert_eq!(
        worker.exit_code_within(Duration::from_secs(20)),
        Some(0),
        "心跳超时后应自己退出"
    );
}

#[test]
fn a_holder_without_a_block_size_refuses_to_run() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .args(["worker", "--role", "mem"])
        .output()
        .expect("拉起 worker");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--block-size"));
}
