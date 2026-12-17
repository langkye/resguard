//! 平台无关的负载命令与结果（从 manager.rs 抽出）：
//! Linux 的 manager 与 Windows 的桩共用同一 API 面（规格 §2）。

use crate::controller::{cpu::CpuAction, memory::MemAction};

/// 回收时发现的异常退出。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadEvent {
    WorkerExited,
    /// 被 OOM 杀或异常退出。控制器的定案 M1 逻辑由此触发。
    HolderExited,
}

/// 一个 tick 的命令，取自 `ControlDecision`。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LoadCommand {
    /// 运行中的 worker 数 = ceil(D)。
    pub workers: u32,
    /// 占空比总预算 D，平摊给每个 worker。
    pub d: f32,
    /// holder 的目标持有量（字节）。`None` = 不需要 holder 进程。
    pub holder_target: Option<u64>,
}

impl LoadCommand {
    /// `holder_alive`：此刻是否有 holder 进程。
    pub fn from_decision(cpu: &CpuAction, mem: &MemAction, holder_alive: bool) -> Self {
        let holder_target = mem
            .holder_needed
            .then_some(mem.target_bytes)
            .filter(|target| *target > 0 || holder_alive);
        Self {
            workers: cpu.desired_workers,
            d: cpu.d,
            holder_target,
        }
    }
}

/// 一次 `apply` 实际发生的进程变化。调用方据此记事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Applied {
    pub spawned_workers: u32,
    pub killed_workers: u32,
    pub spawned_holder: bool,
    pub killed_holder: bool,
}
