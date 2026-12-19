//! 两点差分。纯逻辑：读数由调用方读入并传入。

use std::collections::HashMap;

use super::proc::{diff_percent, CpuTimes};

/// 一个采样区间的 CPU 利用率（百分比）。
#[derive(Debug, Clone, PartialEq)]
pub struct CpuSample {
    pub busy: f32,
    pub iowait: f32,
    pub cores: Vec<f32>,
}

/// `/proc/stat` 读数的两点差分状态。
#[derive(Debug, Default)]
pub struct CpuDelta {
    prev: Option<(CpuTimes, Vec<CpuTimes>, i64)>,
}

impl CpuDelta {
    pub fn new() -> Self {
        Self::default()
    }

    /// 推入一次读数。首个读数只记基线并返回 `None`（L2：首采样点不产出数据）。
    /// 核数变化、时间没有前进或总增量为 0 时同样只记基线。
    pub fn push(
        &mut self,
        aggregate: CpuTimes,
        cores: Vec<CpuTimes>,
        now_ms: i64,
    ) -> Option<CpuSample> {
        // 先把本次读数记为基线：之后的任何"不产出数据"都不会沿用旧基线
        let prev = self.prev.replace((aggregate, cores.clone(), now_ms))?;
        if prev.1.len() != cores.len() || now_ms <= prev.2 {
            return None;
        }
        let (busy, iowait) = diff_percent(&prev.0, &aggregate)?;
        let per_core = prev
            .1
            .iter()
            .zip(&cores)
            .map(|(p, c)| diff_percent(p, c).map(|d| d.0))
            .collect::<Option<Vec<_>>>()?;
        Some(CpuSample {
            busy,
            iowait,
            cores: per_core,
        })
    }

    pub fn reset(&mut self) {
        self.prev = None;
    }
}

/// 自有进程 CPU 时间 → 整机百分比。首次见到的 pid 只记基线并返回 `None`（本 tick 该进程按 0 计）。
#[derive(Debug, Default)]
pub struct ProcDelta {
    prev: HashMap<u32, (u64, i64)>,
}

impl ProcDelta {
    /// `unit_ms` 是一个 `cpu_units` 对应的毫秒数（滴答按 `1000 / clk_tck`，纳秒按 `0.000001`）。
    pub fn push(
        &mut self,
        pid: u32,
        cpu_units: u64,
        unit_ms: f64,
        now_ms: i64,
        ncpu: usize,
    ) -> Option<f32> {
        let prev = self.prev.insert(pid, (cpu_units, now_ms))?;
        let elapsed_ms = now_ms - prev.1;
        let delta = cpu_units.checked_sub(prev.0)?;
        if elapsed_ms <= 0 || ncpu == 0 || unit_ms <= 0.0 {
            return None;
        }
        Some(((delta as f64 * unit_ms / elapsed_ms as f64) * 100.0 / ncpu as f64) as f32)
    }

    /// 丢掉不在 `pids` 中的 pid 的基线。
    pub fn retain(&mut self, pids: impl Iterator<Item = u32>) {
        let keep: Vec<u32> = pids.collect();
        self.prev.retain(|pid, _| keep.contains(pid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(user: u64, idle: u64) -> CpuTimes {
        CpuTimes {
            user,
            idle,
            ..Default::default()
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn first_reading_is_warmup_without_data() {
        let mut delta = CpuDelta::new();
        assert_eq!(
            delta.push(times(100, 900), vec![times(100, 900); 2], 0),
            None
        );
    }

    #[test]
    fn second_reading_yields_percent_over_the_interval() {
        let mut delta = CpuDelta::new();
        delta.push(times(100, 900), vec![times(100, 900); 2], 0);
        let sample = delta
            .push(times(200, 1800), vec![times(200, 1800); 2], 1000)
            .unwrap();
        assert!(close(sample.busy, 10.0), "{:?}", sample.busy); // 忙 +100，总量 +1000
        assert!(close(sample.iowait, 0.0));
        assert_eq!(sample.cores.len(), 2);
        assert!(close(sample.cores[1], 10.0));
    }

    #[test]
    fn core_count_change_resets_to_warmup() {
        let mut delta = CpuDelta::new();
        delta.push(times(100, 900), vec![times(100, 900); 2], 0);
        assert_eq!(
            delta.push(times(100, 900), vec![times(100, 900); 4], 1000),
            None
        );
        let sample = delta
            .push(times(200, 1700), vec![times(200, 1700); 4], 2000)
            .unwrap();
        assert_eq!(sample.cores.len(), 4);
    }

    #[test]
    fn reset_forces_warmup_again() {
        let mut delta = CpuDelta::new();
        delta.push(times(100, 900), vec![times(100, 900)], 0);
        delta.reset();
        assert_eq!(
            delta.push(times(100, 900), vec![times(100, 900)], 1000),
            None
        );
    }

    #[test]
    fn a_pid_is_measured_only_from_its_second_reading() {
        let mut delta = ProcDelta::default();
        assert_eq!(delta.push(7, 100, 10.0, 0, 2), None);
        // 10 个滴答 = 100 ms CPU；100 ms / 1000 ms × 100% / 2 核 = 5%
        let percent = delta.push(7, 110, 10.0, 1000, 2).unwrap();
        assert!(close(percent, 5.0), "{percent}");
    }

    #[test]
    fn second_reading_equals_the_interval_truth_for_a_full_core_second() {
        // macOS 采集器传入的 rusage 时间单位是 Mach tick（Apple Silicon 实测 125/3 ns/tick；
        // 早期版本把它当纳秒算，自贡献被低估 41.67 倍）：一个 worker 满烧 1 秒 = 24_000_000 tick。
        // 第二拍读数必须恰为满核的整机占比 100/14。
        let unit_ms = (125.0 / 3.0) * 1e-6;
        let mut delta = ProcDelta::default();
        assert_eq!(delta.push(9, 0, unit_ms, 0, 14), None);
        let percent = delta.push(9, 24_000_000, unit_ms, 1_000, 14).unwrap();
        assert!(close(percent, 100.0 / 14.0), "{percent}");
    }

    #[test]
    fn a_forgotten_pid_starts_over_from_a_new_baseline() {
        let mut delta = ProcDelta::default();
        delta.push(7, 100, 10.0, 0, 1);
        delta.retain(std::iter::empty());
        assert_eq!(delta.push(7, 400, 10.0, 1000, 1), None);
    }

    #[test]
    fn counters_going_backwards_yield_no_data() {
        let mut delta = ProcDelta::default();
        delta.push(7, 100, 10.0, 0, 1);
        assert_eq!(delta.push(7, 90, 10.0, 1000, 1), None);
    }
}
