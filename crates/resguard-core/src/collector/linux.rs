//! Linux 采集器：`/proc/stat` 两点差分、`/proc/meminfo`、`/proc/loadavg`、自有进程的 `/proc/<pid>/stat`。

use std::path::PathBuf;

use super::delta::{CpuDelta, ProcDelta};
use super::proc::{parse_loadavg, parse_meminfo, parse_pid_stat, parse_stat};
use super::{Collector, ProcIds, SampleResult};
use crate::model::Snapshot;

pub struct LinuxCollector {
    cpu: CpuDelta,
    procs: ProcDelta,
    clk_tck: u64,
    root: PathBuf,
}

impl LinuxCollector {
    pub fn new() -> Self {
        // SAFETY: sysconf 只读取系统常量。
        let clk_tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
        Self::with_root(PathBuf::from("/proc"), clk_tck)
    }

    /// 测试用：指定 proc 根目录与 `clk_tck`。
    pub fn with_root(root: PathBuf, clk_tck: u64) -> Self {
        Self {
            cpu: CpuDelta::new(),
            procs: ProcDelta::default(),
            clk_tck,
            root,
        }
    }

    fn read(&self, name: &str) -> Result<String, String> {
        std::fs::read_to_string(self.root.join(name)).map_err(|e| format!("/{name}: {e}"))
    }

    /// 自有进程的 CPU 时间（滴答）。进程刚好退出时文件已不存在：它不再贡献负载，按 0 计，不让整个采样失败。
    fn cpu_ticks(&self, pid: u32) -> u64 {
        let Ok(text) = self.read(&format!("{pid}/stat")) else {
            return 0;
        };
        parse_pid_stat(&text).map_or(0, |(utime, stime)| utime + stime)
    }
}

impl Default for LinuxCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl Collector for LinuxCollector {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult {
        match self.sample_inner(procs, now_ms) {
            Ok(result) => result,
            Err(message) => {
                // 失败后丢掉基线：下一次成功读取重新预热，不跨空档差分
                self.cpu = CpuDelta::new();
                self.procs = ProcDelta::default();
                SampleResult::Failed(message)
            }
        }
    }

    fn ncpu(&self) -> usize {
        // SAFETY: sysconf 只读取系统常量。
        unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as usize
    }
}

