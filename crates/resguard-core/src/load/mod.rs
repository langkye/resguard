//! 负载执行（架构说明 §2 `load`）：CPU worker 的占空比预算、内存 holder、进程管理、孤儿保护。
//! 系统相关代码只在本模块与 `collector` 内。

pub mod budget;
pub mod clock;
pub mod command;
pub mod cpu_worker;
#[cfg(windows)]
pub mod job;
pub mod lines;
pub mod manager;
pub mod mem_holder;
#[cfg(unix)]
pub mod orphan;
pub mod region;

pub use command::{LoadCommand, LoadEvent};
/// 全平台同一个 LoadManager：进程骨架共享，平台差异只在其内部（unix 的 pdeathsig/kqueue、
/// windows 的 Job Object）。
pub use manager::LoadManager;
