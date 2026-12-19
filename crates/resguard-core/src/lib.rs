//! ResGuard 核心库：采集、控制、负载执行、存储、配置。系统相关代码只在 `collector` 与 `load` 内。

pub mod model;

pub mod collector;

pub mod controller;

pub mod config;

pub mod load;

pub mod schedule;
pub mod time;

pub mod store;
