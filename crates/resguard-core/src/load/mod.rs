//! 负载执行（架构说明 §2 `load`）：CPU worker 的占空比预算、内存 holder、进程管理、孤儿保护。
//! 系统相关代码只在本模块与 `collector` 内。Windows 上第一步只有桩（规格 §2/§10）。

pub mod budget;
#[cfg(unix)]
pub mod clock;
pub mod command;
#[cfg(unix)]
pub mod cpu_worker;
#[cfg(unix)]
pub mod lines;
#[cfg(unix)]
pub mod manager;
#[cfg(unix)]
pub mod mem_holder;
#[cfg(unix)]
pub mod orphan;
#[cfg(unix)]
pub mod region;
#[cfg(windows)]
pub mod windows;

pub use command::{LoadCommand, LoadEvent};
/// 平台入口：Linux/macOS 走真管理器；Windows 走桩（规格 §2）。
#[cfg(unix)]
pub use manager::LoadManager;
#[cfg(windows)]
pub use windows::LoadManager;
