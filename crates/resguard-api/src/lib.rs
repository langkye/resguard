//! ResGuard API：Unix socket 与 HTTP 共用的路由、JSON 端点、内嵌网页。

pub mod http1;
pub mod info;
pub mod metrics;
pub mod proto;
pub mod router;
#[cfg(test)]
pub mod testsupport;
pub mod web;
