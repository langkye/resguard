//! 采集：每 1 秒产出一条 `Snapshot`。Linux 走 `/proc`，macOS 走 sysctl / mach。

pub mod delta;
pub mod proc;
// macOS 模块与 `platform()` 随 Task 6 macOS 部分一起提交。
#[cfg(target_os = "linux")]
pub mod linux;

use crate::model::Snapshot;

/// 需要统计自身 CPU 贡献的子进程。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcIds {
    pub workers: Vec<u32>,
    pub holder: Option<u32>,
}

#[derive(Debug, PartialEq)]
pub enum SampleResult {
    Data(Box<Snapshot>),
    /// 基线已记、尚无可差分的区间（首采样点，L2）
    Warmup,
    Failed(String),
}

pub trait Collector: Send {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult;
    /// 逻辑核数：`max_workers = 0` 的默认值与增益初值用它。
    fn ncpu(&self) -> usize;
}
