//! 守护进程：装配、控制回路与负载子进程入口。面板与命令行只是它的客户端。

pub mod config_file;
pub mod config_write;
pub mod core;
pub mod instance;
pub mod launch;
pub mod lock;
pub mod log;
pub mod paths;
pub mod serve;
#[cfg(windows)]
pub mod service;
pub mod settings;
pub mod shared;
pub mod storm;
#[cfg(test)]
mod testsupport;
pub mod worker_main;
