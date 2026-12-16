use serde::{Deserialize, Serialize};

/// 每秒一条的采样快照（架构说明 §3）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Unix 毫秒
    pub ts: i64,
    /// 整机 CPU 利用率 0.0–100.0（user + system + nice）
    pub cpu_total: f32,
    /// iowait 百分比，单独列，不计入 `cpu_total`
    pub cpu_iowait: f32,
    pub cpu_cores: Vec<f32>,
    pub mem_total: u64,
    /// = mem_total − MemAvailable
    pub mem_used: u64,
    pub mem_available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub loadavg1: f32,
    pub loadavg5: f32,
    pub loadavg15: f32,
    /// ResGuard 自身 CPU worker 贡献的整机百分比
    pub load_worker: f32,
    /// holder 进程贡献的整机百分比（不含在 `load_worker` 内，定案 H2）
    pub load_holder: f32,
}

impl Snapshot {
    /// 面板上的"真实"外部 CPU：cpu_total − load_worker − load_holder（架构说明 §4.1）。
    pub fn external_cpu(&self) -> f32 {
        (self.cpu_total - self.load_worker - self.load_holder).max(0.0)
    }

    /// 逻辑核数；`cpu_cores` 为空时至少按 1 计。
    pub fn ncpu(&self) -> usize {
        self.cpu_cores.len().max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Snapshot {
        Snapshot {
            ts: 1_000,
            cpu_total: 40.0,
            cpu_iowait: 1.5,
            cpu_cores: vec![50.0, 30.0],
            mem_total: 100,
            mem_used: 40,
            mem_available: 60,
            swap_total: 10,
            swap_used: 2,
            loadavg1: 0.5,
            loadavg5: 0.4,
            loadavg15: 0.3,
            load_worker: 25.0,
            load_holder: 0.5,
        }
    }

    #[test]
    fn json_round_trip_keeps_every_field() {
        let text = serde_json::to_string(&sample()).unwrap();
        let back: Snapshot = serde_json::from_str(&text).unwrap();
        assert_eq!(back, sample());
    }

    #[test]
    fn json_uses_snake_case_column_names() {
        let text = serde_json::to_string(&sample()).unwrap();
        for key in [
            "cpu_total",
            "cpu_iowait",
            "cpu_cores",
            "mem_available",
            "swap_used",
            "loadavg15",
            "load_worker",
            "load_holder",
        ] {
            assert!(
                text.contains(&format!("\"{key}\":")),
                "缺少字段 {key}: {text}"
            );
        }
    }

    #[test]
    fn external_cpu_subtracts_resguard_own_contribution() {
        assert_eq!(sample().external_cpu(), 14.5);
    }

    #[test]
    fn external_cpu_never_goes_negative() {
        let mut s = sample();
        s.load_worker = 60.0;
        s.load_holder = 5.0;
        assert_eq!(s.external_cpu(), 0.0);
    }

    #[test]
    fn ncpu_comes_from_core_count_with_minimum_one() {
        assert_eq!(sample().ncpu(), 2);
        let mut s = sample();
        s.cpu_cores.clear();
        assert_eq!(s.ncpu(), 1);
    }
}
