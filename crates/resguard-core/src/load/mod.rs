//! 负载执行（架构说明 §2 `load`）：CPU worker 的占空比预算、内存 holder、进程管理、孤儿保护。
//! 系统相关代码只在本模块与 `collector` 内。

pub mod budget;
pub mod clock;
pub mod command;
pub mod cpu_worker;
pub mod lines;
pub mod manager;
pub mod mem_holder;
pub mod orphan;
pub mod region;