impl LinuxCollector {
    fn sample_inner(&mut self, procs: &ProcIds, now_ms: i64) -> Result<SampleResult, String> {
        let (aggregate, cores) = parse_stat(&self.read("stat")?).ok_or("stat: 没有 cpu 汇总行")?;
        let mem = parse_meminfo(&self.read("meminfo")?)
            .ok_or("meminfo: 缺少 MemTotal 或 MemAvailable")?;
        let loadavg = parse_loadavg(&self.read("loadavg")?).ok_or("loadavg: 格式无法解析")?;
        let unit_ms = 1000.0 / self.clk_tck as f64;
        let ncpu = cores.len().max(1);
        self.procs
            .retain(procs.workers.iter().copied().chain(procs.holder));
        let mut load_worker = 0.0;
        for pid in &procs.workers {
            let used = self.cpu_ticks(*pid);
            load_worker += self
                .procs
                .push(*pid, used, unit_ms, now_ms, ncpu)
                .unwrap_or(0.0);
        }
        let mut load_holder = 0.0;
        if let Some(pid) = procs.holder {
            let used = self.cpu_ticks(pid);
            load_holder = self
                .procs
                .push(pid, used, unit_ms, now_ms, ncpu)
                .unwrap_or(0.0);
        }
        let Some(cpu) = self.cpu.push(aggregate, cores, now_ms) else {
            return Ok(SampleResult::Warmup);
        };
        Ok(SampleResult::Data(Box::new(Snapshot {
            ts: now_ms,
            cpu_total: cpu.busy,
            cpu_iowait: cpu.iowait,
            cpu_cores: cpu.cores,
            mem_total: mem.mem_total,
            mem_used: mem.mem_total.saturating_sub(mem.mem_available),
            mem_available: mem.mem_available,
            swap_total: mem.swap_total,
            swap_used: mem.swap_used,
            loadavg1: loadavg.0,
            loadavg5: loadavg.1,
            loadavg15: loadavg.2,
            load_worker,
            load_holder,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT_T0: &str = "cpu  100 0 100 700 0 0 100 0 0 0\ncpu0 50 0 50 350 0 0 50 0 0 0\ncpu1 50 0 50 350 0 0 50 0 0 0\n";
    const STAT_T1: &str = "cpu  250 0 250 900 0 0 100 0 0 0\ncpu0 125 0 125 450 0 0 50 0 0 0\ncpu1 125 0 125 450 0 0 50 0 0 0\n";
    const MEMINFO: &str = "MemTotal:        2048000 kB\nMemAvailable:    1228800 kB\nSwapTotal:       1048576 kB\nSwapFree:         524288 kB\n";
    const LOADAVG: &str = "0.52 0.58 0.59 1/234 5678\n";
    const PID_T0: &str = "7 (worker) S 1 0 0 0 -1 0 0 0 0 0 100 0 0 0 20 0 1 0\n";
    const PID_T1: &str = "7 (worker) S 1 0 0 0 -1 0 0 0 0 0 110 0 0 0 20 0 1 0\n";

    fn fixture() -> (tempfile::TempDir, LinuxCollector) {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [
            ("stat", STAT_T0),
            ("meminfo", MEMINFO),
            ("loadavg", LOADAVG),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        std::fs::create_dir(dir.path().join("7")).unwrap();
        std::fs::write(dir.path().join("7").join("stat"), PID_T0).unwrap();
        let collector = LinuxCollector::with_root(dir.path().to_path_buf(), 100);
        (dir, collector)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn data(result: SampleResult) -> Snapshot {
        match result {
            SampleResult::Data(s) => *s,
            other => panic!("应产出数据，实际 {other:?}"),
        }
    }

    #[test]
    fn first_sample_is_warmup() {
        let (_dir, mut c) = fixture();
        assert_eq!(c.sample(&ProcIds::default(), 0), SampleResult::Warmup);
    }

    #[test]
    fn second_sample_produces_a_snapshot_from_the_interval() {
        let (dir, mut c) = fixture();
        c.sample(&ProcIds::default(), 0);
        std::fs::write(dir.path().join("stat"), STAT_T1).unwrap();
        let s = data(c.sample(&ProcIds::default(), 1000));
        assert!(close(s.cpu_total, 60.0));
        assert_eq!(s.cpu_cores.len(), 2);
        assert_eq!(s.ts, 1000);
        assert_eq!(s.mem_total, 2048000 * 1024);
        assert_eq!(s.mem_used, (2048000 - 1228800) * 1024);
        assert_eq!(s.swap_used, 524288 * 1024);
        assert!((s.loadavg1 - 0.52).abs() < 1e-6);
    }

    #[test]
    fn own_worker_cpu_is_reported_as_machine_percent() {
        // 10 个滴答 = 100 ms；100 ms / 1000 ms × 100% / 2 核 = 5%
        let (dir, mut c) = fixture();
        let procs = ProcIds {
            workers: vec![7],
            holder: None,
        };
        c.sample(&procs, 0);
        std::fs::write(dir.path().join("stat"), STAT_T1).unwrap();
        std::fs::write(dir.path().join("7").join("stat"), PID_T1).unwrap();
        let s = data(c.sample(&procs, 1000));
        assert!(close(s.load_worker, 5.0), "{}", s.load_worker);
    }

    #[test]
    fn a_vanished_child_counts_as_zero_instead_of_failing_the_sample() {
        let (dir, mut c) = fixture();
        let procs = ProcIds {
            workers: vec![999_999],
            holder: None,
        };
        c.sample(&procs, 0);
        std::fs::write(dir.path().join("stat"), STAT_T1).unwrap();
        let s = data(c.sample(&procs, 1000));
        assert!(close(s.load_worker, 0.0));
    }

    #[test]
    fn a_missing_system_file_fails_and_the_next_good_read_is_warmup() {
        let (dir, mut c) = fixture();
        c.sample(&ProcIds::default(), 0);
        std::fs::remove_file(dir.path().join("meminfo")).unwrap();
        match c.sample(&ProcIds::default(), 1000) {
            SampleResult::Failed(message) => assert!(message.contains("meminfo"), "{message}"),
            other => panic!("应报失败，实际 {other:?}"),
        }
        std::fs::write(dir.path().join("meminfo"), MEMINFO).unwrap();
        std::fs::write(dir.path().join("stat"), STAT_T1).unwrap();
        assert_eq!(c.sample(&ProcIds::default(), 2000), SampleResult::Warmup);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn real_proc_yields_a_plausible_snapshot() {
        let mut c = LinuxCollector::new();
        let procs = ProcIds {
            workers: vec![std::process::id()],
            holder: None,
        };
        assert_eq!(c.sample(&procs, 1_000), SampleResult::Warmup);
        // 让本测试线程忙 300 ms，自采样的 load_worker 才大于 0
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(300) {
            std::hint::black_box(start.elapsed());
        }
        let s = data(c.sample(&procs, 2_100));
        assert!((0.0..=100.0).contains(&s.cpu_total));
        assert!(!s.cpu_cores.is_empty());
        assert!(s.mem_total > 0 && s.mem_used <= s.mem_total);
        assert!(s.load_worker > 0.0, "忙循环 300 ms 后自身 CPU 应被统计到");
        assert!(c.ncpu() >= 1);
    }
}
