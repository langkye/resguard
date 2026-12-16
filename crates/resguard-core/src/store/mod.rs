//! 存储（架构说明 §2 `store`）：写入、降采样、清理、查询路由、写失败降级。不感知平台。

pub mod plan;
pub mod resilient;
pub mod schema;
mod sqlite;

pub use resilient::{Notice, StoreHandle};
pub use sqlite::{AggReport, CleanupReport, EventRow, HistoryPoint, Store, StoreError};
