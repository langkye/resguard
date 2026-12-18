//! 守护进程：装配、控制回路与负载子进程入口。面板与命令行只是它的客户端。

pub mod config_file;
pub mod config_write;
pub mod core;
pub mod instance;
/// 平台化测试夹具（Windows 第一步的「维持必须关」规则，规格 §7）。
#[cfg(test)]
mod fixture;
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
// 测试夹具是 unix 专属的（假负载程序是 /bin/sh 脚本、POSIX 权限位）；Windows 单测不依赖它
#[cfg(all(test, unix))]
mod testsupport;
pub mod worker_main;
