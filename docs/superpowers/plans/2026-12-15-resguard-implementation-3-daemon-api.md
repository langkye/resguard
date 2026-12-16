# ResGuard Phase 1 实现计划 · 子计划 3：守护进程装配与 API

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把采集、控制、负载、存储装配成每秒一拍的守护进程，并提供 Unix socket 常驻、HTTP 可开关的 API。

**Architecture:** 范围、提议与任务索引见[实现计划总览](2026-12-15-resguard-implementation.md)。前置：[子计划 1](2026-12-15-resguard-implementation-1-core.md) 与[子计划 2](2026-12-15-resguard-implementation-2-load-store.md) 已完成。控制回路是同步的 `DaemonCore`——`tick(now_ms)` 与命令处理都在它里面，不开线程、不读真实时间，测试里直接驱动；API 经 `Backend` trait 与它解耦，跑在单线程 tokio 运行时上。设计依据：[架构说明](../../architecture.md) §1、§5、§6、§7，[设计规格](../specs/2026-12-14-resguard-design.md) §5、§6、§7。

**Tech Stack:** Rust stable（edition 2021）、tokio（`current_thread`）、axum 0.8（只开 `http1` / `tokio` / `json`）、notify 7、clap 4、`libc`（`flock`、信号）、toml_edit 0.22（运行时修改写回配置文件）。

---

## 执行约定

与子计划 1 相同：每个任务按五步一组推进（写失败测试 → 确认失败 → 最小实现 → 确认通过 → 提交），任务大就再来一组；代码未经编译验证，以测试为准，不改测试凑通过；类型与函数名是后续子计划的接口，不要改名。本子计划另有五点：

- **模块声明在 Step 1 随测试模块一起加上**（`pub mod …;`）。这样 Step 2 的失败原因是「被测项不存在」，而不是「文件根本没被编译」。
- **`DaemonCore` 不开线程、不读真实时间**：时间由 `tick(now_ms)` 传入，采集器与负载程序都是构造参数。测试里的负载子进程是临时的 `sh` 脚本，真正的 `resguard worker` 由 Task 27 的集成测试与 Task 33、Task 34 兜底。
- **服务端测试的写法**：被测的服务（路由、HTTP 开关）在后台线程里各起一个单线程运行时，测试本身是普通的 `#[test]`，用阻塞的客户端去连。工作区没有引入 `rt-multi-thread`，把阻塞客户端与被测服务放在同一个单线程运行时上会互相等死。
- **对外的行为靠 `resguard` 二进制的集成测试兜底**（Task 27、Task 33、Task 34，以及子计划 4）：拉起真正的进程，走 Unix socket 与它对话。
- **涉及真实进程、端口与文件系统的测试耗时**毫秒到十几秒，只在 Linux 与 macOS 上跑。CI 的 Linux 任务以 root 运行，凡是依赖「权限不足」的断言都要先判断是否 root（见 Task 26）。

## Task 22：API 协议类型

**Files:**
- Create: `crates/resguard-api/src/proto.rs`
- Modify: `crates/resguard-api/src/lib.rs`（加 `pub mod proto;`）
- Modify: `crates/resguard-api/Cargo.toml`（加 `[dev-dependencies]`）

- [ ] **Step 1：写失败测试**——`lib.rs` 在文档注释下加 `pub mod proto;`；`Cargo.toml` 末尾追加：

```toml
[dev-dependencies]
tempfile = "3"
```

`proto.rs` 只写下面的测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_field_keeps_the_current_value() {
        let patch: ControlPatch = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert_eq!(patch, ControlPatch { enabled: Patch::Set(Some(false)), target_cpu: Patch::Keep });
    }

    #[test]
    fn a_null_field_is_an_explicit_clear_not_a_missing_one() {
        let patch: ControlPatch = serde_json::from_str(r#"{"target_cpu":null}"#).unwrap();
        assert_eq!(patch.target_cpu, Patch::Set(None));
        assert_eq!(patch.enabled, Patch::Keep);
    }

    #[test]
    fn an_unknown_field_is_rejected() {
        assert!(serde_json::from_str::<ControlPatch>(r#"{"target":30}"#).is_err());
        assert!(serde_json::from_str::<HttpPatch>(r#"{"enabled":true,"extra":1}"#).is_err());
    }

    #[test]
    fn a_wrong_type_is_rejected() {
        assert!(serde_json::from_str::<HttpPatch>(r#"{"enabled":"off"}"#).is_err());
        assert!(serde_json::from_str::<ControlPatch>(r#"{"target_cpu":"30"}"#).is_err());
    }

    #[test]
    fn the_cleanup_body_is_optional() {
        assert_eq!(serde_json::from_str::<CleanupBody>(r#"{}"#).unwrap(), CleanupBody { older_than_days: None });
        assert_eq!(serde_json::from_str::<CleanupBody>(r#"{"older_than_days":3}"#).unwrap(), CleanupBody { older_than_days: Some(3) });
    }

    #[test]
    fn a_patch_serializes_only_the_fields_it_sets() {
        let json = serde_json::to_value(ControlPatch { enabled: Patch::Set(Some(false)), target_cpu: Patch::Keep }).unwrap();
        assert_eq!(json, serde_json::to_value(serde_json::json!({ "enabled": false })).unwrap());
        let json = serde_json::to_value(HttpPatch { enabled: Patch::Set(None) }).unwrap();
        assert_eq!(json, serde_json::json!({ "enabled": null }));
        assert_eq!(serde_json::to_value(ControlPatch::default()).unwrap(), serde_json::json!({}));
    }

    #[test]
    fn store_rows_convert_to_dtos() {
        let point = HistoryPointDto::from(HistoryPoint {
            ts: 1_000,
            cpu_total: 30.0,
            cpu_min: 20.0,
            cpu_max: 35.0,
            mem_used: 1 << 30,
            load_worker: 25.0,
            load_holder: 0.5,
        });
        assert_eq!(
            serde_json::to_value(&point).unwrap(),
            serde_json::json!({ "ts": 1000, "cpu_total": 30.0, "cpu_min": 20.0, "cpu_max": 35.0, "mem_used": 1073741824, "load_worker": 25.0, "load_holder": 0.5 })
        );
        let event = EventDto::from(EventRow { ts: 1_000, kind: "error".into(), message: "x".into() });
        assert_eq!(event, EventDto { ts: 1_000, kind: "error".into(), message: "x".into() });
    }

    #[test]
    fn errors_render_as_json_with_status_and_code() {
        let error = ApiError::bad_request("control.target_cpu", "必须在 1–99 之间");
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        assert_eq!(error.code(), "invalid_request");
        let json = serde_json::to_value(error.body()).unwrap();
        assert_eq!(json, serde_json::json!({ "code": "invalid_request", "message": "必须在 1–99 之间", "field": "control.target_cpu" }));

        let error = ApiError::NotFound;
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
        let json = serde_json::to_value(error.body()).unwrap();
        assert_eq!(json, serde_json::json!({ "code": "not_found", "message": "没有这个路径" }), "没有字段名时不输出 field");

        assert_eq!(ApiError::MethodNotAllowed.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(ApiError::StoreUnavailable("存储降级中".into()).status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(ApiError::Internal("boom".into()).status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn a_cleanup_body_is_sent_without_the_field_it_does_not_carry() {
        // 客户端发的请求体：不带参数时是空对象，带上时只有这一个字段
        assert_eq!(serde_json::to_string(&CleanupBody::default()).unwrap(), "{}");
        assert_eq!(serde_json::to_string(&CleanupBody { older_than_days: Some(3) }).unwrap(), r#"{"older_than_days":3}"#);
    }

    #[test]
    fn an_error_body_without_a_field_decodes_with_an_empty_field() {
        // 服务端没有字段名时不输出 field（见 errors_render_as_json_with_status_and_code）；客户端要能把这样的应答解回来
        let body: ErrorBody = serde_json::from_str(r#"{"code":"not_found","message":"没有这个路径"}"#).unwrap();
        assert_eq!(body, ErrorBody { code: "not_found".into(), message: "没有这个路径".into(), field: String::new() });
    }
}
```

> 勘误（总览 E-26）：末尾两个测试是补上的。`CleanupBody` 原来只派生 `Deserialize`，客户端（Task 28）发不出 `POST /api/cleanup`；`ErrorBody` 序列化时可以没有 `field`，反序列化却要求它在，客户端解 404 / 405 的应答会失败。类型的更正见 Step 3，原有 8 个测试未动。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-api`
预期：构建失败，`cannot find type ControlPatch`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! API 协议（架构说明 §6）：Unix socket 与 HTTP 共用的 JSON 形状、请求体、错误体，以及路由背后的 `Backend`。
//! 这里没有任何 IO：守护进程与测试假实现各自实现 `Backend`，路由只认这个 trait。

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use resguard_core::model::Snapshot;
use resguard_core::store::{EventRow, HistoryPoint};

/// 运行时补丁里的一个字段。`Keep` = 请求里没带（不动）；`Set(None)` = 显式 `null`（放弃这个字段上写回配置文件失败的修改，
/// 回到文件里的值）；`Set(Some(v))` = 新值。运行时修改怎么写回配置文件见子计划 3 Task 24。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Patch<T> {
    #[default]
    Keep,
    Set(Option<T>),
}

impl<T: Copy> Patch<T> {
    /// 应用到当前值上。
    pub fn applied(self, current: Option<T>) -> Option<T> {
        match self {
            Patch::Keep => current,
            Patch::Set(value) => value,
        }
    }
}

/// 配合 `#[serde(default, deserialize_with = "patch_field")]`：字段缺省时走 `Default`（Keep）；
/// 出现时用不带 default 的 `Option` 反序列化，`null` 才能与「缺省」区分开。
fn patch_field<'de, T, D>(deserializer: D) -> Result<Patch<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Patch::Set)
}

fn serialize_field<M, T>(fields: &mut M, name: &'static str, patch: Patch<T>) -> Result<(), M::Error>
where
    M: SerializeMap,
    T: Serialize,
{
    match patch {
        Patch::Keep => Ok(()),
        Patch::Set(value) => fields.serialize_entry(name, &value),
    }
}

/// `PUT /api/control` 的请求体：`{"enabled":true}`、`{"target_cpu":30}`。字段可省略；`null` 表示放弃这个字段上写回失败的修改。
/// 修改写回配置文件（总览 §4）。
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlPatch {
    #[serde(default, deserialize_with = "patch_field")]
    pub enabled: Patch<bool>,
    #[serde(default, deserialize_with = "patch_field")]
    pub target_cpu: Patch<f32>,
}

impl Serialize for ControlPatch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = serializer.serialize_map(None)?;
        serialize_field(&mut fields, "enabled", self.enabled)?;
        serialize_field(&mut fields, "target_cpu", self.target_cpu)?;
        fields.end()
    }
}

/// `PUT /api/http` 的请求体：`{"enabled":false}`。
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpPatch {
    #[serde(default, deserialize_with = "patch_field")]
    pub enabled: Patch<bool>,
}

impl Serialize for HttpPatch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = serializer.serialize_map(None)?;
        serialize_field(&mut fields, "enabled", self.enabled)?;
        fields.end()
    }
}

/// `POST /api/cleanup` 的请求体。不带 `older_than_days` 时用配置里的保留期。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanupBody {
    // 客户端发出的请求体不带没有的字段：不带参数时就是空对象
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub older_than_days: Option<u32>,
}

/// `GET /api/status`：快照 + 控制状态 + worker 数 + HTTP 开关状态（规格 §5.2）。
///
/// 这些应答类型都派生了 `Default`：客户端（子计划 4）的测试夹具靠 `..Default::default()` 只写关心的字段。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StatusResponse {
    /// 生成这份状态的时间（Unix 毫秒）。
    pub ts: i64,
    /// 最近一次成功的采样；还没有采样时为 null。
    pub snapshot: Option<Snapshot>,
    pub control: ControlView,
    pub memory: MemoryView,
    /// 采样连续失败后，控制回路暂停增减（架构说明 §7）。
    pub paused: bool,
    pub fail_streak: u32,
    pub store_degraded: bool,
    pub http: HttpView,
    pub uptime_ms: i64,
}

/// CPU 控制状态。`PUT /api/control` 成功时原样返回它。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ControlView {
    pub enabled: bool,
    pub target_cpu: f32,
    pub deadband: f32,
    pub max_workers: u32,
    /// `below` / `inside` / `above`；首个成功采样之前为 `warmup`
    pub zone: String,
    /// 占空比总预算 D，单位：满负荷 worker 当量。
    pub d: f32,
    /// 运行中的 worker 数。
    pub workers: u32,
    /// 运行中的 worker 的 pid。诊断用（例如 `ps -o ni= -p <pid>` 核对 nice 10）。
    pub worker_pids: Vec<u32>,
    /// D 已到上限仍达不到目标。属正常状态（架构说明 §4.5）。
    pub saturated: bool,
    /// 一个满负荷 worker 贡献的整机百分比（在线估计）。
    pub worker_gain: f32,
    /// 崩溃风暴：一分钟内 worker 退出超过 3 次，60 秒内不增加 D。
    pub suspended: bool,
    /// `enabled` 或 `target_cpu` 的生效值与配置文件不一致：运行时修改写回失败，只在内存里生效。
    pub overridden: bool,
}

/// 内存控制状态。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryView {
    pub enabled: bool,
    pub target_percent: f32,
    pub deadband_percent: f32,
    pub safety_floor_percent: f32,
    /// `normal` / `floor-tripped` / `backoff` / `recovering`
    pub phase: String,
    /// holder 的实际驻留量（字节）。
    pub held_bytes: u64,
    /// 命令持有量（字节）。
    pub held_target_bytes: u64,
    pub holder_alive: bool,
    /// holder 的 pid；没有 holder 时为 null。
    pub holder_pid: Option<u32>,
    /// holder 崩溃风暴：一分钟内退出超过 3 次，60 秒内不重建。
    pub suspended: bool,
}

/// HTTP 开关状态。`PUT /api/http` 成功时原样返回它。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HttpView {
    /// 应有状态：配置文件里的值；写回失败的运行时修改只在内存里生效。
    pub enabled: bool,
    pub listen: String,
    /// 实际是否在监听。开着但端口被占用时为 false。
    pub listening: bool,
    /// 开关的生效值与配置文件不一致（写回失败）。
    pub overridden: bool,
}

/// `GET /api/history` 的一个点。原始点与聚合点同一种形状，原始点的 min / max 就是它自己。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HistoryPointDto {
    /// Unix 毫秒
    pub ts: i64,
    pub cpu_total: f32,
    pub cpu_min: f32,
    pub cpu_max: f32,
    pub mem_used: u64,
    pub load_worker: f32,
    pub load_holder: f32,
}

impl From<HistoryPoint> for HistoryPointDto {
    fn from(point: HistoryPoint) -> Self {
        Self {
            ts: point.ts,
            cpu_total: point.cpu_total,
            cpu_min: point.cpu_min,
            cpu_max: point.cpu_max,
            mem_used: point.mem_used,
            load_worker: point.load_worker,
            load_holder: point.load_holder,
        }
    }
}

/// `GET /api/events` 的一条事件，新的在前。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDto {
    /// Unix 毫秒
    pub ts: i64,
    /// `info` / `warn` / `error` / `control`（架构说明 §3 events 表的注释）
    pub kind: String,
    pub message: String,
}

impl From<EventRow> for EventDto {
    fn from(row: EventRow) -> Self {
        Self { ts: row.ts, kind: row.kind, message: row.message }
    }
}

/// `POST /api/cleanup` 的结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupView {
    pub older_than_days: u32,
    /// 删掉的 1 分钟聚合点数。
    pub samples_1m: i64,
    /// 删掉的事件数。
    pub events: i64,
}

/// 所有端点共用的错误形状：`{"code":"…","message":"…","field":"…"}`（没有字段名时省略 `field`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    /// 出错的请求参数或配置字段；没有就不输出，客户端解的时候也可以没有。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub field: String,
}

/// 端点返回的错误。`IntoResponse` 把它变成带状态码的 JSON。
#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    BadRequest { field: String, message: String },
    NotFound,
    MethodNotAllowed,
    /// 存储不可用：降级中，或读写失败。
    StoreUnavailable(String),
    Internal(String),
}

impl ApiError {
    pub fn bad_request(field: &str, message: impl Into<String>) -> Self {
        ApiError::BadRequest { field: field.into(), message: message.into() }
    }

    pub fn status(&self) -> StatusCode {
        match self {
            ApiError::BadRequest { .. } => StatusCode::BAD_REQUEST,
            ApiError::NotFound => StatusCode::NOT_FOUND,
            ApiError::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
            ApiError::StoreUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            ApiError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            ApiError::BadRequest { .. } => "invalid_request",
            ApiError::NotFound => "not_found",
            ApiError::MethodNotAllowed => "method_not_allowed",
            ApiError::StoreUnavailable(_) => "store_unavailable",
            ApiError::Internal(_) => "internal",
        }
    }

    pub fn body(&self) -> ErrorBody {
        let message = match self {
            ApiError::BadRequest { message, .. } | ApiError::StoreUnavailable(message) | ApiError::Internal(message) => message.clone(),
            ApiError::NotFound => "没有这个路径".into(),
            ApiError::MethodNotAllowed => "这个路径不支持该请求方法".into(),
        };
        let field = match self {
            ApiError::BadRequest { field, .. } => field.clone(),
            _ => String::new(),
        };
        ErrorBody { code: self.code().into(), message, field }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status(), Json(self.body())).into_response()
    }
}

/// 路由与守护进程之间的边界。路由只做 HTTP 解析与 JSON 编码，业务都在实现方里：
/// 守护进程用 `DaemonCore`（`crates/resguard/src/daemon/shared.rs`），测试用内存里的假实现。
pub trait Backend: Send + Sync + 'static {
    fn status(&self) -> StatusResponse;
    /// `from_ms` / `to_ms` 为空时取默认窗口（最近一小时，总览 C-2）。单位：Unix 毫秒。
    fn history(&self, from_ms: Option<i64>, to_ms: Option<i64>) -> Result<Vec<HistoryPointDto>, ApiError>;
    /// `limit` 为空时取最近 100 条。
    fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ApiError>;
    fn control(&self, patch: &ControlPatch) -> Result<ControlView, ApiError>;
    fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ApiError>;
    fn cleanup(&self, body: &CleanupBody) -> Result<CleanupView, ApiError>;
}
```

> 勘误（2026-12-16，总览 E-15、E-19、E-26）：E-15，`serialize_field` 的签名推不出 `S`，改成泛型 `M: SerializeMap`，导入相应加一行；E-19，`Patch<T>` 的 `Default` 改为派生并把 `Keep` 标成 `#[default]`（clippy::derivable_impls）；E-26，`CleanupBody` 补 `Serialize`、空的字段不输出，`ErrorBody.field` 补 `default`。行为只增不减。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-api`
预期：`10 passed`。

> 勘误（总览 E-26）：补了两个测试，这一步是 `10 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-api Cargo.lock
git commit -m "feat: API 协议——JSON 形状、运行时补丁与错误体"
```

> 勘误（总览 E-21）：这一步给 `resguard-api` 加了依赖，`Cargo.lock` 要一起提交。

## Task 23：配置文件监听（L3）

**Files:**
- Create: `crates/resguard-core/src/config/watch.rs`
- Modify: `crates/resguard-core/src/config/mod.rs`（在 `pub mod reload;` 下加 `pub mod watch;`）

> `SIGHUP` 与文件监听会对同一份配置重复触发。内容去重由子计划 1 的 `ReloadGate` 负责（按内容哈希）；本任务负责另一半：编辑器保存一次会产生好几个文件系统事件，要合并成一次回调。去抖窗口沿用 `config::reload::WATCH_DEBOUNCE_MS`（500）。

- [ ] **Step 1：写失败测试**——`watch.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn events_inside_the_quiet_window_collapse_into_one_change() {
        let start = Instant::now();
        let mut debounce = Debounce::new(Duration::from_millis(500));
        assert!(!debounce.fire(start), "还没有事件");
        debounce.event(start);
        debounce.event(after(start, 200));
        debounce.event(after(start, 450));
        assert!(!debounce.fire(after(start, 800)), "最后一个事件之后还没静默满 500 ms");
        assert!(debounce.fire(after(start, 950)), "950 ≥ 450 + 500");
        assert!(!debounce.fire(after(start, 1000)), "只触发一次");
    }

    #[test]
    fn the_next_wake_is_the_end_of_the_quiet_window() {
        let start = Instant::now();
        let mut debounce = Debounce::new(Duration::from_millis(500));
        assert_eq!(debounce.next_wake(start), None, "没有待决事件就不用醒");
        debounce.event(start);
        assert_eq!(debounce.next_wake(after(start, 100)), Some(Duration::from_millis(400)));
    }

    /// 真实的 notify 与文件系统：连着存两次只回调一次。
    #[test]
    fn two_quick_saves_produce_a_single_callback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "a = 1").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = spawn(path.clone(), Duration::from_millis(500), move || {
            let _ = tx.send(());
        })
        .unwrap();
        std::fs::write(&path, "a = 2").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        // 编辑器常见的保存方式：写临时文件再改名
        let tmp = dir.path().join("config.toml.tmp");
        std::fs::write(&tmp, "a = 3").unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        rx.recv_timeout(Duration::from_secs(10)).expect("10 秒内应回调一次");
        assert!(rx.recv_timeout(Duration::from_millis(1500)).is_err(), "同一轮保存不应再回调");
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core config::watch`
预期：构建失败，`cannot find type Debounce`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! 配置文件监听（L3 的后半）：目录里一旦有动静，等它静默一小段时间再回调一次。
//! 内容是否真的变了由 `reload::ReloadGate` 判断，这里不做。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::time::{Duration, Instant};

use notify::Watcher as _;

/// 去抖线程的轮询间隔：既要按时检查静默窗口，也要及时看到停止标志。
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// 去抖状态：每来一个事件，静默计时重新开始；静默满一个窗口才算一次变化。
#[derive(Debug)]
pub struct Debounce {
    quiet: Duration,
    deadline: Option<Instant>,
}

impl Debounce {
    pub fn new(quiet: Duration) -> Self {
        Self { quiet, deadline: None }
    }

    /// 收到一个事件。
    pub fn event(&mut self, now: Instant) {
        self.deadline = Some(now + self.quiet);
    }

    /// 到点检查：静默满一个窗口则触发，并把状态清零。
    pub fn fire(&mut self, now: Instant) -> bool {
        let due = self.deadline.is_some_and(|deadline| now >= deadline);
        if due {
            self.deadline = None;
        }
        due
    }

    /// 距下一次该检查 `fire` 还有多久；没有待决事件时为 `None`。
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        self.deadline.map(|deadline| deadline.saturating_duration_since(now))
    }
}

/// 监听句柄。丢弃即停止监听。
pub struct Watcher {
    stop: Arc<AtomicBool>,
}

/// 监听 `config_path` 所在的目录，变化平息 `quiet` 之后调用一次 `on_change`。
///
/// 盯目录而不是文件本身：编辑器保存时常是「写临时文件再改名」，盯住原文件会跟丢。
/// 目录里的任何事件都会重启计时——多触发一次没关系，内容没变时 `ReloadGate` 会拦下。
pub fn spawn(config_path: PathBuf, quiet: Duration, on_change: impl Fn() + Send + 'static) -> notify::Result<Watcher> {
    let dir = config_path.parent().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let mut watcher = notify::recommended_watcher(tx)?;
    watcher.watch(&dir, notify::RecursiveMode::NonRecursive)?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::Builder::new()
        .name("config-watch".into())
        .spawn(move || {
            let mut debounce = Debounce::new(quiet);
            // notify 的 watcher 留在这个线程里：线程结束时它一起被丢弃，监听随之解除
            let _watcher = watcher;
            while !flag.load(Ordering::Acquire) {
                let wake = debounce.next_wake(Instant::now()).unwrap_or(POLL_INTERVAL).min(POLL_INTERVAL);
                match rx.recv_timeout(wake) {
                    Ok(_) => debounce.event(Instant::now()),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if debounce.fire(Instant::now()) {
                    on_change();
                }
            }
        })?;
    Ok(Watcher { stop })
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core config::watch`
预期：`3 passed`。第三个测试走真实的文件系统通知，macOS 上可能要等几秒。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 配置文件监听与去抖"
```

## Task 24：运行时修改写回配置文件（L4）

**Files:**
- Create: `crates/resguard/src/daemon/mod.rs`（第一组写 `pub mod config_write;`，第二组加 `pub mod settings;`）
- Create: `crates/resguard/src/daemon/config_write.rs`（第一组）、`crates/resguard/src/daemon/settings.rs`（第二组）
- Modify: `crates/resguard/src/lib.rs`（加 `pub mod daemon;`）、`crates/resguard/Cargo.toml`（加 `toml_edit`）

> `PUT /api/control`、`PUT /api/http` 的修改**写回配置文件，再走一次配置重载**（总览 §4；2026-12-16 用户否决了「只在内存里生效」的提议 P-1）。本任务两组，十个步骤：
>
> - 第一组（Step 1–5）是 `config_write.rs`：读配置文件 → 按原文改几个键 → 先校验、后原子写回。用 `toml_edit` 而不是 `toml`，因为它按原文的排版改值：注释、空行、键的顺序都原样保留；`toml` 0.8 自己就依赖 toml_edit 0.22，不多出第二份。
> - 第二组（Step 6–10）是 `settings.rs`：生效配置从哪来、写回失败时怎么办、配置重载时装进一份新配置。调用它的是 Task 31（`control` / `set_http` / `reload_config`）。
>
> 三条规矩：
>
> - **写成了就走配置重载那条路。** `set_control` / `set_http` 返回 `WriteBack::Saved(写进去的字节)`，调用方把它交给 `reload_config`——与 SIGHUP 同一个函数，重载去重也记下它，文件监听稍后的触发不算第二次（L3，总览 D-11）。
> - **写不进去不丢。** 修改先在内存里生效（`Pending` 记着新值与当时文件里的值），返回 `WriteBack::Failed(原因)`，调用方记 error。原因有五种：没有地方可写（启动时没有配置文件，环境里也定不出新建的位置）、现有的文件读不了、它不是合法的 TOML、改完的文本过不了校验、写不进去。下一次任何写回成功时一并落盘；请求里显式 `null` 是放弃它，回到文件里的值。让写回失败的场景不靠「权限不足」：CI 的 Linux 任务是 root，权限拦不住它——测试里用一个目录占住临时文件的位置，谁来写都写不进去。
> - **先校验、后落盘。** 改完的文本过一遍 `config::parse`，通不过就不写（`WriteError::Invalid`），按写回失败处理：磁盘上的文件不会被换成一份不能用的配置。
>
> **写回哪个文件**由调用方定（Task 33 的 `launch.rs`）：启动时读到哪个文件就写哪个——`--config` 指的、还是按查找顺序找到的都一样；启动时哪里都没有配置文件，就新建一个，系统实例（以 root 运行）在 `/etc/resguard/config.toml`，用户实例在自己配置目录里的 `resguard/config.toml`。本任务只认一个路径。
>
> 断言整份文件原文的测试，预期的字节是按 toml_edit 0.22.27（`encode.rs` 的默认间距、新表前空一行）与它依赖的 toml_write 0.1.2（`value.rs` 的小数写法）的源码推出来的，没有真跑过。红了先对照库的实际输出。

- [ ] **Step 1：写失败测试（第一组）**——`crates/resguard/Cargo.toml` 的 `[dependencies]` 末尾追加：

```toml
# 运行时修改写回配置文件：按原文改值（Task 24）
toml_edit = "0.22"
```

`crates/resguard/src/lib.rs` 加 `pub mod daemon;`；`daemon/mod.rs` 写：

```rust
//! 守护进程：装配、控制回路与负载子进程入口。面板与命令行只是它的客户端。

pub mod config_write;
```

`daemon/config_write.rs` 只写下面的测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use toml_edit::value;

    /// 一份带注释、带空行的配置。写回之后，除了改的那个值，别的一个字符都不能变。
    const CONFIG: &str = "# ResGuard 配置\n\n[control]\nenabled = true\ntarget_cpu = 30.0  # 整机目标\ndeadband = 5.0\n\n[api]\nhttp_enabled = true\n";

    /// 把 `text` 写进临时目录里的 `config.toml`。临时目录活着，文件就在。
    fn file(text: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        (dir, path)
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn a_changed_value_keeps_comments_spacing_and_order() {
        let (_dir, path) = file(CONFIG);
        let written = update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        let expected = "# ResGuard 配置\n\n[control]\nenabled = true\ntarget_cpu = 45.0  # 整机目标\ndeadband = 5.0\n\n[api]\nhttp_enabled = true\n";
        assert_eq!(read(&path), expected, "行尾注释留在原位，别的一个字符不变");
        assert_eq!(written.as_deref(), Some(expected.as_bytes()), "返回的就是写进去的字节");
    }

    #[test]
    fn nothing_to_change_means_no_write() {
        let (_dir, path) = file(CONFIG);
        assert_eq!(update(&path, |_| {}).unwrap(), None);
    }

    #[test]
    fn a_new_key_joins_its_table_and_a_missing_table_is_created_at_the_end() {
        let (_dir, path) = file("[store]\nretention_days = 7\n");
        update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        assert_eq!(read(&path), "[store]\nretention_days = 7\n\n[control]\ntarget_cpu = 45.0\n", "缺的表追加在文件末尾，前面空一行");
        update(&path, |doc| put(doc, "control", "deadband", value(2.5))).unwrap();
        assert_eq!(read(&path), "[store]\nretention_days = 7\n\n[control]\ntarget_cpu = 45.0\ndeadband = 2.5\n", "缺的键接在表的末尾");
    }

    #[test]
    fn a_missing_file_is_created_with_just_the_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        update(&path, |doc| {
            put(doc, "control", "enabled", value(false));
            put(doc, "api", "http_enabled", value(false));
        })
        .unwrap();
        assert_eq!(read(&path), "[control]\nenabled = false\n\n[api]\nhttp_enabled = false\n");
        // 临时文件写完就改名走了：目录里只有配置文件自己
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_inline_table_is_edited_in_place() {
        let (_dir, path) = file("control = { enabled = true, target_cpu = 30.0 }\n");
        update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        assert_eq!(config::parse(&read(&path)).unwrap().control.target_cpu, 45.0, "{}", read(&path));
    }

    #[test]
    fn text_that_would_not_validate_is_never_written() {
        // 磁盘上的文件已经不合法了（死区 25 超出范围），只是还没重载到：改完的文本过不了校验，原文件一个字节不动
        let (_dir, path) = file("[control]\ndeadband = 25.0\n");
        let error = update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap_err();
        assert!(matches!(&error, WriteError::Invalid(e) if e.field == "control.deadband"), "{error}");
        assert_eq!(read(&path), "[control]\ndeadband = 25.0\n");
    }

    #[test]
    fn a_file_that_cannot_be_read_or_parsed_is_reported_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        // 路径是个目录：读不了
        assert!(matches!(update(dir.path(), |_| {}), Err(WriteError::Read(_))));
        let (_dir, path) = file("[control\ntarget_cpu = 30.0\n");
        assert!(matches!(update(&path, |_| {}), Err(WriteError::Parse(_))));
        assert_eq!(read(&path), "[control\ntarget_cpu = 30.0\n");
    }

    #[test]
    fn a_write_that_fails_is_reported_and_the_file_is_left_untouched() {
        let (_dir, path) = file(CONFIG);
        // 临时文件的位置被一个目录占着：谁来写都写不进去，root 也一样
        std::fs::create_dir_all(temporary_path(&path)).unwrap();
        assert!(matches!(update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))), Err(WriteError::Write(_))));
        assert_eq!(read(&path), CONFIG);
    }

    #[test]
    fn the_file_keeps_its_permissions_across_the_replacement() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, path) = file(CONFIG);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600, "改名替换之后文件的权限是临时文件的，所以要照原文件来");
    }

    #[test]
    fn a_symlinked_config_is_followed_to_the_real_file() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        std::fs::write(&real, "[control]\ntarget_cpu = 30.0\n").unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        update(&link, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink(), "链接还是链接");
        assert_eq!(read(&real), "[control]\ntarget_cpu = 45.0\n");
    }

    #[test]
    fn fractional_values_are_written_the_short_way_round() {
        let (_dir, path) = file("[control]\ntarget_cpu = 30.0\n");
        update(&path, |doc| put(doc, "control", "target_cpu", value(f64_for_toml(33.3)))).unwrap();
        assert_eq!(read(&path), "[control]\ntarget_cpu = 33.3\n", "不是 33.29999923706055");
    }
}
```

- [ ] **Step 2：确认失败（第一组）**

Run: `cargo test -p resguard daemon::config_write`
预期：构建失败，`cannot find function update`、`cannot find type WriteError` 等（`put`、`f64_for_toml`、`temporary_path` 同样找不到）。

- [ ] **Step 3：实现（第一组）**——在测试模块上方写入

```rust
//! 运行时修改的写回（总览 §4）：读配置文件 → 按原文改几个键 → 校验 → 原子写回。
//!
//! 用 `toml_edit` 而不是 `toml`：它按原文的排版改值，注释、空行、键的顺序都原样保留；
//! `toml` 的序列化会把整个文件重排，注释全丢。

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item};

use resguard_core::config::{self, ConfigError};

/// 新建配置文件时的权限：本人可读写，其他人只读。已有的文件照它原来的权限。
const NEW_FILE_MODE: u32 = 0o644;

/// 写回失败的原因。每一项都让调用方按「修改只在内存里生效」处理，原因原样进 error 事件。
#[derive(Debug, Clone, PartialEq)]
pub enum WriteError {
    /// 没有配置文件可写：启动时哪里都没有配置文件，环境里又没有 `HOME` 与 `XDG_CONFIG_HOME`（Task 33 定写回的目标）。
    Nowhere,
    /// 现有的文件读不了（没有这个文件不算，那就新建）。
    Read(String),
    /// 现有的文件不是合法的 TOML，改不了。
    Parse(String),
    /// 改完的文本过不了配置校验，所以没写：多半是磁盘上的文件已经被改坏，只是还没重载到。
    Invalid(ConfigError),
    /// 写不进去：没有权限、文件系统只读、路径被占着。
    Write(String),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::Nowhere => write!(f, "没有配置文件可写：环境里没有 HOME，也没有 XDG_CONFIG_HOME"),
            WriteError::Read(reason) => write!(f, "读不了配置文件：{reason}"),
            WriteError::Parse(reason) => write!(f, "配置文件不是合法的 TOML：{reason}"),
            WriteError::Invalid(error) => write!(f, "写回去会是一份不合法的配置：{error}"),
            WriteError::Write(reason) => write!(f, "写不了配置文件：{reason}"),
        }
    }
}

/// 读 `path`，按 `edit` 改，写回去。没有这个文件就新建。
///
/// 返回 `Some(写进去的字节)`：文件变了。返回 `None`：改完与原文一字不差，没有写。
/// 改完的文本先过一遍配置校验，通不过就不落盘：写进文件的一定是一份能用的配置。
pub fn update(path: &Path, edit: impl FnOnce(&mut DocumentMut)) -> Result<Option<Vec<u8>>, WriteError> {
    let text = read(path)?;
    let mut doc: DocumentMut = text.parse::<DocumentMut>().map_err(|error| WriteError::Parse(error.to_string()))?;
    edit(&mut doc);
    let updated = doc.to_string();
    if updated == text {
        return Ok(None);
    }
    config::parse(&updated).map_err(WriteError::Invalid)?;
    let path = real_path(path);
    write_atomically(&path, updated.as_bytes()).map_err(|error| WriteError::Write(error.to_string()))?;
    Ok(Some(updated.into_bytes()))
}

/// 把 `[table]` 里的 `key` 换成 `item`；键或表不存在就建出来（表追加在文件末尾）。
///
/// 已有的键只换值：键和它前面的注释不动，行尾注释挪到新值上。写成行内表（`table = { … }`）的也在里面改。
/// 不能写成 `doc["a"]["b"] = …`：表不存在时它建出来的是行内表，已有的值也不留着行尾注释。
pub fn put(doc: &mut DocumentMut, table: &str, key: &str, mut item: Item) {
    if !doc.get(table).is_some_and(Item::is_table_like) {
        doc.insert(table, toml_edit::table());
    }
    let section = doc.get_mut(table).and_then(Item::as_table_like_mut).expect("上一步保证了它是表");
    let slot = section.entry(key).or_insert(Item::None);
    if let (Some(before), Some(after)) = (slot.as_value(), item.as_value_mut()) {
        *after.decor_mut() = before.decor().clone();
    }
    *slot = item;
}

/// f32 → 写进 TOML 的 f64。直接换算会把 33.3 写成 `33.29999923706055`；
/// 取 f32 最短的十进制写法再读回 f64，写出来就是 `33.3`，解析回 f32 还是原来的值。
pub fn f64_for_toml(value: f32) -> f64 {
    let shortest = if value == value.trunc() { format!("{value:.1}") } else { format!("{value}") };
    shortest.parse().unwrap_or(f64::from(value))
}

/// 没有这个文件按空文档处理：第一次运行时修改会把文件建出来。
fn read(path: &Path) -> Result<String, WriteError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(WriteError::Read(error.to_string())),
    }
}

/// 配置文件是指向别处的符号链接时（dotfiles 一类工具常这么管），改它指向的那个文件，不把链接换成普通文件。
fn real_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 临时文件的位置：同目录下的 `<文件名>.<pid>.tmp`。带着 pid，两个实例共用同一个配置文件时互不干扰。
pub fn temporary_path(path: &Path) -> PathBuf {
    let mut temporary = OsString::from(path.as_os_str());
    temporary.push(format!(".{}.tmp", std::process::id()));
    PathBuf::from(temporary)
}

/// 先写同目录下的临时文件，再改名盖掉原文件：读文件的人不会读到写了一半的配置。
fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // 权限照原文件来：改名替换之后，文件的权限是临时文件的，不照搬就被换成新建时的结果
    let mode = fs::metadata(path).map(|metadata| metadata.permissions().mode() & 0o777).unwrap_or(NEW_FILE_MODE);
    let temporary = temporary_path(path);
    let written = write_temporary(&temporary, bytes, mode).and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        // 没写成的临时文件不留着
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write_temporary(temporary: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(temporary)?;
    // 落到盘上再改名：刚写回的修改不因为断电变成一个空文件
    file.write_all(bytes)?;
    file.sync_all()
}
```

> 勘误（总览 E-16）：`text.parse()` 推断不出目标类型（E0282），写成 `text.parse::<DocumentMut>()`。

出处（读的是 crate 源码）：`put` 里的两条——已有的键不能走 `Table::insert`（它会调 `Key::fmt()`，把键前面的注释清掉），要用 `TableLike::entry`；行尾注释在值的 decor 后缀里（`parser/document.rs` 的 `parse_keyval`），所以换值时把旧值的 decor 抄给新值。小数的写法在 toml_write 0.1.2 的 `value.rs`：整数部分非零且小数为零写成 `45.0`，其余取最短十进制。

- [ ] **Step 4：确认通过（第一组）**

Run: `cargo test -p resguard daemon::config_write`
预期：`11 passed`。

- [ ] **Step 5：提交（第一组）**

```bash
git add crates/resguard Cargo.lock
git commit -m "feat: 运行时修改写回配置文件（按原文改值、先校验、原子替换）"
```

> 勘误（总览 E-21）：这一步加了 `toml_edit` 依赖，`Cargo.lock` 要一起提交。

- [ ] **Step 6：写失败测试（第二组）**——`daemon/mod.rs` 追加 `pub mod settings;`；`daemon/settings.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::config_write::temporary_path;

    /// 一份带注释的配置：`[control]` 里只有目标，`[api]` 里只有 HTTP 开关。
    const CONFIG: &str = "# ResGuard 配置\n\n[control]\ntarget_cpu = 30.0  # 整机目标\n\n[api]\nhttp_enabled = true\n";

    /// 把 `text` 写进临时目录里的 `config.toml`，生效配置指着它。
    fn on_disk(text: &str) -> (tempfile::TempDir, Settings) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        let settings = Settings::new(config::parse(text).unwrap(), Some(path), 8);
        (dir, settings)
    }

    fn read(settings: &Settings) -> String {
        std::fs::read_to_string(settings.path.as_deref().unwrap()).unwrap()
    }

    /// 让写回失败：临时文件的位置被一个目录占着（谁来写都写不进去，root 也一样）。返回那个目录的路径。
    fn block_write(settings: &Settings) -> PathBuf {
        let temporary = temporary_path(settings.path.as_deref().unwrap());
        std::fs::create_dir_all(&temporary).unwrap();
        temporary
    }

    #[test]
    fn effective_values_come_from_the_config_file_and_zero_workers_means_the_core_count() {
        let (_dir, settings) = on_disk("");
        assert_eq!(settings.cpu(), CpuConfig { enabled: true, target: 30.0, deadband: 5.0, max_workers: 8 });
        assert_eq!(settings.overrides(), Overrides::default());
        assert!(!settings.control_overridden() && !settings.http_overridden());
        assert!(settings.http_enabled());
    }

    #[test]
    fn a_change_is_written_to_the_file_keeping_its_comments_and_a_reload_picks_it_up() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(45.0)) };
        let written = settings.set_control(&patch).unwrap();
        let expected = "# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0  # 整机目标\n\n[api]\nhttp_enabled = true\n";
        assert_eq!(read(&settings), expected, "只换了值，注释和排版原样保留");
        assert_eq!(written, WriteBack::Saved(expected.as_bytes().to_vec()));
        // 写进去的内容由调用方当一次配置重载交回来（Task 31）
        assert!(settings.reload(config::parse(&read(&settings)).unwrap()).is_empty());
        assert_eq!((settings.cpu().target, settings.control_overridden()), (45.0, false), "写回了文件：内存与文件一致");
    }

    #[test]
    fn a_value_equal_to_the_file_writes_nothing() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(30.0)) };
        assert_eq!(settings.set_control(&patch).unwrap(), WriteBack::Unchanged);
        assert_eq!(read(&settings), CONFIG);
    }

    #[test]
    fn an_out_of_range_target_is_rejected_and_nothing_changes() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let error = settings.set_control(&ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(150.0)) }).unwrap_err();
        assert_eq!(error.field, "control.target_cpu");
        assert_eq!(settings.cpu().target, 30.0);
        // 跨字段规则同样生效（L9）：死区 5 要求目标落在 5–95
        let error = settings.set_control(&ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(3.0)) }).unwrap_err();
        assert_eq!(error.field, "control.deadband");
        assert_eq!(settings.overrides(), Overrides::default());
        assert_eq!(read(&settings), CONFIG, "被拒的请求不碰文件");
    }

    #[test]
    fn a_change_that_cannot_be_written_stays_in_memory_until_null() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let _obstacle = block_write(&settings);
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(45.0)) };
        assert!(matches!(settings.set_control(&patch).unwrap(), WriteBack::Failed(WriteError::Write(_))));
        assert_eq!((settings.cpu().target, settings.control_overridden()), (45.0, true), "写不进去：修改只在内存里生效");
        assert_eq!(read(&settings), CONFIG);
        // null：放弃这份修改，回到文件里的值。没有要写的了，不再去碰文件
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(None) };
        assert_eq!(settings.set_control(&patch).unwrap(), WriteBack::Unchanged);
        assert_eq!((settings.cpu().target, settings.control_overridden()), (30.0, false));
    }

    #[test]
    fn a_good_write_back_takes_an_earlier_failed_one_along() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let obstacle = block_write(&settings);
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(45.0)) };
        settings.set_control(&patch).unwrap();
        assert!(settings.control_overridden());
        // 障碍撤掉，改另一个开关：上一次没写成的目标一起落盘
        std::fs::remove_dir(obstacle).unwrap();
        assert!(matches!(settings.set_http(&HttpPatch { enabled: Patch::Set(Some(false)) }), WriteBack::Saved(_)));
        assert_eq!(read(&settings), "# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0  # 整机目标\n\n[api]\nhttp_enabled = false\n");
        // 重载之后都写进去了，没有留在内存里的修改
        settings.reload(config::parse(&read(&settings)).unwrap());
        assert!(!settings.control_overridden() && !settings.http_overridden());
    }

    #[test]
    fn a_failed_change_yields_to_a_reload_that_touches_its_key_and_survives_one_that_does_not() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let _obstacle = block_write(&settings);
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(45.0)) };
        settings.set_control(&patch).unwrap();
        // 重载没有动这个键（文件里还是 30）：内存里的修改留着
        settings.reload(config::parse("[store]\nretention_days = 3\n").unwrap());
        assert_eq!((settings.cpu().target, settings.control_overridden()), (45.0, true));
        assert_eq!(settings.config.store.retention_days, 3, "重载本身生效");
        // 别人在文件里改了同一个键：以文件为准
        settings.reload(config::parse("[control]\ntarget_cpu = 50.0\n").unwrap());
        assert_eq!((settings.cpu().target, settings.control_overridden()), (50.0, false));
    }

    #[test]
    fn a_missing_file_is_created_and_an_explicit_worker_cap_wins_over_the_core_count() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::new(Config::default(), Some(dir.path().join("config.toml")), 8);
        let patch = HttpPatch { enabled: Patch::Set(Some(false)) };
        assert_eq!(settings.set_http(&patch), WriteBack::Saved(b"[api]\nhttp_enabled = false\n".to_vec()));
        // 重载之后显式配置生效
        settings.reload(config::parse("[control]\nmax_workers = 2\n[store]\nretention_days = 3\n").unwrap());
        assert_eq!(settings.cpu().max_workers, 2, "显式配置优先于跟随核数的默认值");
        assert_eq!(settings.config.store.retention_days, 3);
    }

    #[test]
    fn without_a_config_file_to_write_to_a_change_only_lives_in_memory() {
        // 启动时哪里都没有配置文件，环境里也没有可以新建它的位置（Task 33 给不出写回的目标）
        let mut settings = Settings::new(Config::default(), None, 8);
        let patch = HttpPatch { enabled: Patch::Set(Some(false)) };
        assert_eq!(settings.set_http(&patch), WriteBack::Failed(WriteError::Nowhere));
        assert!(!settings.http_enabled() && settings.http_overridden(), "修改只在内存里生效");
    }

    #[test]
    fn reload_reports_fields_that_need_a_restart_and_keeps_their_old_values() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let restart = settings.reload(config::parse("[api]\nhttp_listen = \"127.0.0.1:7789\"\n[store]\npath = \"/var/lib/resguard/history.db\"\n").unwrap());
        assert_eq!(restart, vec!["store.path", "api.http_listen"]);
        assert_eq!(settings.config.api.http_listen, "127.0.0.1:7788", "监听地址没变：新值要重启才生效");
        assert_eq!(settings.config.store.path, "~/.local/share/resguard/history.db");
    }

    #[test]
    fn fractional_targets_are_written_the_short_way_round() {
        let (_dir, mut settings) = on_disk("[control]\ntarget_cpu = 30.0\n");
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(33.3)) };
        settings.set_control(&patch).unwrap();
        assert_eq!(read(&settings), "[control]\ntarget_cpu = 33.3\n");
    }
}
```

- [ ] **Step 7：确认失败（第二组）**

Run: `cargo test -p resguard daemon::settings`
预期：构建失败，`cannot find type Settings`。

- [ ] **Step 8：实现（第二组）**——在测试模块上方写入

```rust
//! 生效配置：配置文件里的值，加上写回失败、暂时只在内存里的修改（总览 §4）。
//!
//! `PUT /api/control` 与 `PUT /api/http` 的修改先写回配置文件，再由调用方走一次配置重载
//! （Task 31 的 `reload_config`）。写不进去时修改才留在内存里：`Pending` 记着新值与当时文件里的值，
//! 下一次写回成功时一并落盘；请求里的 `null` 是放弃它。状态里的 `overridden` 表示「内存与配置文件不一致」。

use std::path::PathBuf;

use toml_edit::{value, DocumentMut};

use resguard_api::proto::{ControlPatch, HttpPatch, Patch};
use resguard_core::config::{self, ApiSection, Config, ConfigError, ControlSection, StoreSection};
use resguard_core::controller::{cpu::CpuConfig, memory::MemConfig};

use super::config_write::{f64_for_toml, put, update, WriteError};

/// 写回失败、留在内存里的一次修改：新值，以及写回失败那一刻文件里的值。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pending<T> {
    pub value: T,
    pub file_value: T,
}

/// 还没写回配置文件的运行时修改。写回成功之后是空的。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Overrides {
    pub enabled: Option<Pending<bool>>,
    pub target_cpu: Option<Pending<f32>>,
    pub http_enabled: Option<Pending<bool>>,
}

impl Overrides {
    /// `enabled` 或 `target_cpu` 还有一份没写回。
    pub fn control_overridden(&self) -> bool {
        self.enabled.is_some() || self.target_cpu.is_some()
    }

    /// 装进一份新配置之后还剩什么：某个键在文件里被别人改了，就以文件为准，那份修改不再保留。
    fn after_reload(self, config: &Config) -> Self {
        Self {
            enabled: keeps(self.enabled, config.control.enabled),
            target_cpu: keeps(self.target_cpu, config.control.target_cpu),
            http_enabled: keeps(self.http_enabled, config.api.http_enabled),
        }
    }
}

fn keeps<T: PartialEq>(pending: Option<Pending<T>>, file_value: T) -> Option<Pending<T>> {
    pending.filter(|pending| pending.file_value == file_value)
}

/// 一次运行时修改写回的结果，交给调用方（Task 31）去记事件、走重载。
#[derive(Debug, PartialEq)]
pub enum WriteBack {
    /// 写回成功，带着写进去的内容：接着走一次配置重载。
    Saved(Vec<u8>),
    /// 没有要写的：内存与文件本来就一致。
    Unchanged,
    /// 写不进去，原因在这里：修改只在内存里生效。
    Failed(WriteError),
}

/// 请求里的一个字段落在内存里的结果。`file_value` 是文件里这个键现在的值。
fn settle<T: Copy + PartialEq>(patch: Patch<T>, pending: Option<Pending<T>>, file_value: T) -> Option<Pending<T>> {
    match patch {
        // 没带：之前没写回去的修改留着，等下一次写回
        Patch::Keep => pending,
        // null：放弃没写回去的修改，回到文件里的值
        Patch::Set(None) => None,
        // 与文件里的值一样：没有要写回的
        Patch::Set(Some(value)) if value == file_value => None,
        Patch::Set(Some(value)) => Some(Pending { value, file_value }),
    }
}

pub struct Settings {
    /// 配置文件里的值（最近一次重载的结果）。
    pub config: Config,
    /// 运行时修改写回的配置文件（总览 §4）。没有地方可写时为 `None`：修改只在内存里生效。
    path: Option<PathBuf>,
    pending: Overrides,
    /// 逻辑核数：`max_workers = 0` 时跟随它。
    ncpu: usize,
}

impl Settings {
    pub fn new(config: Config, path: Option<PathBuf>, ncpu: usize) -> Self {
        Self { config, path, pending: Overrides::default(), ncpu }
    }

    /// CPU 控制的生效参数：文件里的值，加上还没写回去的修改。
    pub fn cpu(&self) -> CpuConfig {
        let control = &self.config.control;
        CpuConfig {
            enabled: self.pending.enabled.map_or(control.enabled, |pending| pending.value),
            target: self.pending.target_cpu.map_or(control.target_cpu, |pending| pending.value),
            deadband: control.deadband,
            max_workers: config::max_workers_or_default(control.max_workers, self.ncpu),
        }
    }

    pub fn memory(&self) -> MemConfig {
        let memory = &self.config.memory;
        MemConfig {
            enabled: memory.enabled,
            target_percent: memory.target_percent,
            deadband_percent: memory.deadband_percent,
            safety_floor_percent: memory.safety_floor_percent,
        }
    }

    /// HTTP 开关的生效值。
    pub fn http_enabled(&self) -> bool {
        self.pending.http_enabled.map_or(self.config.api.http_enabled, |pending| pending.value)
    }

    /// `enabled` 或 `target_cpu` 的生效值与配置文件不一致（写回失败）。
    pub fn control_overridden(&self) -> bool {
        self.pending.control_overridden()
    }

    /// HTTP 开关的生效值与配置文件不一致（写回失败）。
    pub fn http_overridden(&self) -> bool {
        self.pending.http_enabled.is_some()
    }

    pub fn overrides(&self) -> Overrides {
        self.pending
    }

    /// `PUT /api/control`：先按配置文件的规则校验，过了才动内存与文件。越界的值被拒，什么都不改。
    pub fn set_control(&mut self, patch: &ControlPatch) -> Result<WriteBack, ConfigError> {
        let file = &self.config.control;
        let enabled = settle(patch.enabled, self.pending.enabled, file.enabled);
        let target_cpu = settle(patch.target_cpu, self.pending.target_cpu, file.target_cpu);
        config::validate(&self.candidate(enabled, target_cpu))?;
        self.pending.enabled = enabled;
        self.pending.target_cpu = target_cpu;
        Ok(self.persist())
    }

    /// `PUT /api/http`。开关是个布尔值，没有范围可校验。
    pub fn set_http(&mut self, patch: &HttpPatch) -> WriteBack {
        self.pending.http_enabled = settle(patch.enabled, self.pending.http_enabled, self.config.api.http_enabled);
        self.persist()
    }

    /// 把内存里没写回去的修改都写一遍。没有要写的就不碰文件。
    fn persist(&mut self) -> WriteBack {
        if self.pending == Overrides::default() {
            return WriteBack::Unchanged;
        }
        let Some(path) = &self.path else {
            return WriteBack::Failed(WriteError::Nowhere);
        };
        let pending = self.pending;
        match update(path, |doc| write_all(doc, pending)) {
            Ok(Some(bytes)) => WriteBack::Saved(bytes),
            Ok(None) => WriteBack::Unchanged,
            Err(error) => WriteBack::Failed(error),
        }
    }

    /// 生效值（含这次请求）叠到配置上，只用来跑校验。
    fn candidate(&self, enabled: Option<Pending<bool>>, target_cpu: Option<Pending<f32>>) -> Config {
        Config {
            control: ControlSection {
                enabled: enabled.map_or(self.config.control.enabled, |pending| pending.value),
                target_cpu: target_cpu.map_or(self.config.control.target_cpu, |pending| pending.value),
                ..self.config.control.clone()
            },
            ..self.config.clone()
        }
    }

    /// 配置重载。没写回去的修改，这次重载没动它那个键的才保留；需要重启才生效的字段维持旧值，
    /// 并返回它们的名单供调用方告警。
    pub fn reload(&mut self, new: Config) -> Vec<&'static str> {
        let restart = config::reload::restart_required(&self.config, &new);
        self.pending = self.pending.after_reload(&new);
        self.config = Config {
            store: StoreSection { path: self.config.store.path.clone(), ..new.store },
            api: ApiSection { http_listen: self.config.api.http_listen.clone(), ..new.api },
            control: new.control,
            memory: new.memory,
        };
        restart
    }
}

fn write_all(doc: &mut DocumentMut, pending: Overrides) {
    if let Some(Pending { value: new, .. }) = pending.enabled {
        put(doc, "control", "enabled", value(new));
    }
    if let Some(Pending { value: new, .. }) = pending.target_cpu {
        put(doc, "control", "target_cpu", value(f64_for_toml(new)));
    }
    if let Some(Pending { value: new, .. }) = pending.http_enabled {
        put(doc, "api", "http_enabled", value(new));
    }
}
```

- [ ] **Step 9：确认通过（第二组）**

Run: `cargo test -p resguard daemon::`
预期：`22 passed`（`daemon::config_write` 11 个，`daemon::settings` 11 个）。

- [ ] **Step 10：提交（第二组）**

```bash
git add crates/resguard/src
git commit -m "feat: 生效配置与运行时修改写回失败时的处理"
```

## Task 25：崩溃风暴（架构说明 §7）

**Files:**
- Create: `crates/resguard/src/daemon/storm.rs`
- Modify: `crates/resguard/src/daemon/mod.rs`（加 `pub mod storm;`）

> 架构说明 §7：「CPU worker 异常退出：下一 tick 自然补回；同分钟退出 > 3 次 → 降速并记 error。」「降速」在控制律里已有落点——`CpuState::suspended_until`，暂停期内 D 只降不升（子计划 1 Task 7）。本任务做计数与触发：滚动 60 秒窗口内退出超过 3 次即触发，暂停 60 秒。
>
> **D-12（计划补充，基线只写了 CPU worker）**：同一条规则也用于 holder——触发后 60 秒内不重建（`MemState::suspended_until`，子计划 1 Task 10 Step 11–15）。没有它，holder 若在非底线状态下反复退出，就会每秒重建一次。两类的触发都只在「进入暂停」时报一次事件；暂停期内再次触发只是延长，不重复刷屏。

- [ ] **Step 1：写失败测试**——`daemon/mod.rs` 追加 `pub mod storm;`；`storm.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_exits_in_a_minute_are_not_a_storm() {
        let mut storm = Storm::default();
        for tick in 0..3 {
            let (next, triggered) = storm.record(tick * 1_000);
            assert!(!triggered);
            assert!(!next.holding(tick * 1_000));
            storm = next;
        }
    }

    #[test]
    fn the_fourth_exit_within_a_minute_starts_a_hold() {
        let mut storm = Storm::default();
        for tick in 0..3 {
            storm = storm.record(tick * 1_000).0;
        }
        let (storm, triggered) = storm.record(3_000);
        assert!(triggered);
        assert!(storm.holding(62_999));
        assert!(!storm.holding(63_000), "60 秒后结束");
    }

    #[test]
    fn exits_older_than_the_window_are_forgotten() {
        let mut storm = Storm::default();
        for tick in [0, 10, 20] {
            storm = storm.record(tick * 1_000).0;
        }
        // 第 4 次退出离第 1 次已超过一分钟：窗口里只剩 3 次，不算风暴
        let (storm, triggered) = storm.record(61_000);
        assert!(!triggered);
        assert!(!storm.holding(61_000));
    }

    #[test]
    fn a_storm_during_a_hold_extends_it_without_reporting_a_new_one() {
        let mut storm = Storm::default();
        for tick in 0..4 {
            storm = storm.record(tick * 1_000).0;
        }
        for tick in 10..14 {
            let (next, triggered) = storm.record(tick * 1_000);
            assert!(!triggered, "暂停期内再次触发的只是延长，不重复报事件");
            storm = next;
        }
        assert!(storm.holding(72_999));
        assert!(!storm.holding(73_000));
    }
}
```

> 勘误（总览 E-17）：第 4 次退出发生在 13_000，`STORM_HOLD_MS = 60_000`，暂停到 73_000；原写 `holding(73_999)` 与 `!holding(74_000)`，多算了 1000 毫秒。断言验证的仍是「暂停恰好在 hold_until 结束」。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard daemon::storm`
预期：构建失败，`cannot find type Storm`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! 崩溃风暴（架构说明 §7）：同一类子进程一分钟内退出超过 3 次 → 暂停 60 秒，并报一次 error。
//! worker 的暂停落在 `CpuState::suspended_until`（D 只降不升），holder 的暂停落在 `MemState::suspended_until`
//! （不重建、持有量不动）。状态按值进、按值出，不读真实时间。

use std::collections::VecDeque;

/// 滚动窗口内退出超过这个数就算风暴。
pub const STORM_EXITS: u32 = 3;
pub const STORM_WINDOW_MS: i64 = 60_000;
/// 风暴暂停的时长。
pub const STORM_HOLD_MS: i64 = 60_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Storm {
    /// 窗口内各次退出的时间（Unix 毫秒）。
    exits: VecDeque<i64>,
    hold_until: i64,
}

impl Storm {
    /// 记一次退出。第二个返回值：是否刚刚进入一次新的暂停（调用方据此记 error）。
    pub fn record(self, now_ms: i64) -> (Storm, bool) {
        let mut exits: VecDeque<i64> = self.exits.iter().copied().filter(|ts| now_ms - ts < STORM_WINDOW_MS).collect();
        exits.push_back(now_ms);
        if exits.len() as u32 > STORM_EXITS {
            let just_started = !self.holding(now_ms);
            return (Storm { exits: VecDeque::new(), hold_until: now_ms + STORM_HOLD_MS }, just_started);
        }
        (Storm { exits, hold_until: self.hold_until }, false)
    }

    pub fn holding(&self, now_ms: i64) -> bool {
        now_ms < self.hold_until
    }
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard daemon::storm`
预期：`4 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard/src
git commit -m "feat: 崩溃风暴——一分钟内退出超过 3 次暂停 60 秒"
```

## Task 26：运行时目录与单实例锁（定案 M3）

**Files:**
- Create: `crates/resguard/src/daemon/paths.rs`、`crates/resguard/src/daemon/lock.rs`
- Modify: `crates/resguard/src/daemon/mod.rs`（加 `pub mod paths;`、`pub mod lock;`）
- Modify: `crates/resguard/Cargo.toml`（`[dependencies]` 加 `libc = { workspace = true }`）

> 规格说明 §5.1 与定案 M3：socket 在 `$XDG_RUNTIME_DIR/resguard.sock`，回退 `/run/resguard.sock`；启动时先在 socket 所在目录的锁文件上加 `flock`，拿到锁之后才创建或清理 socket 文件；拿不到锁就放弃启动，不碰 socket 文件。系统实例与用户实例可能各在自己的运行时目录并行运行——Phase 1 只探测并告警。

- [ ] **Step 1：写失败测试**——`daemon/mod.rs` 追加两行 `pub mod`；`Cargo.toml` 的 `[dependencies]` 追加 `libc = { workspace = true }`。`paths.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_runtime_dir_wins_and_run_is_the_fallback() {
        assert_eq!(runtime_dir(Some(OsStr::new("/run/user/1000"))), PathBuf::from("/run/user/1000"));
        assert_eq!(runtime_dir(None), PathBuf::from("/run"));
        assert_eq!(socket_path(Path::new("/run/user/1000")), PathBuf::from("/run/user/1000/resguard.sock"));
        assert_eq!(lock_path(Path::new("/run")), PathBuf::from("/run/resguard.lock"));
    }

    #[test]
    fn an_empty_variable_counts_as_unset() {
        assert_eq!(runtime_dir(Some(OsStr::new(""))), PathBuf::from("/run"));
        assert_eq!(client_candidates(Some(OsStr::new(""))), vec![PathBuf::from("/run/resguard.sock")]);
    }

    #[test]
    fn clients_try_the_user_socket_before_the_system_one() {
        assert_eq!(
            client_candidates(Some(OsStr::new("/run/user/1000"))),
            vec![PathBuf::from("/run/user/1000/resguard.sock"), PathBuf::from("/run/resguard.sock")]
        );
    }

    #[test]
    fn the_own_socket_is_never_a_foreign_instance() {
        let own = PathBuf::from("/run/resguard.sock");
        assert!(!other_sockets(&own).contains(&own));
        assert!(other_sockets(Path::new("/nowhere/resguard.sock")).contains(&own));
    }

    #[test]
    fn only_live_listeners_count_as_instances() {
        let dir = tempfile::tempdir().unwrap();
        let dead = dir.path().join("dead.sock");
        std::fs::write(&dead, "残留的 socket 文件").unwrap();
        let live = dir.path().join("live.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&live).unwrap();
        assert_eq!(listening([dead, live.clone(), dir.path().join("missing.sock")]), vec![live]);
    }
}
```

> 勘误（总览 E-18）：含非 ASCII 的字节串字面量编译不过，改成普通字符串。

`lock.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    /// 「释放之后可以再拿」要等一等。同一进程里别的线程如果正处在 spawn 的 fork 与 exec 之间，
    /// 那个子进程此刻继承着刚丢弃的锁文件或监听套接字（exec 时才关）：flock 仍被占着，socket 仍连得上。
    /// 真实运行碰不上这个窗口：daemon 在启动之初、拉起任何子进程之前拿锁（Task 33）。
    /// 只对 `AlreadyRunning` 重试，别的错误照常立刻返回。
    fn acquire_once_released(dir: &Path) -> Result<InstanceLock, LockError> {
        let deadline = std::time::Instant::now() + RELEASE_WAIT;
        loop {
            let result = acquire(dir);
            if !matches!(result, Err(LockError::AlreadyRunning(_))) || std::time::Instant::now() >= deadline {
                return result;
            }
            std::thread::sleep(RELEASE_POLL);
        }
    }

    /// 等描述符真正释放的上限与间隔：继承窗口只是一次 spawn 的 fork→exec，通常几毫秒
    const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
    const RELEASE_POLL: std::time::Duration = std::time::Duration::from_millis(5);

    #[test]
    fn a_stale_socket_file_is_removed_once_the_lock_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("resguard.sock"), b"stale").unwrap();
        let lock = acquire(dir.path()).unwrap();
        assert!(!lock.socket_path().exists(), "残留文件已清掉，等绑定的时候再建");
        assert!(dir.path().join("resguard.lock").exists());
    }

    #[test]
    fn the_lock_is_exclusive_per_directory_and_freed_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let lock = acquire(dir.path()).unwrap();
        assert_eq!(acquire(dir.path()).unwrap_err(), LockError::AlreadyRunning(paths::socket_path(dir.path())));
        drop(lock);
        assert!(acquire_once_released(dir.path()).is_ok(), "释放之后可以再拿");
    }

    #[test]
    fn a_live_listener_that_does_not_hold_the_lock_blocks_startup_and_keeps_its_socket() {
        let dir = tempfile::tempdir().unwrap();
        let socket = paths::socket_path(dir.path());
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert_eq!(acquire(dir.path()).unwrap_err(), LockError::AlreadyRunning(socket.clone()));
        assert!(socket.exists(), "别人的 socket 文件不动");
        drop(listener);
        assert!(acquire_once_released(dir.path()).is_ok(), "监听者走了之后可以启动");
    }

    #[test]
    fn a_missing_lock_directory_is_reported_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let error = acquire(&dir.path().join("nope")).unwrap_err();
        assert!(matches!(error, LockError::Io(_)), "不替用户新建目录：运行时目录应当由系统提供，实际 {error:?}");
    }
}
```

> 勘误（总览 E-44）：这个测试与 `a_live_listener_*` 在并行下偶发失败（`AlreadyRunning`）。同一测试进程里别的线程的 `spawn` 正处在 fork 与 exec 之间时，子进程继承着刚丢弃的锁文件或监听套接字，到 exec 才关，这段时间里 flock 仍被占、socket 仍连得上。生产不受影响（守护进程在拉起任何子进程之前就拿锁）。只动测试：加上有界重试的 `acquire_once_released`，用在两处「释放之后可以再拿」的断言上，断言消息不变。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard daemon::paths daemon::lock`
预期：构建失败，`cannot find` `runtime_dir` / `acquire`。

- [ ] **Step 3：最小实现**

`paths.rs` 在测试模块上方写入：

```rust
//! 运行时目录与 socket 路径（规格 §5.1）：`$XDG_RUNTIME_DIR/resguard.sock`，回退 `/run/resguard.sock`。
//! 锁文件与 socket 同目录（定案 M3）。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub const SOCKET_NAME: &str = "resguard.sock";
pub const LOCK_NAME: &str = "resguard.lock";
/// 没有 `$XDG_RUNTIME_DIR`（通常是 root 起的系统实例）时的回退目录。
pub const FALLBACK_RUNTIME_DIR: &str = "/run";
/// 各用户运行时目录的上级目录：用来看别的运行时目录里有没有实例。
const USER_RUNTIME_PARENT: &str = "/run/user";

/// socket 与锁文件所在的目录。`$XDG_RUNTIME_DIR` 设了但为空，按没设处理。
pub fn runtime_dir(xdg_runtime_dir: Option<&OsStr>) -> PathBuf {
    match xdg_runtime_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(FALLBACK_RUNTIME_DIR),
    }
}

pub fn socket_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(SOCKET_NAME)
}

pub fn lock_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(LOCK_NAME)
}

/// 客户端依次尝试的 socket：先用户运行时目录，再回退目录。
pub fn client_candidates(xdg_runtime_dir: Option<&OsStr>) -> Vec<PathBuf> {
    let user = xdg_runtime_dir.filter(|dir| !dir.is_empty()).map(|dir| PathBuf::from(dir).join(SOCKET_NAME));
    user.into_iter().chain(Some(PathBuf::from(FALLBACK_RUNTIME_DIR).join(SOCKET_NAME))).collect()
}

/// 本实例之外可能出现的 socket：回退目录里的，以及各用户运行时目录里的。
pub fn other_sockets(own_socket: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![PathBuf::from(FALLBACK_RUNTIME_DIR).join(SOCKET_NAME)];
    if let Ok(entries) = std::fs::read_dir(USER_RUNTIME_PARENT) {
        candidates.extend(entries.flatten().map(|entry| entry.path().join(SOCKET_NAME)));
    }
    candidates.into_iter().filter(|path| path != own_socket).collect()
}

/// 这些 socket 里正在监听的那些。连得上就是在监听；残留的 socket 文件连不上，不算。
pub fn listening(sockets: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    sockets.into_iter().filter(|path| std::os::unix::net::UnixStream::connect(path).is_ok()).collect()
}

/// 别的运行时目录里正在运行的实例（定案 M3 第 3 点：只探测，不拒绝启动）。
pub fn foreign_instances(own_socket: &Path) -> Vec<PathBuf> {
    listening(other_sockets(own_socket))
}
```

`lock.rs` 在测试模块上方写入：

```rust
//! 单实例保护（定案 M3）：先在运行时目录的锁文件上 flock，拿到锁之后才创建或清理 socket 文件。
//! 拿不到锁说明这个目录已有实例在运行：放弃启动，不碰 socket 文件。

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use super::paths;

#[derive(Debug, PartialEq, Eq)]
pub enum LockError {
    /// 这个目录里已有实例在运行。附它的 socket 路径。
    AlreadyRunning(PathBuf),
    Io(String),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::AlreadyRunning(path) => write!(f, "运行时目录里已有 ResGuard 实例在运行（{}），不重复启动", path.display()),
            LockError::Io(message) => write!(f, "{message}"),
        }
    }
}

/// 持有锁的句柄。丢弃即释放锁；`socket_path()` 是之后应当绑定的路径。
#[derive(Debug)]
pub struct InstanceLock {
    /// 只为持锁而活着：句柄不关，flock 就在，丢弃即释放。没有读它的地方，所以带下划线。
    _file: File,
    socket_path: PathBuf,
}

impl InstanceLock {
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }
}

/// 拿锁并清场。失败时不碰 socket 文件。
pub fn acquire(runtime_dir: &Path) -> Result<InstanceLock, LockError> {
    let lock_path = paths::lock_path(runtime_dir);
    let file = OpenOptions::new().create(true).truncate(false).read(true).write(true).mode(0o600).open(&lock_path)
        .map_err(|e| LockError::Io(format!("无法打开锁文件 {}：{e}（运行时目录由系统提供；macOS 上请设置 XDG_RUNTIME_DIR）", lock_path.display())))?;
    // SAFETY: 描述符是刚打开的有效文件；flock 只作用于它。
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::EWOULDBLOCK) => Err(LockError::AlreadyRunning(paths::socket_path(runtime_dir))),
            _ => Err(LockError::Io(format!("无法加锁 {}：{error}", lock_path.display()))),
        };
    }
    let socket_path = paths::socket_path(runtime_dir);
    // 拿到了锁却还有人在这个 socket 上监听：对方不守锁（例如旧版本留下的实例）。不接管，放弃启动。
    if paths::listening([socket_path.clone()]).len() == 1 {
        return Err(LockError::AlreadyRunning(socket_path));
    }
    // 没有人在听：残留的 socket 文件清掉，绑定的时候会重新创建
    std::fs::remove_file(&socket_path)
        .or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
        .map_err(|e| LockError::Io(format!("无法清理残留的 socket {}：{e}", socket_path.display())))?;
    Ok(InstanceLock { file, socket_path })
}
```

> 勘误（2026-12-16，总览 E-18、E-20）：`InstanceLock` 补 `#[derive(Debug)]`，测试的 `unwrap_err()` 要求 Ok 类型实现 Debug；`file` 从不被读取，改名 `_file` 并加注释。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard daemon::paths daemon::lock`
预期：`paths` 5 个、`lock` 4 个，共 `9 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard Cargo.lock
git commit -m "feat: 运行时目录与 flock 单实例保护"
```

> 勘误（总览 E-21）：这一步加了 `libc` 依赖，`Cargo.lock` 要一起提交。

## Task 27：`resguard worker` 子命令

**Files:**
- Create: `crates/resguard/src/daemon/worker_main.rs`、`crates/resguard/tests/worker.rs`
- Modify: `crates/resguard/src/daemon/mod.rs`（加 `pub mod worker_main;`）、`crates/resguard/src/main.rs`（替换为带子命令的解析）
- Modify: `crates/resguard/Cargo.toml`（`[dev-dependencies]` 加 `libc = { workspace = true }`）

> `LoadManager` 用本二进制把自己再拉起来一次：`worker --role cpu` 或 `worker --role mem --block-size N`（macOS 另带 `--parent PID`），协议见子计划 2 Task 14、16、18。本任务是子进程一侧的最后一道安全闸（规格 §7）：设不了 nice / `oom_score_adj` 就不干活，直接退出（D-22）。
>
> `worker` 是内部子命令，`--help` 里不列出（`hide`），但写在这里是因为它必须最先可用：本任务之后的守护进程测试拉的都是真的 `resguard worker`。

- [ ] **Step 1：写失败测试**——`crates/resguard/tests/worker.rs`

```rust
//! 真正的 `resguard worker` 子进程（规格 §8：load 用真实 spawn 测）：按命令吃 CPU、报告驻留量、收不到心跳自退。

use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use resguard_core::load::lines::{spawn_line_reader, Line};

const MIB: u64 = 1 << 20;

struct Worker(Option<Child>);

impl Worker {
    fn spawn(args: &[&str]) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_resguard")).arg("worker").args(args)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().expect("拉起 worker");
        Self(Some(child))
    }

    fn pid(&self) -> u32 {
        self.0.as_ref().expect("worker 还在").id()
    }

    fn stdin(&mut self) -> &mut ChildStdin {
        self.0.as_mut().expect("worker 还在").stdin.as_mut().expect("stdin 已接通")
    }

    /// 关闭 stdin：对子进程来说就是"父进程不在了"。
    fn close_stdin(&mut self) {
        self.0.as_mut().expect("worker 还在").stdin.take();
    }

    /// 接管 stdout，放进读线程。
    fn stdout(&mut self) -> Receiver<Line> {
        let stdout = self.0.as_mut().expect("worker 还在").stdout.take().expect("stdout 已接通");
        spawn_line_reader(stdout)
    }

    /// 最多等 `limit` 这么久让它自己退出；返回它的退出码。
    fn exit_code_within(&mut self, limit: Duration) -> Option<i32> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if let Some(status) = self.0.as_mut().expect("worker 还在").try_wait().expect("查询 worker 状态") {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }

    /// 等它退出，返回 (退出码, 它用掉的 CPU 秒数)。
    fn finish(mut self) -> (i32, f64) {
        wait_and_measure(self.0.take().expect("worker 还在").id())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// 等子进程退出，返回 (退出码, CPU 秒数)。用 `wait4` 而不是 `Child::wait`：后者拿不到 rusage。
fn wait_and_measure(pid: u32) -> (i32, f64) {
    let mut status: libc::c_int = 0;
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 rusage 的合法初值
    // SAFETY: pid 是本测试拉起的子进程；status 与 usage 指向有效的缓冲区。
    let waited = unsafe { libc::wait4(pid as libc::pid_t, &mut status, 0, &mut usage) };
    assert_eq!(waited as u32, pid, "等待子进程失败：{}", std::io::Error::last_os_error());
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    (libc::WEXITSTATUS(status), seconds(usage.ru_utime) + seconds(usage.ru_stime))
}

/// 依次读 holder 的报告，直到 `accept` 认可；返回那个驻留量。最多等 15 秒。
/// holder 每 1 秒才回报一次，而且它的节拍比这边的等待起步晚：单次等满 1 秒没有报告是正常的，接着等。
/// 只有 holder 退出或报告通道断开才算失败。
fn wait_for_report(reports: &Receiver<Line>, accept: impl Fn(u64) -> bool) -> u64 {
    for _ in 0..15 {
        match reports.recv_timeout(Duration::from_secs(1)) {
            Ok(Line::Data(text)) => {
                let report: serde_json::Value = serde_json::from_str(&text).expect("报告是 JSON");
                let resident = report["resident"].as_u64().expect("报告里有 resident");
                if accept(resident) {
                    return resident;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Line::Eof) | Err(RecvTimeoutError::Disconnected) => {
                panic!("holder 退出或报告通道断开，没有等到符合条件的报告")
            }
        }
    }
    panic!("15 秒内没有等到符合条件的报告");
}

#[test]
fn a_cpu_worker_burns_roughly_the_granted_duty_and_leaves_when_stdin_closes() {
    let mut worker = Worker::spawn(&["--role", "cpu"]);
    let started = Instant::now();
    writeln!(worker.stdin(), "{{\"duty\":0.5}}").unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    // 规格说明 §7：worker 默认 nice 10
    // SAFETY: getpriority 只读取指定进程的优先级。
    assert_eq!(unsafe { libc::getpriority(libc::PRIO_PROCESS, worker.pid() as libc::id_t) }, 10);
    let wall = started.elapsed().as_secs_f64();
    worker.close_stdin();
    let (code, cpu) = worker.finish();
    let duty = cpu / wall;
    assert_eq!(code, 0);
    assert!((0.35..=0.65).contains(&duty), "占空比 0.5 实测 {duty}（CPU {cpu:.2} s / 墙钟 {wall:.2} s）");
}

#[test]
fn a_holder_reports_its_residency_and_releases_on_command() {
    let mut worker = Worker::spawn(&["--role", "mem", "--block-size", &(4 * MIB).to_string()]);
    let reports = worker.stdout();
    writeln!(worker.stdin(), "{{\"target_bytes\":{}}}", 32 * MIB).unwrap();
    let held = wait_for_report(&reports, |resident| resident >= 28 * MIB);
    assert!(held <= 64 * MIB, "持有 32 MiB 时驻留量 {held}");
    writeln!(worker.stdin(), "{{\"target_bytes\":0}}").unwrap();
    let released = wait_for_report(&reports, |resident| resident + 16 * MIB <= held);
    assert!(released < held, "释放后驻留量应明显下降：{released}");
    worker.close_stdin();
    assert_eq!(worker.finish().0, 0);
}

#[test]
fn a_worker_exits_by_itself_when_the_heartbeat_stops() {
    // 孤儿保护的心跳兜底（架构说明 §5）：占空比 0，只等心跳；10 秒收不到任何帧就自退
    let mut worker = Worker::spawn(&["--role", "cpu"]);
    writeln!(worker.stdin(), "{{\"duty\":0}}").unwrap();
    assert_eq!(worker.exit_code_within(Duration::from_secs(20)), Some(0), "心跳超时后应自己退出");
}

#[test]
fn a_holder_without_a_block_size_refuses_to_run() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard")).args(["worker", "--role", "mem"]).output().expect("拉起 worker");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--block-size"));
}
```

> 勘误（总览 E-22）：`wait_for_report` 原把 `Err(_)` 与 `Line::Eof` 一起当成失败，可 `recv_timeout(1s)` 的 `Timeout` 也落在 `Err(_)` 里。holder 每 1 秒才回报一次，节拍又比测试的等待起步晚，测试稳定在 1.01 秒失败。改成 `Timeout` 接着等、只有 `Eof` 与 `Disconnected` 算失败；注释里的「10 秒」与循环、末尾 panic 的「15 秒」不一致，改成 15 秒。断言未动。

- [ ] **Step 2：确认失败**——`main.rs` 还是不带子命令的骨架，`resguard worker …` 被 clap 拒绝（退出码 2）。

Run: `cargo test -p resguard --test worker`
预期：4 个全部 `FAILED`——子进程立刻退出，stdin 写不进去或占空比实测为 0。

- [ ] **Step 3：最小实现**

`daemon/worker_main.rs`：

```rust
//! `resguard worker` 子命令的入口：守护进程把自己再拉起来一次，扮演 CPU worker 或内存 holder。
//! 这里是子进程一侧的最后一道安全闸（规格 §7）：设不了 nice / oom_score_adj 就不干活。

use std::io;
use std::time::Duration;

#[cfg(target_os = "macos")]
use resguard_core::load;
use resguard_core::load::{clock::SystemClock, cpu_worker, lines, mem_holder, region::HoldRegion};

/// 正常退出。
pub const EXIT_OK: i32 = 0;
/// 申请或持有内存失败。守护进程按定案 M1 处理。
pub const EXIT_HOLD_FAILED: i32 = 1;
/// 准备工作失败（设不了 nice / oom_score_adj、建不了持有区）：没干活就退出。
pub const EXIT_SETUP_FAILED: i32 = 2;

/// holder 每个 tick 读一次 RSS、回报一行，与守护进程的采样同节拍。
const HOLDER_TICK: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum WorkerRole {
    Cpu,
    Mem,
}

/// 子进程的 main：返回退出码。
pub fn run(role: WorkerRole, block_size: Option<usize>, parent: Option<u32>) -> i32 {
    watch_parent(parent);
    match (role, block_size) {
        (WorkerRole::Cpu, _) => run_cpu(),
        (WorkerRole::Mem, Some(block_size)) => run_mem(block_size),
        (WorkerRole::Mem, None) => {
            eprintln!("resguard worker: --role mem 需要 --block-size");
            EXIT_SETUP_FAILED
        }
    }
}

fn run_cpu() -> i32 {
    if let Err(e) = cpu_worker::apply_nice(cpu_worker::WORKER_NICE) {
        eprintln!("resguard worker: 设不了 nice {}，不产生负载：{e}", cpu_worker::WORKER_NICE);
        return EXIT_SETUP_FAILED;
    }
    let control = lines::spawn_line_reader(io::stdin());
    // stdin 关闭与心跳超时都是正常退出
    match cpu_worker::run_loop(&SystemClock, &control, cpu_worker::HEARTBEAT_TIMEOUT_US) {
        cpu_worker::ExitReason::ParentGone | cpu_worker::ExitReason::HeartbeatLost => EXIT_OK,
    }
}

fn run_mem(block_size: usize) -> i32 {
    if let Err(e) = mem_holder::apply_oom_score_adj() {
        eprintln!("resguard worker: 设不了 oom_score_adj，不持有内存：{e}");
        return EXIT_SETUP_FAILED;
    }
    let mut region = match HoldRegion::new(block_size, 0) {
        Ok(region) => region,
        Err(e) => {
            eprintln!("resguard worker: 建不了持有区：{e}");
            return EXIT_SETUP_FAILED;
        }
    };
    let control = lines::spawn_line_reader(io::stdin());
    let mut output = io::stdout().lock();
    let heartbeat = Duration::from_micros(cpu_worker::HEARTBEAT_TIMEOUT_US as u64);
    match mem_holder::run_holder(&mut region, &control, &mut output, HOLDER_TICK, heartbeat) {
        mem_holder::HolderExit::TargetGone | mem_holder::HolderExit::HeartbeatLost => EXIT_OK,
        mem_holder::HolderExit::Failed => EXIT_HOLD_FAILED,
    }
}

/// macOS 没有 PDEATHSIG：父进程把自己的 pid 传下来，子进程用 kqueue 监听它。失败时只剩心跳兜底。
#[cfg(target_os = "macos")]
fn watch_parent(parent: Option<u32>) {
    match parent {
        Some(pid) => {
            if let Err(e) = load::orphan::watch_parent_exit(pid) {
                eprintln!("resguard worker: 监听不了父进程，只剩心跳兜底：{e}");
            }
        }
        None => eprintln!("resguard worker: 没有 --parent，只剩心跳兜底"),
    }
}

#[cfg(not(target_os = "macos"))]
fn watch_parent(_parent: Option<u32>) {}
```

> 勘误（总览 E-23）：`Write` 没用到；`load::{self, …}` 的 `self` 只在 macOS 分支用到，Linux 上是未使用的导入（`-D warnings` 报错）。去掉 `Write`，`use resguard_core::load;` 加 `#[cfg(target_os = "macos")]`。

`crates/resguard/src/main.rs` 整体替换为：

```rust
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use resguard::daemon::worker_main::{self, WorkerRole};

#[derive(Parser)]
#[command(name = "resguard", version, about = "把 CPU 与内存利用率维持在设定水平线的轻量守护进程")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 内部使用：守护进程把自己再拉起来一次，扮演 CPU worker 或内存 holder
    #[command(hide = true)]
    Worker {
        #[arg(long, value_enum)]
        role: WorkerRole,
        /// holder 的块尺寸（字节）
        #[arg(long)]
        block_size: Option<usize>,
        /// 父进程 pid（macOS 上子进程用它监听父进程退出）
        #[arg(long)]
        parent: Option<u32>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let Command::Worker { role, block_size, parent } = cli.command;
    ExitCode::from(worker_main::run(role, block_size, parent) as u8)
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard`
预期：`tests/worker.rs` 为 `4 passed`（心跳那个要等 10 秒左右），`tests/cli.rs` 为 `1 passed`。

如果 `a_cpu_worker_burns_roughly…` 的实测占空比明显偏高：先查子计划 2 Task 13 的时钟——macOS 上 `clock_gettime` 没有线程 CPU 时钟，`cpu_us` 必须走 `getrusage` 分支。**不要放宽容差。**

- [ ] **Step 5：提交**

```bash
git add crates
git commit -m "feat: resguard worker 子命令——CPU worker 与内存 holder 的进程入口"
```

## Task 28：HTTP/1.1 编解码与 API 客户端

**Files:**
- Create: `crates/resguard-api/src/http1.rs`、`crates/resguard/src/client.rs`
- Modify: `crates/resguard-api/src/lib.rs`（加 `pub mod http1;`）、`crates/resguard/src/lib.rs`（加 `pub mod client;`）

> CLI 与 TUI 都是 API 客户端，走 Unix socket。客户端只做一件事——发一个请求、读一个应答——所以这里手写约百行 HTTP/1.1，不引入 tower / hyper（它们本来就不在工作区依赖里）。编解码放在 `resguard-api`：协议两侧归同一个 crate，路由测试也用它发请求。

- [ ] **Step 1：写失败测试（编解码）**——`resguard-api/src/lib.rs` 加 `pub mod http1;`；`http1.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    /// `head` 是完整的起始行与响应头，以空行（`\r\n\r\n`）结尾；后面直接跟正文。
    fn message(head: &str, body: &str) -> Vec<u8> {
        format!("{head}{body}").into_bytes()
    }

    #[test]
    fn a_request_is_one_http11_message() {
        let mut bytes = Vec::new();
        write_request(&mut bytes, "PUT", "/api/control", Some(r#"{"target_cpu":45}"#)).unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "PUT /api/control HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 17\r\nConnection: close\r\n\r\n{\"target_cpu\":45}"
        );
        let mut bytes = Vec::new();
        write_request(&mut bytes, "POST", "/api/cleanup", None).unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), "POST /api/cleanup HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }

    #[test]
    fn a_request_round_trips() {
        let mut bytes = Vec::new();
        write_request(&mut bytes, "PUT", "/api/http", Some(r#"{"enabled":false}"#)).unwrap();
        assert_eq!(
            read_request(&mut bytes.as_slice()).unwrap(),
            Request { method: "PUT".into(), path: "/api/http".into(), body: r#"{"enabled":false}"#.into() }
        );
    }

    #[test]
    fn a_response_is_read_by_content_length() {
        let bytes = message("HTTP/1.1 200 OK\r\nContent-Length: 17\r\n\r\n", r#"{"enabled":false}"#);
        assert_eq!(read_response(&mut bytes.as_slice()).unwrap(), Response { status: 200, body: br#"{"enabled":false}"#.to_vec() });
    }

    #[test]
    fn a_response_without_content_length_is_read_to_the_end() {
        let bytes = message("HTTP/1.1 200 OK\r\n\r\n", "hello");
        assert_eq!(read_response(&mut bytes.as_slice()).unwrap(), Response { status: 200, body: b"hello".to_vec() });
    }

    #[test]
    fn a_message_keeps_the_headers() {
        let bytes = message("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nX-Content-Type-Options: nosniff\r\nContent-Length: 2\r\n\r\n", "ok");
        let read = read_message(&mut bytes.as_slice()).unwrap();
        assert_eq!((read.status, read.body.clone()), (200, b"ok".to_vec()));
        // 名字一律小写、值去掉首尾空白；查的时候不分大小写
        assert_eq!(read.header("content-type"), Some("text/html"));
        assert_eq!(read.header("Content-Type"), Some("text/html"));
        assert_eq!(read.header("cache-control"), None);
    }

    #[test]
    fn a_chunked_response_is_rejected_instead_of_misread() {
        let bytes = message("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n", "5\r\nhello\r\n0\r\n\r\n");
        assert!(read_response(&mut bytes.as_slice()).unwrap_err().to_string().contains("分块"));
    }

    #[test]
    fn a_truncated_or_empty_answer_is_an_error_not_an_empty_success() {
        let mut truncated: &[u8] = b"HTTP/1.1 200 O";
        assert!(read_response(&mut truncated).is_err());
        let mut empty: &[u8] = b"";
        assert!(read_response(&mut empty).is_err());
    }

    #[test]
    fn a_written_response_round_trips() {
        let mut bytes = Vec::new();
        write_response(&mut bytes, 503, br#"{"code":"store_unavailable"}"#).unwrap();
        assert_eq!(read_response(&mut bytes.as_slice()).unwrap(), Response { status: 503, body: br#"{"code":"store_unavailable"}"#.to_vec() });
    }
}
```

> 勘误（2026-12-16，总览 E-24、E-25）：E-24，四处把 `&mut Vec<u8>` 传给要求 `BufRead` 的函数（`Vec<u8>` 没实现 `BufRead`），改成同块里另外几处已有的 `&mut bytes.as_slice()`，相应去掉多余的 `mut`；E-25，`message` 在已经以空行结尾的 `head` 后面又多拼了一个 `\r\n`，三个读应答的测试必红，改成 `format!("{head}{body}")`。调用点与断言未动。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-api http1`
预期：构建失败，`cannot find function write_request`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! 极简 HTTP/1.1 编解码：一个请求、一个应答，`Connection: close`。服务端是 axum；这里是客户端一侧
//! （写请求、读应答）和测试里的假服务端一侧（读请求、写应答）。不分块、不压缩、不续用连接。

use std::io::{self, BufRead, Read, Write};

/// 正文上限：异常的对端不能把本进程的内存撑爆。
pub const MAX_BODY_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// 一个完整的应答：状态码、响应头与正文。给要看响应头的调用方（网页的测试）。
#[derive(Debug, PartialEq, Eq)]
pub struct Message {
    pub status: u16,
    /// 响应头的名字已转成小写，值已去掉首尾空白。
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Message {
    /// 第一个叫 `name` 的响应头的值。`name` 不分大小写。
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers.iter().find(|(key, _)| *key == name).map(|(_, value)| value.as_str())
    }
}

/// `body` 为 `None` 时不带正文，也不带 `Content-Type`。
pub fn write_request(writer: &mut impl Write, method: &str, path: &str, body: Option<&str>) -> io::Result<()> {
    let text = body.unwrap_or("");
    let content_type = if body.is_some() { "Content-Type: application/json\r\n" } else { "" };
    write!(writer, "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{content_type}Content-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len())
}

pub fn read_request(reader: &mut impl BufRead) -> io::Result<Request> {
    let head = read_head(&mut *reader)?;
    let body = read_body(&mut *reader, &head)?;
    let mut parts = head.start.split(' ');
    let (method, path) = match (parts.next(), parts.next(), parts.next()) {
        (Some(method), Some(path), Some("HTTP/1.1" | "HTTP/1.0")) => (method.to_string(), path.to_string()),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("不是 HTTP 请求行：{}", head.start))),
    };
    Ok(Request { method, path, body: String::from_utf8_lossy(&body).into_owned() })
}

pub fn read_message(reader: &mut impl BufRead) -> io::Result<Message> {
    let head = read_head(&mut *reader)?;
    let status = parse_status(&head.start)?;
    let body = read_body(&mut *reader, &head)?;
    Ok(Message { status, headers: head.headers, body })
}

pub fn read_response(reader: &mut impl BufRead) -> io::Result<Response> {
    let message = read_message(reader)?;
    Ok(Response { status: message.status, body: message.body })
}

/// 测试里的假服务端用：写一个 JSON 应答。
pub fn write_response(writer: &mut impl Write, status: u16, body: &[u8]) -> io::Result<()> {
    write!(writer, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    writer.write_all(body)
}

/// 状态行 `HTTP/1.1 200 OK` 的第二段。
fn parse_status(start: &str) -> io::Result<u16> {
    start.split(' ').nth(1).and_then(|code| code.parse().ok()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("不是 HTTP 状态行：{start}")))
}

/// 起始行与响应头（名字小写、值已修剪）。
struct Head {
    start: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn content_length(&self) -> Option<u64> {
        self.headers.iter().find(|(name, _)| name == "content-length").and_then(|(_, value)| value.parse().ok())
    }
}

fn read_head(reader: &mut impl BufRead) -> io::Result<Head> {
    let mut start = String::new();
    reader.read_line(&mut start)?;
    // 读到内容但没有行尾：对端中途断了
    if !start.ends_with('\n') {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "对端没有发完整的起始行"));
    }
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 || line == "\r\n" {
            return Ok(Head { start: start.trim_end().to_string(), headers });
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "不支持分块传输（chunked）"));
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
}

/// 有 `Content-Length` 就读那么多；没有就读到对端关闭为止（`Connection: close`）。都受 `MAX_BODY_BYTES` 约束。
fn read_body(reader: &mut impl Read, head: &Head) -> io::Result<Vec<u8>> {
    let limit = match head.content_length() {
        Some(length) if length > MAX_BODY_BYTES => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("正文过大：{length} 字节"))),
        Some(length) => length,
        None => MAX_BODY_BYTES,
    };
    let mut body = Vec::new();
    (&mut *reader).take(limit).read_to_end(&mut body)?;
    Ok(body)
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-api http1`
预期：`8 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-api
git commit -m "feat: 极简 HTTP/1.1 编解码"
```

- [ ] **Step 6：写失败测试（客户端）**——`crates/resguard/src/lib.rs` 加 `pub mod client;`；`client.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, ErrorKind, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc::Receiver;

    /// 假的守护进程：接受一个连接，读走请求，写回 `respond`。
    struct FakeServer {
        _dir: tempfile::TempDir,
        path: PathBuf,
        request: Receiver<http1::Request>,
    }

    impl FakeServer {
        fn start(respond: String) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("resguard.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let (tx, request) = std::sync::mpsc::channel();
            std::thread::spawn(move || loop {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let request = match http1::read_request(&mut reader) {
                    Ok(request) => request,
                    // 客户端找 socket 时先连一下再断开（connect_any 的探测）：这种连接上没有请求，等下一条
                    Err(e) if e.kind() == ErrorKind::UnexpectedEof => continue,
                    Err(e) => panic!("假服务端读不了请求：{e}"),
                };
                let _ = tx.send(request);
                let _ = stream.write_all(respond.as_bytes());
                return;
            });
            Self { _dir: dir, path, request }
        }

        fn client(&self) -> Client {
            Client::connect_any(std::slice::from_ref(&self.path)).unwrap()
        }

        fn request(&self) -> http1::Request {
            self.request.recv_timeout(Duration::from_secs(5)).unwrap()
        }
    }

    fn answer(status: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    }

    #[test]
    fn a_put_sends_json_and_decodes_the_view() {
        let server = FakeServer::start(answer("200 OK", r#"{"enabled":false,"listen":"127.0.0.1:7788","listening":false,"overridden":true}"#));
        let view = server.client().set_http(&HttpPatch { enabled: Patch::Set(Some(false)) }).unwrap();
        assert_eq!(view, HttpView { enabled: false, listen: "127.0.0.1:7788".into(), listening: false, overridden: true });
        assert_eq!(server.request(), http1::Request { method: "PUT".into(), path: "/api/http".into(), body: r#"{"enabled":false}"#.into() });
    }

    #[test]
    fn an_error_status_comes_back_as_the_error_body() {
        let server = FakeServer::start(answer("400 Bad Request", r#"{"code":"invalid_request","message":"必须在 1–99 之间","field":"control.target_cpu"}"#));
        let error = server.client().control(&ControlPatch::default()).unwrap_err();
        assert_eq!(error, ClientError::Api(ErrorBody { code: "invalid_request".into(), message: "必须在 1–99 之间".into(), field: "control.target_cpu".into() }));
    }

    #[test]
    fn queries_and_bodies_follow_the_api_shapes() {
        let server = FakeServer::start(answer("200 OK", "[]"));
        assert_eq!(server.client().history(Some(1_000), None).unwrap(), Vec::new());
        assert_eq!(server.request().path, "/api/history?from=1000");

        let server = FakeServer::start(answer("200 OK", "[]"));
        assert_eq!(server.client().events(None).unwrap(), Vec::new());
        assert_eq!(server.request(), http1::Request { method: "GET".into(), path: "/api/events".into(), body: String::new() });

        let server = FakeServer::start(answer("200 OK", r#"{"older_than_days":7,"samples_1m":0,"events":0}"#));
        server.client().cleanup(&CleanupBody::default()).unwrap();
        assert_eq!(server.request().body, "{}", "不带参数的清理：请求体是空对象");
    }

    #[test]
    fn no_listener_is_a_connect_error_that_lists_the_candidates() {
        let error = Client::connect_any(&[PathBuf::from("/nonexistent/a.sock"), PathBuf::from("/nonexistent/b.sock")]).unwrap_err();
        assert_eq!(error, ClientError::Connect("连不上守护进程（尝试过 /nonexistent/a.sock、/nonexistent/b.sock）。守护进程没在运行？".into()));
    }

    #[test]
    fn a_garbage_answer_is_a_protocol_error() {
        let server = FakeServer::start("才不是 HTTP\r\n\r\n".to_string());
        assert_eq!(server.client().status(), Err(ClientError::Protocol("不是 HTTP 状态行：才不是 HTTP".into())));
    }
}
```

> 勘误（总览 E-28）：假服务端原来只接受一条连接，而 `connect_any` 靠「连一下再断开」探测，它接到的正是那个立刻断开的探测连接，4 个用例稳定失败。改成接受循环，跳过起始行就读到 EOF 的探测连接；`&[self.path.clone()]` 是多余克隆，改 `std::slice::from_ref`。断言未动。

- [ ] **Step 7：确认失败**

Run: `cargo test -p resguard client`
预期：构建失败，`cannot find type Client`。

- [ ] **Step 8：最小实现**——在测试模块上方写入

```rust
//! API 客户端：CLI 与 TUI 都走它，经 Unix socket（架构说明 §1：HTTP 服务可以关，TUI 不依赖它）。
//! 每个请求新建一条连接、读完即关——服务端没有需要续用的连接状态。

use std::ffi::OsStr;
use std::fmt;
use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use resguard_api::http1;
use resguard_api::proto::*;

use crate::daemon::paths;

/// 单次请求的读写超时。守护进程卡住时，命令行不该跟着卡住。
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
pub enum ClientError {
    /// 没有可连的 socket，或连不上。
    Connect(String),
    /// 连上了，但读写失败或超时。
    Io(String),
    /// 服务端的应答不是合法的 HTTP/1.1。
    Protocol(String),
    /// 服务端返回了 4xx / 5xx，附错误体。
    Api(ErrorBody),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Connect(message) | ClientError::Io(message) | ClientError::Protocol(message) => write!(f, "{message}"),
            ClientError::Api(body) => {
                if body.field.is_empty() { write!(f, "{}", body.message) } else { write!(f, "{}：{}", body.field, body.message) }
            }
        }
    }
}

impl std::error::Error for ClientError {}

#[derive(Debug)]
pub struct Client {
    path: PathBuf,
}

impl Client {
    /// 按 `paths::client_candidates` 的顺序找在监听的 socket。
    pub fn connect(xdg_runtime_dir: Option<&OsStr>) -> Result<Client, ClientError> {
        Self::connect_any(&paths::client_candidates(xdg_runtime_dir))
    }

    /// 连上 `candidates` 里第一个在监听的 socket。
    pub fn connect_any(candidates: &[PathBuf]) -> Result<Client, ClientError> {
        candidates
            .iter()
            .find(|path| UnixStream::connect(path).is_ok())
            .map(|path| Client { path: path.clone() })
            .ok_or_else(|| ClientError::Connect(format!("连不上守护进程（尝试过 {}）。守护进程没在运行？", candidates.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("、"))))
    }

    pub fn request(&self, method: &str, path: &str, body: Option<&str>) -> Result<http1::Response, ClientError> {
        let mut stream = UnixStream::connect(&self.path).map_err(|e| ClientError::Connect(format!("连不上 {}：{e}", self.path.display())))?;
        stream.set_read_timeout(Some(TIMEOUT)).map_err(io_error)?;
        stream.set_write_timeout(Some(TIMEOUT)).map_err(io_error)?;
        http1::write_request(&mut stream, method, path, body).map_err(io_error)?;
        http1::read_response(&mut BufReader::new(stream)).map_err(io_error)
    }

    pub fn status(&self) -> Result<StatusResponse, ClientError> {
        self.get_json("/api/status")
    }

    pub fn history(&self, from_ms: Option<i64>, to_ms: Option<i64>) -> Result<Vec<HistoryPointDto>, ClientError> {
        let query = [("from", from_ms), ("to", to_ms)].into_iter().filter_map(|(name, value)| value.map(|value| format!("{name}={value}"))).collect::<Vec<_>>().join("&");
        let separator = if query.is_empty() { "" } else { "?" };
        self.get_json(&format!("/api/history{separator}{query}"))
    }

    pub fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ClientError> {
        match limit {
            Some(limit) => self.get_json(&format!("/api/events?limit={limit}")),
            None => self.get_json("/api/events"),
        }
    }

    pub fn control(&self, patch: &ControlPatch) -> Result<ControlView, ClientError> {
        self.send_json("PUT", "/api/control", patch)
    }

    pub fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ClientError> {
        self.send_json("PUT", "/api/http", patch)
    }

    pub fn cleanup(&self, body: &CleanupBody) -> Result<CleanupView, ClientError> {
        self.send_json("POST", "/api/cleanup", body)
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        decode(self.request("GET", path, None)?)
    }

    fn send_json<T: serde::de::DeserializeOwned>(&self, method: &str, path: &str, body: &impl serde::Serialize) -> Result<T, ClientError> {
        let text = serde_json::to_string(body).map_err(|e| ClientError::Protocol(format!("请求体编码失败：{e}")))?;
        decode(self.request(method, path, Some(&text))?)
    }
}

/// 4xx / 5xx 变成错误体；其余按 `T` 解码。
fn decode<T: serde::de::DeserializeOwned>(response: http1::Response) -> Result<T, ClientError> {
    if response.status >= 400 {
        return match serde_json::from_slice::<ErrorBody>(&response.body) {
            Ok(body) => Err(ClientError::Api(body)),
            // 没有错误体的应答：把原文带上，不要把它当成一次成功的空应答
            Err(_) => Err(ClientError::Protocol(format!("HTTP {}：{}", response.status, String::from_utf8_lossy(&response.body)))),
        };
    }
    serde_json::from_slice(&response.body).map_err(|e| ClientError::Protocol(format!("HTTP {} 的应答不是预期的 JSON：{e}", response.status)))
}

/// 编解码层的 `InvalidData`（不是 HTTP、分块）算协议错误；超时、断连算 IO 错误。
fn io_error(e: io::Error) -> ClientError {
    if e.kind() == io::ErrorKind::InvalidData {
        ClientError::Protocol(e.to_string())
    } else {
        ClientError::Io(e.to_string())
    }
}
```

> 勘误（总览 E-27）：`Path`、`Write` 两个导入没用到；`Client` 补 `#[derive(Debug)]`，测试的 `unwrap_err()` 要用。

- [ ] **Step 9：确认通过**

Run: `cargo test -p resguard client`
预期：`6 passed`。

> 勘误（总览 E-29）：过滤词 `client` 还命中 `daemon::paths::tests::clients_try_the_user_socket_before_the_system_one`，实际是 `6 passed`（客户端 5 个加 paths 1 个）。

- [ ] **Step 10：提交**

```bash
git add crates/resguard/src
git commit -m "feat: 走 Unix socket 的 API 客户端"
```

## Task 29：路由

**Files:**
- Create: `crates/resguard-api/src/router.rs`
- Create: `crates/resguard-api/src/testsupport.rs`（测试夹具：起一个路由、发一个请求；子计划 4 Task 43 的网页测试也用它）
- Modify: `crates/resguard-api/src/lib.rs`（加 `pub mod router;` 与 `#[cfg(test)] pub mod testsupport;`）

> 架构说明 §6 的六个端点，Unix socket 与 HTTP 共用这一个路由。`/`（内嵌网页）只在 HTTP 上有，由子计划 4 Task 43 追加到 HTTP 那一侧。查询串只有三个整数参数，自己解析；JSON 解析失败统一成 400 的错误体。
>
> 路由里的 `Backend` 调用是同步的，会在单线程运行时上短暂阻塞（守护进程一侧只是取一次锁）。每个请求毫秒级，不值得为此引入阻塞线程池。

- [ ] **Step 1：写失败测试**——`lib.rs` 加 `pub mod router;` 与 `#[cfg(test)] pub mod testsupport;`；`router.rs` 只写下面的测试模块。

`testsupport.rs` 是夹具，两个测试模块（这里的路由、子计划 4 的网页）共用，现在就写好：

```rust
//! 测试夹具：在后台线程里起一个路由（单线程 tokio 运行时 + 回环端口），发一个请求，读回整个应答。

use std::io::BufReader;
use std::net::TcpStream;
use std::time::Duration;

use axum::Router;

use crate::http1;

/// 起一个路由，发一个请求（`body` 为 `None` 时不带正文），读回整个应答。读超时 5 秒。
pub fn call(router: Router, method: &str, path: &str, body: Option<&str>) -> http1::Message {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    // tokio 不收阻塞模式的套接字：交给他之前先设成非阻塞
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            axum::serve(tokio::net::TcpListener::from_std(listener).unwrap(), router).await.unwrap();
        });
    });
    let stream = TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    http1::write_request(&mut stream, method, path, body).unwrap();
    http1::read_message(&mut BufReader::new(stream)).unwrap()
}
```

> 勘误（总览 E-30）：两处编译不过。`BufReader<TcpStream>` 没实现 `Write`，请求改成直接写到流上、再用 `BufReader` 读；tokio 1.54.2 不收阻塞模式的套接字（`from_std` 报错并提示 `tokio_allow_from_blocking_fd`），`bind` 之后先 `set_nonblocking(true)`。

`router.rs` 只写下面的测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    use resguard_core::model::Snapshot;
    use resguard_core::store::HistoryPoint;

    /// 内存里的假守护进程：记下每个调用，按各端点的需要返回成功或错误。
    struct FakeBackend {
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl FakeBackend {
        fn shared() -> Arc<Self> {
            Arc::new(Self { calls: std::sync::Mutex::new(Vec::new()) })
        }

        fn note(&self, call: impl Into<String>) {
            self.calls.lock().unwrap().push(call.into());
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Backend for FakeBackend {
        fn status(&self) -> StatusResponse {
            self.note("status");
            status_response()
        }

        fn history(&self, from_ms: Option<i64>, to_ms: Option<i64>) -> Result<Vec<HistoryPointDto>, ApiError> {
            self.note(format!("history {from_ms:?} {to_ms:?}"));
            Ok(vec![HistoryPointDto::from(HistoryPoint {
                ts: 1_000,
                cpu_total: 30.0,
                cpu_min: 20.0,
                cpu_max: 35.0,
                mem_used: 1 << 30,
                load_worker: 25.0,
                load_holder: 0.5,
            })])
        }

        fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ApiError> {
            self.note(format!("events {limit:?}"));
            Err(ApiError::StoreUnavailable("存储降级中".into()))
        }

        fn control(&self, patch: &ControlPatch) -> Result<ControlView, ApiError> {
            self.note(format!("control {patch:?}"));
            Err(ApiError::bad_request("control.target_cpu", "必须在 1–99 之间"))
        }

        fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ApiError> {
            self.note(format!("set_http {patch:?}"));
            Ok(HttpView { enabled: patch.enabled.applied(Some(false)).unwrap(), listen: "127.0.0.1:7788".into(), listening: true, overridden: false })
        }

        fn cleanup(&self, body: &CleanupBody) -> Result<CleanupView, ApiError> {
            self.note(format!("cleanup {:?}", body.older_than_days));
            Ok(CleanupView { older_than_days: body.older_than_days.unwrap_or(7), samples_1m: 12, events: 3 })
        }
    }

    fn status_response() -> StatusResponse {
        StatusResponse {
            ts: 1_000,
            snapshot: Some(Snapshot {
                ts: 1_000,
                cpu_total: 30.0,
                cpu_iowait: 0.0,
                cpu_cores: vec![30.0; 4],
                mem_total: 8 << 30,
                mem_used: 2 << 30,
                mem_available: 6 << 30,
                swap_total: 0,
                swap_used: 0,
                loadavg1: 0.0,
                loadavg5: 0.0,
                loadavg15: 0.0,
                load_worker: 20.0,
                load_holder: 0.5,
            }),
            control: ControlView {
                enabled: true,
                target_cpu: 30.0,
                deadband: 5.0,
                max_workers: 4,
                zone: "below".into(),
                d: 1.5,
                workers: 2,
                worker_pids: vec![11, 12],
                saturated: false,
                worker_gain: 25.0,
                suspended: false,
                overridden: false,
            },
            memory: MemoryView {
                enabled: true,
                target_percent: 40.0,
                deadband_percent: 3.0,
                safety_floor_percent: 12.0,
                phase: "normal".into(),
                held_bytes: 1 << 30,
                held_target_bytes: 1 << 30,
                holder_alive: true,
                holder_pid: Some(13),
                suspended: false,
            },
            paused: false,
            fail_streak: 0,
            store_degraded: false,
            http: HttpView { enabled: true, listen: "127.0.0.1:7788".into(), listening: true, overridden: false },
            uptime_ms: 60_000,
        }
    }

    /// 对着路由发一个请求。
    /// 返回 (状态码, 应答 JSON；不是 JSON 时为 null)。起服务、发请求的写法在 `testsupport`。
    fn call(backend: Arc<FakeBackend>, method: &str, path: &str, body: Option<&str>) -> (u16, serde_json::Value) {
        let response = crate::testsupport::call(api_router(backend), method, path, body);
        (response.status, serde_json::from_slice(&response.body).unwrap_or(serde_json::Value::Null))
    }

    #[test]
    fn status_returns_the_whole_state() {
        let backend = FakeBackend::shared();
        let (status, json) = call(backend.clone(), "GET", "/api/status", None);
        assert_eq!(status, 200);
        assert_eq!(json["control"]["worker_pids"], serde_json::json!([11, 12]));
        assert_eq!(json["memory"]["holder_pid"], 13);
        assert_eq!(json["snapshot"]["mem_used"], 2u64 << 30);
        assert_eq!(json["http"]["listening"], true);
        assert_eq!(backend.calls(), vec!["status"]);
    }

    #[test]
    fn history_parses_the_window_and_rejects_anything_else() {
        let backend = FakeBackend::shared();
        let (status, json) = call(backend.clone(), "GET", "/api/history?from=1000&to=2000", None);
        assert_eq!(status, 200);
        assert_eq!(
            json,
            serde_json::json!([{ "ts": 1000, "cpu_total": 30.0, "cpu_min": 20.0, "cpu_max": 35.0, "mem_used": 1073741824, "load_worker": 25.0, "load_holder": 0.5 }])
        );
        call(backend.clone(), "GET", "/api/history", None);
        assert_eq!(backend.calls(), vec!["history Some(1000) Some(2000)", "history None None"]);
        for (path, message) in [("/api/history?from=abc", "必须是整数，实际 abc"), ("/api/history?from=1&from=2", "重复出现")] {
            let (status, json) = call(backend.clone(), "GET", path, None);
            assert_eq!((status, json["field"].as_str().unwrap()), (400, "from"), "{path}");
            assert_eq!(json["message"], message);
        }
    }

    #[test]
    fn events_default_to_100_and_are_capped_at_1000() {
        let backend = FakeBackend::shared();
        let (status, json) = call(backend.clone(), "GET", "/api/events", None);
        assert_eq!((status, json["code"].as_str().unwrap()), (503, "store_unavailable"));
        assert_eq!(json["message"], "存储降级中");
        assert_eq!(backend.calls(), vec!["events Some(100)"]);
        for path in ["/api/events?limit=5000", "/api/events?limit=0", "/api/events?limit=x"] {
            let (status, json) = call(backend.clone(), "GET", path, None);
            assert_eq!((status, json["field"].as_str().unwrap()), (400, "limit"), "{path}");
        }
    }

    #[test]
    fn control_takes_a_patch_and_rejects_a_malformed_one() {
        let backend = FakeBackend::shared();
        // 假后端对任何补丁都回 400；这里只看它收到了什么
        let (status, json) = call(backend.clone(), "PUT", "/api/control", Some(r#"{"target_cpu":45}"#));
        assert_eq!((status, json["field"].as_str().unwrap()), (400, "control.target_cpu"));
        assert_eq!(backend.calls(), vec![r#"control ControlPatch { enabled: Keep, target_cpu: Set(Some(45.0)) }"#]);
        // 未知字段、类型不对、不带请求体：由 JSON 提取器拒绝，统一成 400
        for body in [Some(r#"{"target":30}"#), Some(r#"{"target_cpu":"30"}"#), None] {
            let (status, json) = call(backend.clone(), "PUT", "/api/control", body);
            assert_eq!((status, json["field"].as_str().unwrap()), (400, "body"), "{body:?}");
        }
    }

    #[test]
    fn the_wrong_method_is_405_and_an_unknown_path_is_404() {
        let backend = FakeBackend::shared();
        for method in ["GET", "PATCH", "DELETE"] {
            let (status, json) = call(backend.clone(), method, "/api/control", None);
            assert_eq!((status, json["code"].as_str().unwrap()), (405, "method_not_allowed"), "{method}");
        }
        let (status, json) = call(backend.clone(), "GET", "/nope", None);
        assert_eq!((status, json["code"].as_str().unwrap()), (404, "not_found"));
        assert!(backend.calls().is_empty(), "这些请求都不该到后端");
    }

    #[test]
    fn the_http_switch_and_cleanup_round_trip() {
        let backend = FakeBackend::shared();
        let (status, json) = call(backend.clone(), "PUT", "/api/http", Some(r#"{"enabled":false}"#));
        assert_eq!(status, 200);
        assert_eq!(json, serde_json::json!({ "enabled": false, "listen": "127.0.0.1:7788", "listening": true, "overridden": false }));
        // 清理不带参数时请求体是空对象
        for (body, days) in [(r#"{}"#, 7), (r#"{"older_than_days":3}"#, 3)] {
            let (status, json) = call(backend.clone(), "POST", "/api/cleanup", Some(body));
            assert_eq!((status, json["older_than_days"].as_u64().unwrap()), (200, days), "{body}");
            assert_eq!(json["events"], 3);
        }
        // 请求体不能省略
        let (status, json) = call(backend.clone(), "POST", "/api/cleanup", None);
        assert_eq!((status, json["field"].as_str().unwrap()), (400, "body"));
        assert_eq!(backend.calls().as_slice()[1..], ["cleanup None", "cleanup Some(3)"]);
    }

    #[test]
    fn the_web_root_is_not_on_the_shared_router() {
        // 内嵌网页只在 HTTP 上提供（子计划 4 Task 43 追加）；Unix socket 上访问 `/` 是 404
        let (status, _) = call(FakeBackend::shared(), "GET", "/", None);
        assert_eq!(status, 404);
    }
}
```

> 勘误（2026-12-16，总览 E-31、E-32）：E-31，`EventRow` 没用到，去掉；**E-32，`status_returns_the_whole_state` 的断言与夹具自相矛盾**——夹具 `mem_used: 2 << 30`（`mem_total` 8 − `mem_available` 6，按 `Snapshot` 的定义自洽），断言却写 `1 << 30`。改断言为 `2u64 << 30`，夹具不动。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-api router`
预期：构建失败，`cannot find function api_router`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! 路由（架构说明 §6）：Unix socket 与 HTTP 共用同一套。这里只做 HTTP 解析与 JSON 编码，业务都在 `Backend` 里。
//! 内嵌网页（`/`）只挂在 HTTP 那一侧，见 `web` 模块。

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::http::{Method, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{extract::State, Json, Router};

use crate::proto::*;

/// `/api/events` 不带 `limit` 时的条数，以及上限（总览 D-13）。
pub const EVENTS_DEFAULT: u32 = 100;
pub const EVENTS_MAX: u32 = 1000;

#[derive(Clone)]
struct Ctx {
    backend: Arc<dyn Backend>,
}

/// 六个 API 端点，其余路径一律 404。
pub fn api_router(backend: Arc<dyn Backend>) -> Router {
    Router::new()
        .route("/api/status", any(status))
        .route("/api/history", any(history))
        .route("/api/events", any(events))
        .route("/api/control", any(control))
        .route("/api/http", any(set_http))
        .route("/api/cleanup", any(cleanup))
        .fallback(not_found)
        .with_state(Ctx { backend })
}

/// 每个端点只接受一种方法，其余回答 405。
fn allow(expected: Method, actual: Method) -> Result<(), Response> {
    if actual == expected { Ok(()) } else { Err(ApiError::MethodNotAllowed.into_response()) }
}

/// `Backend` 的结果：成功是 200 + JSON，失败是对应状态码 + 错误体。
fn finish<T: serde::Serialize>(result: Result<T, ApiError>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => error.into_response(),
    }
}

/// JSON 提取器的拒绝原因 → 400，字段名记为 `body`。
fn body_error(rejection: JsonRejection) -> Response {
    ApiError::bad_request("body", rejection.body_text()).into_response()
}

/// 取出 JSON 请求体。axum 0.8 的 `Option<T>` 只支持实现了 `OptionalFromRequest` 的提取器，
/// `Json` 与 `Result` 都不在其中，所以请求体不能省略——不带参数时传 `{}`。
fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, Response> {
    body.map(|Json(value)| value).map_err(body_error)
}

/// 查询串里的一个整数参数：没带就是 `None`。重复出现或不是整数都算错。
fn query_number(query: &str, name: &str) -> Result<Option<i64>, Response> {
    let mut values = query.split('&').filter_map(|pair| pair.split_once('=').filter(|(key, _)| *key == name).map(|(_, value)| value));
    let Some(value) = values.next() else { return Ok(None) };
    if values.next().is_some() {
        return Err(ApiError::bad_request(name, "重复出现").into_response());
    }
    let parsed = value.parse::<i64>().map_err(|_| ApiError::bad_request(name, format!("必须是整数，实际 {value}")).into_response())?;
    Ok(Some(parsed))
}

async fn status(State(ctx): State<Ctx>, method: Method) -> Response {
    if let Err(response) = allow(Method::GET, method) {
        return response;
    }
    Json(ctx.backend.status()).into_response()
}

async fn history(State(ctx): State<Ctx>, method: Method, uri: Uri) -> Response {
    if let Err(response) = allow(Method::GET, method) {
        return response;
    }
    let query = uri.query().unwrap_or("");
    match (query_number(query, "from"), query_number(query, "to")) {
        (Ok(from), Ok(to)) => finish(ctx.backend.history(from, to)),
        (Err(response), _) | (_, Err(response)) => response,
    }
}

async fn events(State(ctx): State<Ctx>, method: Method, uri: Uri) -> Response {
    if let Err(response) = allow(Method::GET, method) {
        return response;
    }
    let limit = match query_number(uri.query().unwrap_or(""), "limit") {
        Ok(None) => EVENTS_DEFAULT,
        Ok(Some(limit)) if (1..=EVENTS_MAX as i64).contains(&limit) => limit as u32,
        Ok(Some(limit)) => return ApiError::bad_request("limit", format!("必须在 1–{EVENTS_MAX} 之间，实际 {limit}")).into_response(),
        Err(response) => return response,
    };
    finish(ctx.backend.events(Some(limit)))
}

async fn control(State(ctx): State<Ctx>, method: Method, patch: Result<Json<ControlPatch>, JsonRejection>) -> Response {
    if let Err(response) = allow(Method::PUT, method) {
        return response;
    }
    match json_body(patch) {
        Ok(patch) => finish(ctx.backend.control(&patch)),
        Err(response) => response,
    }
}

async fn set_http(State(ctx): State<Ctx>, method: Method, patch: Result<Json<HttpPatch>, JsonRejection>) -> Response {
    if let Err(response) = allow(Method::PUT, method) {
        return response;
    }
    match json_body(patch) {
        Ok(patch) => finish(ctx.backend.set_http(&patch)),
        Err(response) => response,
    }
}

async fn cleanup(State(ctx): State<Ctx>, method: Method, body: Result<Json<CleanupBody>, JsonRejection>) -> Response {
    if let Err(response) = allow(Method::POST, method) {
        return response;
    }
    match json_body(body) {
        Ok(body) => finish(ctx.backend.cleanup(&body)),
        Err(response) => response,
    }
}

async fn not_found() -> Response {
    ApiError::NotFound.into_response()
}
```

`axum::serve` 与监听器的接法在 Task 32。这里测试直接用 `tokio::net::TcpListener::from_std` 起在回环端口上（`testsupport::call`）。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-api router`

预期：`7 passed`。

写法依据（已对照 axum 0.8.1 源码核实，执行时仍以编译器为准）：

- `routing::any` = `MethodRouter::new().fallback(handler).skip_allow_header()`：任何方法都进同一个处理函数，所以 405 由 `allow` 自己回，才能带上错误体。
- 提取器在处理函数体之前运行。`GET /api/control` 没有正文，`Result<Json<_>, _>` 先得到 `Err(MissingJsonContentType)`，随后函数体里的方法检查先于正文检查返回 405。
- `Result<Json<T>, JsonRejection>` 是不可失败的提取器（`axum_core::extract::FromRequest`）；`Option<Json<T>>` 编译不过。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-api
git commit -m "feat: 六个 API 端点的路由"
```

## Task 30：`DaemonCore`——每秒一拍

**Files:**
- Create: `crates/resguard/src/daemon/core.rs`
- Create: `crates/resguard/src/daemon/testsupport.rs`（测试夹具，Task 31 的 `shared.rs` 也用）
- Modify: `crates/resguard/src/daemon/mod.rs`（加 `pub mod core;` 与 `#[cfg(test)] mod testsupport;`）、`crates/resguard/src/daemon/storm.rs`（加一个取值方法）

> `DaemonCore` 是装配的核心：持有采集器、`LoadManager`、`StoreHandle`、`Settings`、`Controller` 与两个风暴计数器，把架构说明 §1 的数据流接成每秒一拍的 `tick(now_ms)`。它自己不开线程、不读真实时间、不碰 tokio：测试里直接喂采样序列与时间，负载子进程是临时的 `sh` 脚本。
>
> 一拍的顺序是**回收 → 采样 → 决策 → 执行 → 记账**。先回收，`WorkerState.holder_alive` 才能反映 holder 的死亡（定案 M1 依赖它）；首采样点只记基线，不决策（L2）；采样失败不决策，只补发心跳（子计划 2 Task 18）。
>
> 事件有两个去处：写进 `events` 表，并由调用方打一行到 stderr（存储降级时事件不落盘，stderr 是唯一的去处）。级别口径：
>
> | 级别 | 用于 |
> |---|---|
> | `info` | 启动、停止、采样恢复、HTTP 开始监听、配置重载 |
> | `warn` | 单次异常：采样失败、holder 退出、跌破安全底线、需要重启才生效的配置项 |
> | `error` | 要人看一眼的故障：控制回路暂停、存储降级或损坏重建、崩溃风暴、拉起子进程失败、配置被拒、运行时修改没写回配置文件（Task 31） |
> | `control` | 维持动作：worker 增减、holder 启停、目标与开关变更、手动清理 |

- [ ] **Step 1：写失败测试**——三处改动。

(1) `daemon/mod.rs` 追加：

```rust
pub mod core;
#[cfg(test)]
mod testsupport;
```

(2) `storm.rs`：测试 `the_fourth_exit_within_a_minute_starts_a_hold` 末尾追加一行断言，`impl Storm` 里追加一个取值方法（Task 30 的实现要用它，所以本步一并写）：

```rust
        assert_eq!(storm.deadline(), 63_000, "控制律里的 suspended_until 直接取它");
```

```rust
    /// 当前暂停的截止时间（Unix 毫秒）；没有暂停时是 0 或过去的某一刻。
    pub fn deadline(&self) -> i64 {
        self.hold_until
    }
```

(3) `daemon/testsupport.rs`（测试夹具：`core.rs` 与 Task 31 的 `shared.rs` 共用）整文件写入：

```rust
//! 守护进程的测试夹具：假采集器、假负载程序、合成快照，以及按拍推进时间的 Rig。
//! 只在 `cfg(test)` 下编译。

use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use resguard_core::collector::{Collector, ProcIds, SampleResult};
use resguard_core::config;
use resguard_core::model::Snapshot;

use super::core::{DaemonCore, Event, Parts};

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;
/// 测试用的配置：只把 HTTP 关掉（默认是开）。
pub const CONFIG: &str = "[api]\nhttp_enabled = false\n";

/// 与 `DaemonCore` 共享的假采集器：测试手里留着句柄，可以继续往采样序列里添。
#[derive(Clone)]
pub struct FakeCollector(Arc<Mutex<FakeState>>);

#[derive(Default)]
struct FakeState {
    samples: VecDeque<SampleResult>,
    /// 采样序列用完之后，每一拍都返回这份数据。
    fallback: Option<Snapshot>,
    ncpu: usize,
    seen: Vec<ProcIds>,
}

impl FakeCollector {
    /// 按脚本出采样；用完之后一律失败。
    pub fn scripted(samples: impl IntoIterator<Item = SampleResult>) -> Self {
        Self(Arc::new(Mutex::new(FakeState { samples: samples.into_iter().collect(), ncpu: 4, ..FakeState::default() })))
    }

    /// 每一拍都成功，读数不变。
    pub fn steady(snapshot: Snapshot) -> Self {
        Self(Arc::new(Mutex::new(FakeState { ncpu: 4, fallback: Some(snapshot), ..FakeState::default() })))
    }

    /// 往采样序列的末尾添一个。
    pub fn push(&self, sample: SampleResult) {
        self.0.lock().unwrap().samples.push_back(sample);
    }

    /// 每一拍采样时看到的子进程 pid。
    pub fn seen(&self) -> Vec<ProcIds> {
        self.0.lock().unwrap().seen.clone()
    }
}

impl Collector for FakeCollector {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult {
        let mut state = self.0.lock().unwrap();
        state.seen.push(procs.clone());
        let result = state.samples.pop_front().unwrap_or_else(|| match &state.fallback {
            Some(snapshot) => SampleResult::Data(Box::new(snapshot.clone())),
            None => SampleResult::Failed("没有更多采样".into()),
        });
        stamped(now_ms, result)
    }

    fn ncpu(&self) -> usize {
        self.0.lock().unwrap().ncpu
    }
}

/// 与真采集器一致：`Data` 的 `ts` 就是采样那一刻的时间。
fn stamped(now_ms: i64, result: SampleResult) -> SampleResult {
    match result {
        SampleResult::Data(snapshot) => SampleResult::Data(Box::new(Snapshot { ts: now_ms, ..*snapshot })),
        other => other,
    }
}

/// 假的负载子进程。$1 $2 $3 = worker --role cpu|mem。
/// 启动时把自己的参数记进脚本旁边的 argv.log。
/// 脚本旁边的 crash 文件内容等于角色名时，这个角色退出（退出码 1）：还没启动的一启动就退，
/// 正在运行的 mem 角色也会在 0.2 秒内退。crash 文件是测试制造「崩溃」的开关。
/// mem 角色每隔 0.2 秒报一行驻留量，数值取脚本旁边的 resident 文件（没有就是 111）。
pub fn fake_program(dir: &Path) -> PathBuf {
    let path = dir.join("fake-resguard");
    std::fs::write(
        &path,
        r#"#!/bin/sh
role="$3"
dir="$(dirname "$0")"
echo "$*" >> "$dir/argv.log"
crashing() { [ "$(cat "$dir/crash" 2>/dev/null)" = "$role" ]; }
if crashing; then exit 1; fi
if [ "$role" = "mem" ]; then
    report() { echo "{\"resident\":$(cat "$dir/resident" 2>/dev/null || echo 111)}"; }
    report
    while sleep 0.2; do crashing && exit 1; report; done
fi
exec sleep 300
"#,
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// 构造参数：库与配置文件都在临时目录里，负载程序是假脚本，HTTP 关着。
///
/// 配置文件是真的写在磁盘上的：`PUT /api/control`、`PUT /api/http` 的修改要写回它（Task 24、Task 31）。
pub fn parts(collector: &FakeCollector, dir: &Path) -> Parts {
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, CONFIG).unwrap();
    Parts {
        collector: Box::new(collector.clone()),
        program: fake_program(dir),
        config: config::parse(CONFIG).unwrap(),
        config_path: Some(config_path),
        store_path: dir.join("history.db"),
        now_ms: 0,
    }
}

/// 一个 `DaemonCore` 加一个只往前走的假时钟：`tick` 一次，假时钟加 1 秒，不读真实时钟。
///
/// 字段顺序有意如此：`core` 先于 `dir` 销毁，子进程先被结束，临时目录再被清掉。
pub struct Rig {
    pub core: DaemonCore,
    pub dir: tempfile::TempDir,
    pub collector: FakeCollector,
    pub now_ms: i64,
    /// 写回的配置文件：`parts` 写在临时目录里的那一份。
    pub config_path: PathBuf,
}

/// `tick_until` / `settle` 两拍之间真实等待的时长：给子进程留出生灭的时间。
const REAL_TICK_MS: u64 = 20;
/// `tick_until` 最多走多少拍（真实 3 秒）。
const MAX_WAIT_TICKS: usize = 150;

impl Rig {
    /// 默认配置（`CONFIG`）。
    pub fn new(collector: FakeCollector) -> Self {
        Self::with_config(collector, config::parse(CONFIG).unwrap())
    }

    /// 只换内存里的配置，不动磁盘上的文件。用它的测试不要发 `PUT`：那会把内存与文件的差异写回文件。
    pub fn with_config(collector: FakeCollector, config: config::Config) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // 与 `parts` 写出配置文件的是同一个路径
        let config_path = dir.path().join("config.toml");
        let mut parts = parts(&collector, dir.path());
        parts.config = config;
        let (core, events) = DaemonCore::new(parts);
        assert_eq!(kinds(&events), ["info"], "启动时只记一条 info");
        Self { core, dir, collector, now_ms: 0, config_path }
    }

    /// 走一拍，假时钟前进 1 秒。返回这一拍产生的事件。
    pub fn tick(&mut self) -> Vec<Event> {
        self.now_ms += 1_000;
        self.core.tick(self.now_ms)
    }

    /// 走 `ticks` 拍，返回期间的全部事件。拍与拍之间不等：只靠假时钟推进的逻辑用这个。
    pub fn events_of(&mut self, ticks: usize) -> Vec<Event> {
        (0..ticks).flat_map(|_| self.tick()).collect()
    }

    /// 走 `ticks` 拍，两拍之间**真实等待 20 毫秒**。返回期间的全部事件。
    pub fn settle(&mut self, ticks: usize) -> Vec<Event> {
        (0..ticks).flat_map(|_| self.real_tick()).collect()
    }

    /// 反复走拍直到 `condition` 成立，两拍之间**真实等待 20 毫秒**；最多 150 拍。返回期间的全部事件。
    ///
    /// 进程的生灭是异步的（fork 之后要过几毫秒才真的退出）：凡是依赖「子进程已经退出 / 已经启动」的断言都走这里，
    /// 不断言「第几拍」。
    pub fn tick_until(&mut self, mut condition: impl FnMut(&DaemonCore) -> bool) -> Vec<Event> {
        let mut events = Vec::new();
        for _ in 0..MAX_WAIT_TICKS {
            events.extend(self.real_tick());
            if condition(&self.core) {
                return events;
            }
        }
        panic!("{MAX_WAIT_TICKS} 拍内条件未满足：{:?}", self.core.status());
    }

    /// 走一拍，然后真实等待 20 毫秒。
    fn real_tick(&mut self) -> Vec<Event> {
        let events = self.tick();
        std::thread::sleep(std::time::Duration::from_millis(REAL_TICK_MS));
        events
    }
}

/// 8 GiB 内存的机器：CPU 利用率 `cpu`，已用内存 `mem_used`。
pub fn machine(cpu: f32, mem_used: u64) -> Snapshot {
    Snapshot {
        ts: 0,
        cpu_total: cpu,
        cpu_iowait: 0.0,
        cpu_cores: vec![cpu; 4],
        mem_total: 8 * GIB,
        mem_used,
        mem_available: 8 * GIB - mem_used,
        swap_total: 0,
        swap_used: 0,
        loadavg1: 0.0,
        loadavg5: 0.0,
        loadavg15: 0.0,
        load_worker: 0.0,
        load_holder: 0.0,
    }
}

/// CPU 与内存都低于目标（30% / 40%）。
pub fn idle() -> Snapshot {
    machine(10.0, GIB)
}

/// CPU 在目标带里，只有内存低于目标。
pub fn low_memory() -> Snapshot {
    machine(30.0, GIB)
}

/// 可用内存只剩 400 MiB（约 5%，低于 12% 的安全底线）。
pub fn tight_memory() -> Snapshot {
    machine(30.0, 8 * GIB - 400 * MIB)
}

/// 事件的级别序列。
pub fn kinds(events: &[Event]) -> Vec<&str> {
    events.iter().map(|event| event.kind.as_str()).collect()
}

/// 文本里提到「风暴」的 error 事件数。
pub fn storm_errors(events: &[Event]) -> usize {
    events.iter().filter(|event| event.kind == "error" && event.message.contains("风暴")).count()
}

pub fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

/// 等到条件成立，最多 3 秒。用于等假负载程序在脚本旁边写下文件。
pub fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !condition() {
        assert!(std::time::Instant::now() < deadline, "3 秒内条件未满足");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
```

`core.rs` 只写下面的测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::testsupport::{
        close, idle, kinds, low_memory, machine, parts, storm_errors, tight_memory, wait_until, FakeCollector, Rig, GIB, MIB,
    };
    use resguard_api::proto::ApiError;
    use resguard_core::collector::ProcIds;
    use resguard_core::config;

    #[test]
    fn the_first_sample_only_records_a_baseline() {
        // L2：首采样点只记基线——不决策、不拉起负载，只补发心跳
        let mut rig = Rig::new(FakeCollector::scripted([SampleResult::Warmup, SampleResult::Data(Box::new(machine(30.0, 4 * GIB)))]));
        assert!(rig.tick().is_empty(), "预热拍不产生事件");
        let status = rig.core.status();
        assert_eq!(status.control.zone, "warmup");
        assert!(status.snapshot.is_none(), "还没有可用的快照");
        assert_eq!(status.control.workers, 0);
        assert!(!status.memory.holder_alive);
        assert_eq!((status.http.enabled, status.http.listening), (false, false), "配置里关着 HTTP");
        assert!(rig.tick().is_empty(), "CPU 与内存都在目标带里：不产生事件");
        assert_eq!(rig.core.status().control.zone, "inside");
    }

    #[test]
    fn a_good_sample_drives_the_load_and_lands_in_the_store() {
        let mut rig = Rig::new(FakeCollector::scripted([SampleResult::Warmup, SampleResult::Data(Box::new(idle()))]));
        rig.tick();
        let events = rig.tick();
        let status = rig.core.status();
        assert_eq!(status.control.zone, "below");
        assert_eq!(status.control.workers, 1, "D = (30 − 10) / 25 = 0.8，向上取整是 1 个 worker");
        assert_eq!(status.control.worker_pids.len(), 1);
        assert!(status.memory.holder_alive, "内存低于目标：需要 holder");
        assert_eq!(status.memory.held_target_bytes, 64 * MIB, "单 tick 最多申请 64 MiB");
        let snapshot = status.snapshot.expect("已有快照");
        assert_eq!((snapshot.cpu_total, snapshot.ts), (10.0, rig.now_ms));
        assert_eq!(kinds(&events), ["control", "control"], "worker 增加与 holder 启动各记一条");
        // 采样先进缓冲；shutdown 不等批量间隔，立即落盘
        assert!(rig.core.history(None, None, rig.now_ms + 1).unwrap().is_empty(), "还没到 5 秒批量提交");
        assert_eq!(kinds(&rig.core.shutdown(rig.now_ms)), ["info"]);
        let points = rig.core.history(None, None, rig.now_ms + 1).unwrap();
        assert_eq!(points.iter().map(|point| point.ts).collect::<Vec<_>>(), [rig.now_ms]);
        let status = rig.core.status();
        assert_eq!(status.control.workers, 0, "shutdown 结束全部子进程");
        assert!(!status.memory.holder_alive);
    }

    #[test]
    fn the_collector_sees_the_live_worker_pids() {
        let mut rig = Rig::new(FakeCollector::scripted([SampleResult::Warmup, SampleResult::Data(Box::new(idle())), SampleResult::Data(Box::new(idle()))]));
        rig.tick();
        rig.tick();
        // 采样在前、拉起在后：决策的那一拍，采集器看到的还是上一拍的进程布局
        assert_eq!(rig.collector.seen()[1], ProcIds::default());
        rig.tick();
        let status = rig.core.status();
        let seen = rig.collector.seen()[2].clone();
        assert_eq!(seen.workers.len(), 1);
        assert_eq!(seen.holder, status.memory.holder_pid);
    }

    #[test]
    fn failed_samples_skip_the_tick_and_ten_in_a_row_pause_the_loop() {
        let failed = || SampleResult::Failed("读 /proc/stat 失败".into());
        let mut script = vec![SampleResult::Warmup, SampleResult::Data(Box::new(idle()))];
        // 10 次失败进入暂停，暂停期里再失败 60 次
        script.extend(std::iter::repeat_with(failed).take(70));
        script.extend([
            SampleResult::Warmup,
            SampleResult::Data(Box::new(idle())),
            SampleResult::Data(Box::new(idle())),
            SampleResult::Data(Box::new(idle())),
        ]);
        let mut rig = Rig::new(FakeCollector::scripted(script));
        rig.tick();
        rig.tick();
        assert_eq!(rig.core.status().control.workers, 1);
        // 暂停之前：每次失败记一条 warn，负载维持原样
        assert_eq!(kinds(&rig.events_of(9)), vec!["warn"; 9]);
        assert!(!rig.core.status().paused);
        // 第 10 次：进入暂停，记 error（这一拍不再另记 warn）
        assert_eq!(kinds(&rig.tick()), ["error"]);
        let status = rig.core.status();
        assert!(status.paused);
        assert_eq!(status.fail_streak, 10);
        assert_eq!(status.control.workers, 1, "采样失败不改变负载");
        assert!(status.memory.holder_alive);
        // 暂停期间每分钟提醒一次，不每秒刷屏
        assert_eq!(kinds(&rig.events_of(60)), ["warn"]);
        // 恢复：采集器失败后丢掉基线，第一次成功是 Warmup——不计入恢复所需的 3 次成功
        assert!(rig.tick().is_empty());
        assert!(rig.core.status().paused);
        let events = rig.events_of(2);
        assert!(events.is_empty(), "暂停期内 D 与持有量不动：{events:?}");
        assert!(rig.core.status().paused);
        assert_eq!(rig.core.status().control.workers, 1, "没有上调 D");
        assert_eq!(kinds(&rig.tick()), ["info", "control"]);
        let status = rig.core.status();
        assert!(!status.paused, "连续 3 次成功之后恢复");
        assert_eq!(status.fail_streak, 0);
        assert_eq!(status.control.workers, 2, "恢复后 D 继续上调");
    }

    #[test]
    fn a_crashing_worker_storm_slows_the_loop_and_is_reported_once() {
        // 第一拍 CPU 低于目标：D = 0.8，拉起 1 个 worker，它一启动就退。
        // 之后的读数都落在目标带里，D 停在 0.8：等 4 次退出被回收的这段时间里 D 不会自己往上爬，
        // 爬到哪儿也就与机器快慢无关。要是每拍都低于目标，D 按指数上涨，不到一秒就顶到上限，
        // 机器一卡，「暂停结束后 D 继续上调」就验不出来。
        let collector = FakeCollector::steady(low_memory());
        collector.push(SampleResult::Data(Box::new(idle())));
        let mut rig = Rig::new(collector);
        std::fs::write(rig.dir.path().join("crash"), "cpu").unwrap();
        rig.tick();
        assert_eq!(rig.core.status().control.workers, 1);
        // 一分钟内第 4 次退出：进入暂停，报一次 error
        let events = rig.tick_until(|core| core.status().control.suspended);
        assert_eq!(storm_errors(&events), 1, "进入暂停时只报一次：{events:?}");
        let held_d = rig.core.status().control.d;
        // 暂停期内继续崩（又过了 10 秒）：worker 照常补回，暂停一再被延长，D 不上调，也不再重复报
        let events = rig.settle(10);
        assert_eq!(storm_errors(&events), 0, "{events:?}");
        let status = rig.core.status();
        assert!(status.control.suspended, "还在崩，暂停一直在延长");
        assert!(close(status.control.d, held_d), "暂停期内 D 不上调：{}", status.control.d);
        assert!(status.control.workers > 0, "崩溃的 worker 下一拍就补回");
        // 不崩了：60 秒内没有新的退出，暂停结束。读数回到目标带以下，D 恢复上调
        std::fs::write(rig.dir.path().join("crash"), "").unwrap();
        // 够 tick_until 走满 150 拍：暂停期里的读数不要紧，暂停一结束那一拍的读数必须是「低于目标」
        for _ in 0..150 {
            rig.collector.push(SampleResult::Data(Box::new(idle())));
        }
        let _ = rig.tick_until(|core| !core.status().control.suspended);
        let status = rig.core.status();
        assert!(status.control.d > held_d, "暂停结束后 D 继续上调：{}", status.control.d);
    }

    #[test]
    fn a_dead_holder_is_rebuilt_on_the_next_tick_and_the_loss_is_logged() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let holder = rig.core.status().memory.holder_pid.expect("内存低于目标：holder 已拉起");
        // SAFETY: 只向本测试拉起的子进程发信号。
        assert_eq!(unsafe { libc::kill(holder as libc::pid_t, libc::SIGKILL) }, 0);
        // 进程退出是异步的：走到「发现 holder 已经退出」的那一拍为止
        let events = rig.tick_until(|core| !core.status().memory.holder_alive);
        let losses = events.iter().filter(|event| event.kind == "warn" && event.message.contains("holder 已退出")).count();
        assert_eq!(losses, 1, "holder 退出记一条 warn：{events:?}");
        assert!(events.iter().all(|event| event.kind != "error"), "单次退出不是风暴：{events:?}");
        let status = rig.core.status();
        assert_eq!(status.memory.held_target_bytes, 0, "定案 M1：账面立即清零");
        assert!(!status.memory.suspended);
        // 不处于底线状态：下一拍直接重建，按常规控制律重填
        assert_eq!(kinds(&rig.tick()), ["control"]);
        let status = rig.core.status();
        assert!(status.memory.holder_alive);
        assert_ne!(status.memory.holder_pid, Some(holder));
        assert_eq!(status.memory.held_target_bytes, 64 * MIB);
    }

    #[test]
    fn a_crashing_holder_suspends_rebuilds_for_a_minute() {
        // D-12：holder 一分钟内退出超过 3 次 → 60 秒内不重建
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        // 正在运行的 holder 看到开关后 0.2 秒内退出；之后每次重建都是一启动就退
        std::fs::write(rig.dir.path().join("crash"), "mem").unwrap();
        let events = rig.tick_until(|core| core.status().memory.suspended);
        assert_eq!(storm_errors(&events), 1, "{events:?}");
        // 暂停期内不重建，也不重复报
        let events = rig.settle(10);
        assert!(events.is_empty(), "{events:?}");
        assert!(!rig.core.status().memory.holder_alive);
        // 60 秒内没有新的退出：暂停结束，下一拍重建
        let _ = rig.tick_until(|core| !core.status().memory.suspended);
        rig.tick_until(|core| core.status().memory.holder_alive);
        assert!(!rig.core.status().memory.suspended);
    }

    #[test]
    fn tripping_the_floor_releases_the_hold_and_the_refill_runs_at_half_speed() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        assert_eq!(rig.core.status().memory.held_target_bytes, 64 * MIB);
        // 可用内存跌破 12%：holder 立即释放全部持有，进程留着
        rig.collector.push(SampleResult::Data(Box::new(tight_memory())));
        assert_eq!(kinds(&rig.tick()), ["warn"]);
        let status = rig.core.status();
        assert_eq!(status.memory.phase, "floor-tripped");
        assert_eq!(status.memory.held_target_bytes, 0);
        assert!(status.memory.holder_alive, "底线状态：holder 还在就留着，不在也不重建（定案 M1）");
        // 回到恢复线以上：先退避一段（子计划 1 Task 10），再按减半的速率重填，所以用 tick_until
        rig.tick_until(|core| core.status().memory.held_target_bytes == 32 * MIB);
        assert_eq!(rig.core.status().memory.phase, "recovering");
    }

    #[test]
    fn a_broken_store_degrades_instead_of_failing_and_the_loop_keeps_running() {
        let dir = tempfile::tempdir().unwrap();
        let collector = FakeCollector::scripted([SampleResult::Warmup, SampleResult::Data(Box::new(low_memory()))]);
        let mut parts = parts(&collector, dir.path());
        // 父目录的位置上是一个普通文件：库打不开（父目录只是不存在的话，`Store::open` 会顺手建出来）。守护进程照样启动，只是存储降级
        std::fs::write(dir.path().join("nope"), b"not a directory").unwrap();
        parts.store_path = dir.path().join("nope").join("history.db");
        let (mut core, events) = DaemonCore::new(parts);
        assert_eq!(kinds(&events), ["info", "error"]);
        assert!(core.tick(1_000).is_empty());
        assert_eq!(kinds(&core.tick(2_000)), ["control"]);
        let status = core.status();
        assert!(status.store_degraded, "面板据此标出「存储降级」");
        assert!(status.memory.holder_alive, "存储坏了不影响维持");
        assert_eq!(core.events(10), Err(ApiError::StoreUnavailable("存储降级中".into())), "降级期间事件查询不可用");
        // 降级期间事件不落盘，stderr 是唯一的去处——上面的事件都已经交给调用方
        core.shutdown(3_000);
    }

    #[test]
    fn the_block_size_follows_the_total_memory_of_the_latest_sample() {
        // M5：块尺寸 = 总内存的 1%，限 1–64 MiB，只影响之后拉起的 holder
        let small = Snapshot { mem_total: 2_000_000_000, mem_used: 512 * MIB, mem_available: 2_000_000_000 - 512 * MIB, ..low_memory() };
        let mut rig = Rig::new(FakeCollector::scripted([SampleResult::Warmup, SampleResult::Data(Box::new(small))]));
        rig.tick();
        assert_eq!(kinds(&rig.tick()), ["control"]);
        let argv = || std::fs::read_to_string(rig.dir.path().join("argv.log")).unwrap_or_default();
        wait_until(|| argv().contains("--role mem --block-size 20000000"));
        assert_eq!(rig.core.block_size(), 20_000_000);
    }

    #[test]
    fn a_missing_program_is_reported_at_most_once_a_minute() {
        let dir = tempfile::tempdir().unwrap();
        let collector = FakeCollector::steady(low_memory());
        let mut parts = parts(&collector, dir.path());
        parts.program = dir.path().join("no-such-program");
        let (mut core, events) = DaemonCore::new(parts);
        assert_eq!(kinds(&events), ["info"]);
        let mut spawn_errors = 0;
        for second in 1..=70 {
            if kinds(&core.tick(second * 1_000)).contains(&"error") {
                spawn_errors += 1;
            }
        }
        assert_eq!(spawn_errors, 2, "第一拍报一次，60 秒后再报一次");
        core.shutdown(70_000);
    }
}
```

> 勘误（2026-12-16，总览 E-36、E-37、E-43）：
>
> - E-36：`a_broken_store_degrades_*` 的夹具「父目录不存在：库打不开」与子计划 2 的 `Store::open` 不符——它的契约是「父目录不存在时一并建出」，库照样打开。改成子计划 2 自己的测试用的办法：在父目录的位置放一个普通文件。四条断言未动。
> - E-37：`Store::history` 的区间是半开的 `[from, to)`，而 `a_good_sample_drives_*` 让查询时刻等于采样时间戳，最新的点落在窗口外。两次 `history(None, None, …)` 的查询时刻改成采样后 1 毫秒。断言本身未动。
> - E-43：`a_crashing_worker_storm_*` 偶发失败（本机 1/15 到 1/40）。原因在铺垫：每拍读数都低于目标，等 4 次崩溃退出被回收时 D 一直在涨，约 28 拍就顶到 `max_workers`；进程生灭偶尔一卡，D 先到上限，之后「继续上调」验不出。只改铺垫：crash 开关写在第一拍之前，第一拍给一个低于目标的读数（D = 0.8），之后读数落在目标带里；不再需要放宽 `max_workers`；清掉 crash 后补 150 拍低于目标的读数。8 条断言逐字未动，生产代码不动。

测试的写法有四点要知道：

- **不读真实时钟**：`tick` 的时间由 `Rig::tick` 每次加 1 秒，60 秒的暂停只要走 60 拍。`events_of` 连着走拍、中间不等；`settle` 与 `tick_until` 在两拍之间真实等 20 毫秒。
- **进程的生灭是异步的**：fork 之后要过几毫秒才真的退出。凡是依赖「子进程已经退出 / 已经启动」的断言都走 `tick_until` 或 `settle`，不断言「第几拍」。
- `crash` 文件是给假负载程序看的开关；`argv.log` 记下它被拉起时的参数，M5 的断言靠它。
- `steady` 让采样永远成功且读数不变；`push` 往 `scripted` 的采样序列末尾添一个，用来制造「突然跌破底线」。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard daemon::core`
预期：构建失败，`cannot find type DaemonCore`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! `DaemonCore`：守护进程的控制回路（架构说明 §1、§5、§7）。每秒一拍：回收 → 采样 → 决策 → 执行 → 记账。
//!
//! 不开线程、不读真实时间、不碰 tokio：时间由 `tick(now_ms)` 传入，采集器与负载程序是构造参数，
//! 测试可以直接喂采样序列。真实的时间与线程在 `run.rs`，API 一侧的包装在 `shared.rs`。

use std::path::PathBuf;

use resguard_api::proto::{ApiError, ControlView, EventDto, HistoryPointDto, HttpView, MemoryView, StatusResponse};
use resguard_core::collector::{Collector, ProcIds, SampleResult};
use resguard_core::config::Config;
use resguard_core::controller::{cpu, memory, ControlDecision, Controller, MAX_CONSECUTIVE_FAILURES};
use resguard_core::load::manager::{LoadCommand, LoadEvent, LoadManager};
use resguard_core::model::Snapshot;
use resguard_core::store::resilient::{Notice, StoreHandle};
use resguard_core::store::StoreError;

use super::settings::Settings;
use super::storm::{Storm, STORM_EXITS, STORM_HOLD_MS};

/// 同一条告警重复出现的最小间隔：采样持续失败、拉起子进程持续失败时，不每秒刷屏。
pub const ERROR_REPEAT_MS: i64 = 60_000;
/// `GET /api/history` 不带窗口时取最近一小时（总览 C-2）。
pub const HISTORY_WINDOW_MS: i64 = 3_600_000;

/// `DaemonCore` 发出的一条事件：已经写进 events 表，调用方再把它打到 stderr。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Unix 毫秒
    pub ts: i64,
    /// info / warn / error / control
    pub kind: String,
    pub message: String,
}

/// 构造参数。
pub struct Parts {
    pub collector: Box<dyn Collector>,
    /// 本二进制的路径：`LoadManager` 用它把自己再拉起来，扮演 worker 与 holder。
    pub program: PathBuf,
    pub config: Config,
    /// 运行时修改写回的配置文件（Task 24）。没有地方可写时为 `None`。
    pub config_path: Option<PathBuf>,
    /// 已经展开 `~` 的库文件路径。
    pub store_path: PathBuf,
    pub now_ms: i64,
}

pub struct DaemonCore {
    collector: Box<dyn Collector>,
    load: LoadManager,
    store: StoreHandle,
    settings: Settings,
    controller: Controller,
    /// 两类子进程各有一个崩溃风暴计数（Task 25）。
    worker_storm: Storm,
    holder_storm: Storm,
    started_ms: i64,
    last_tick_ms: i64,
    /// 最近一次成功的采样。
    last: Option<Snapshot>,
    /// 最近一次决策的区间；还没有决策过时为 `None`。
    zone: Option<cpu::Zone>,
    saturated: bool,
    /// 上一拍末尾的状态：`status()` 不带时间参数，读的是它们。
    cpu_suspended: bool,
    mem_suspended: bool,
    http_listening: bool,
    block_size: usize,
    block_total: Option<u64>,
    /// 下一次允许重复报「采样仍在失败」的时刻。
    next_failure_warn_ms: i64,
    /// 下一次允许重复报「拉起失败」的时刻。
    next_spawn_error_ms: i64,
    /// 本拍产生的事件，等调用方取走。
    log: Vec<Event>,
}

impl DaemonCore {
    /// 打开库（打不开就降级）、记一条启动事件。**这个函数不失败**（总览 D-14）。
    pub fn new(parts: Parts) -> (DaemonCore, Vec<Event>) {
        let Parts { collector, program, config, config_path, store_path, now_ms } = parts;
        let ncpu = collector.ncpu();
        let (store, notices) = StoreHandle::open(&store_path, config.store.retention_days, config.store.auto_cleanup, now_ms);
        let mut core = Self {
            collector,
            load: LoadManager::new(program, memory::block_size_for(0)),
            store,
            settings: Settings::new(config, config_path, ncpu),
            controller: Controller::new(ncpu),
            worker_storm: Storm::default(),
            holder_storm: Storm::default(),
            started_ms: now_ms,
            last_tick_ms: now_ms,
            last: None,
            zone: None,
            saturated: false,
            cpu_suspended: false,
            mem_suspended: false,
            http_listening: false,
            block_size: memory::block_size_for(0),
            block_total: None,
            next_failure_warn_ms: 0,
            next_spawn_error_ms: 0,
            log: Vec::new(),
        };
        core.emit(now_ms, "info", "ResGuard 已启动");
        for notice in &notices {
            core.notice(now_ms, notice);
        }
        let events = std::mem::take(&mut core.log);
        (core, events)
    }

    /// 走一拍，返回这一拍产生的事件。
    pub fn tick(&mut self, now_ms: i64) -> Vec<Event> {
        self.last_tick_ms = now_ms;
        let exits = self.load.reap();
        self.settle_exits(now_ms, &exits);
        let procs = self.load.proc_ids();
        match self.collector.sample(&procs, now_ms) {
            SampleResult::Data(snapshot) => self.on_sample(*snapshot, now_ms),
            // 首采样点（或失败后的第一个采样点）只记了基线：没有决策可执行，只补发心跳
            SampleResult::Warmup => self.load.heartbeat(),
            SampleResult::Failed(reason) => self.on_failure(now_ms, &reason),
        }
        self.cpu_suspended = self.worker_storm.holding(now_ms);
        self.mem_suspended = self.holder_storm.holding(now_ms);
        std::mem::take(&mut self.log)
    }

    /// SIGTERM / SIGINT：结束全部子进程，把缓冲里的采样落盘（架构说明 §5：目标 2 秒内）。返回产生的事件。
    pub fn shutdown(&mut self, now_ms: i64) -> Vec<Event> {
        self.load.shutdown();
        for notice in self.store.flush(now_ms) {
            self.notice(now_ms, &notice);
        }
        self.emit(now_ms, "info", "ResGuard 已停止");
        std::mem::take(&mut self.log)
    }

    pub fn status(&self) -> StatusResponse {
        let cpu = self.settings.cpu();
        let memory = self.settings.memory();
        let mem = &self.controller.mem;
        let load = self.load.worker_state();
        let pids = self.load.proc_ids();
        StatusResponse {
            ts: self.last.as_ref().map_or(self.started_ms, |snapshot| snapshot.ts),
            snapshot: self.last.clone(),
            control: ControlView {
                enabled: cpu.enabled,
                target_cpu: cpu.target,
                deadband: cpu.deadband,
                max_workers: cpu.max_workers,
                zone: self.zone.map_or("warmup", cpu::Zone::label).into(),
                d: self.controller.cpu.d,
                workers: pids.workers.len() as u32,
                worker_pids: pids.workers,
                saturated: self.saturated,
                worker_gain: self.controller.cpu.gain,
                suspended: self.cpu_suspended,
                overridden: self.settings.control_overridden(),
            },
            memory: MemoryView {
                enabled: memory.enabled,
                target_percent: memory.target_percent,
                deadband_percent: memory.deadband_percent,
                safety_floor_percent: memory.safety_floor_percent,
                phase: mem.phase.label().into(),
                // M4：面板上的持有量是 holder 的实际驻留量
                held_bytes: load.holder_resident,
                held_target_bytes: mem.held_cmd,
                holder_alive: load.holder_alive,
                holder_pid: pids.holder,
                suspended: self.mem_suspended,
            },
            paused: self.controller.pause.paused,
            fail_streak: self.controller.pause.fail_streak,
            store_degraded: self.store.degraded(),
            http: HttpView {
                enabled: self.settings.http_enabled(),
                listen: self.settings.config.api.http_listen.clone(),
                listening: self.http_listening,
                overridden: self.settings.http_overridden(),
            },
            uptime_ms: (self.last_tick_ms - self.started_ms).max(0),
        }
    }

    /// 历史查询。`to_ms` 缺省是现在，`from_ms` 缺省是往前一小时。
    pub fn history(&self, from_ms: Option<i64>, to_ms: Option<i64>, now_ms: i64) -> Result<Vec<HistoryPointDto>, ApiError> {
        let to_ms = to_ms.unwrap_or(now_ms);
        let from_ms = from_ms.unwrap_or(to_ms - HISTORY_WINDOW_MS);
        let points = self.store.history(from_ms, to_ms, now_ms).map_err(store_error)?;
        Ok(points.into_iter().map(HistoryPointDto::from).collect())
    }

    /// 最近的事件，新的在前。存储降级中不可用。
    pub fn events(&self, limit: u32) -> Result<Vec<EventDto>, ApiError> {
        let rows = self.store.recent_events(limit).map_err(store_error)?;
        Ok(rows.into_iter().map(EventDto::from).collect())
    }

    /// holder 的块尺寸（M5）。
    pub fn block_size(&self) -> usize {
        self.block_size
    }

    /// 回收到的异常退出。worker 记入风暴计数；holder 另记一条 warn——清账在随后内存控制律的 M1 分支里。
    fn settle_exits(&mut self, now_ms: i64, exits: &[LoadEvent]) {
        for exit in exits {
            match exit {
                LoadEvent::WorkerExited => {
                    let (storm, started) = std::mem::take(&mut self.worker_storm).record(now_ms);
                    self.worker_storm = storm;
                    // 暂停期内再次触发只是延长，不重复报
                    self.controller.cpu.suspended_until = self.worker_storm.deadline();
                    if started {
                        self.emit(now_ms, "error", format!("CPU worker 崩溃风暴：一分钟内退出超过 {STORM_EXITS} 次，暂停期内只降不升 D"));
                    }
                }
                LoadEvent::HolderExited => {
                    let (storm, started) = std::mem::take(&mut self.holder_storm).record(now_ms);
                    self.holder_storm = storm;
                    self.controller.mem.suspended_until = self.holder_storm.deadline();
                    if started {
                        self.emit(now_ms, "error", format!("内存 holder 崩溃风暴：一分钟内退出超过 {STORM_EXITS} 次，{hold} 秒内不重建", hold = STORM_HOLD_MS / 1000));
                    } else if !self.holder_storm.holding(now_ms) {
                        self.emit(now_ms, "warn", "内存 holder 已退出，持有量清零");
                    }
                }
            }
        }
    }

    fn on_sample(&mut self, sample: Snapshot, now_ms: i64) {
        self.last = Some(sample.clone());
        // M5：块尺寸跟着总内存走，只影响之后拉起的 holder
        if self.block_total != Some(sample.mem_total) {
            self.block_total = Some(sample.mem_total);
            self.block_size = memory::block_size_for(sample.mem_total);
            self.load.set_block_size(self.block_size);
        }
        let before = self.controller.mem.phase;
        let decision = self.controller.on_sample(&sample, &self.load.worker_state(), &self.settings.cpu(), &self.settings.memory(), now_ms);
        self.zone = Some(decision.cpu.zone);
        self.saturated = decision.cpu.saturated;
        if decision.resumed {
            self.emit(now_ms, "info", "采样恢复，控制回路继续增减");
        }
        if self.controller.mem.phase == memory::MemPhase::FloorTripped && before != memory::MemPhase::FloorTripped {
            let available = 100.0 * sample.mem_available as f32 / sample.mem_total.max(1) as f32;
            self.emit(now_ms, "warn", format!("可用内存 {available:.1}%，跌破安全底线 {}%：holder 释放全部持有", self.settings.memory().safety_floor_percent));
        }
        for notice in self.store.push(sample, now_ms) {
            self.notice(now_ms, &notice);
        }
        for notice in self.store.maintain(now_ms) {
            self.notice(now_ms, &notice);
        }
        self.apply(decision, now_ms);
    }

    /// 采样失败：跳过这一拍，只补发心跳。每次失败记 warn；进入暂停记 error；暂停期间每分钟提醒一次。
    fn on_failure(&mut self, now_ms: i64, reason: &str) {
        self.load.heartbeat();
        if self.controller.on_failure() {
            self.next_failure_warn_ms = now_ms + ERROR_REPEAT_MS;
            self.emit(now_ms, "error", format!("采样连续失败 {MAX_CONSECUTIVE_FAILURES} 次，控制回路暂停增减：{reason}"));
        } else if !self.controller.pause.paused {
            self.emit(now_ms, "warn", format!("采样失败，跳过这一拍：{reason}"));
        } else if now_ms >= self.next_failure_warn_ms {
            self.next_failure_warn_ms = now_ms + ERROR_REPEAT_MS;
            let streak = self.controller.pause.fail_streak;
            self.emit(now_ms, "warn", format!("采样仍在失败（已连续 {streak} 次）：{reason}"));
        }
    }

    /// 执行决策：让进程布局与命令一致。拉起失败不影响下一拍重试，但按分钟限频报 error。
    fn apply(&mut self, decision: ControlDecision, now_ms: i64) {
        let holder_alive = self.load.holder_alive();
        let command = LoadCommand::from_decision(&decision.cpu, &decision.mem, holder_alive);
        let before = self.load.proc_ids();
        let Err(error) = self.load.apply(&command) else {
            self.report_changes(now_ms, &before, decision.cpu.d);
            return;
        };
        if now_ms >= self.next_spawn_error_ms {
            self.next_spawn_error_ms = now_ms + ERROR_REPEAT_MS;
            self.emit(now_ms, "error", format!("拉起负载子进程失败，下一拍重试：{error}"));
        }
    }

    /// worker 增减与 holder 启停记 control 事件（规格 §3.3）。
    fn report_changes(&mut self, now_ms: i64, before: &ProcIds, d: f32) {
        let after = self.load.proc_ids();
        if after.workers.len() != before.workers.len() {
            self.emit(now_ms, "control", format!("CPU worker 数 {} → {}（D = {d:.2}）", before.workers.len(), after.workers.len()));
        }
        if before.holder.is_none() && after.holder.is_some() {
            self.emit(now_ms, "control", "内存 holder 已启动");
        }
        if before.holder.is_some() && after.holder.is_none() {
            self.emit(now_ms, "control", "内存 holder 已结束");
        }
    }

    /// 记一条事件：写进 events 表；存储因此报出的告警也是事件。都留给调用方打到 stderr。
    fn emit(&mut self, now_ms: i64, kind: &str, message: impl Into<String>) {
        let message = message.into();
        self.log.push(Event { ts: now_ms, kind: kind.into(), message: message.clone() });
        for notice in self.store.add_event(now_ms, kind, &message) {
            self.notice(now_ms, &notice);
        }
    }

    fn notice(&mut self, now_ms: i64, notice: &Notice) {
        self.log.push(Event { ts: now_ms, kind: notice.kind().into(), message: notice.message().to_string() });
    }
}

fn store_error(error: StoreError) -> ApiError {
    ApiError::StoreUnavailable(error.to_string())
}
```

> 勘误（2026-12-16，总览 E-33、E-34、E-35）：E-33，`LoadCommand` 等三个类型在 `load::manager` 里，`load` 模块根没有再导出；E-34，`ControlView.zone` 是 `String`，`Zone::label` 返回 `&'static str`，`.map_or(…)` 之后 `.into()`；E-35，`(core, std::mem::take(&mut core.log))` 从左到右求值，`core` 先被移走，改成先取 `events` 再组成元组。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard daemon::core`
预期：`11 passed`；`cargo test -p resguard daemon::storm` 仍为 `4 passed`。

涉及真实进程的五个测试（`a_crashing_*` 两个、`a_dead_holder_*`、`tripping_the_floor_*`、`the_block_size_*`）单个耗时毫秒到两三秒：等 60 秒的暂停要真实走 60 多拍。哪个失败先看它的 `status()` 输出：

- `a_crashing_*` 报「150 拍内条件未满足」且 `worker_pids` 一直是空的：假脚本没有执行权限，或 `tempfile` 所在分区挂载了 `noexec`。
- `the_block_size_*` 等不到 `argv.log`：看 macOS 上 `LoadManager` 追加的 `--parent` 是否排在 `--block-size` 之后（Task 27 的解析顺序），断言只认 `--role mem --block-size 20000000` 这一段连续文本。
- `failed_samples_*` 的恢复拍不是 `["info", "control"]`：先核对 `PauseState::on_success` 的 `RESUME_AFTER_OK_SAMPLES` 与 `CpuState` 的增益衰减（暂停期里 `update_gain` 照常运行，D 会多走一点），不要改事件顺序凑数。

- [ ] **Step 5：提交**

```bash
git add crates/resguard/src
git commit -m "feat: DaemonCore——每秒一拍的控制回路与事件"
```

## Task 31：控制命令、配置重载与 `DaemonShared`

**Files:**
- Create: `crates/resguard/src/daemon/shared.rs`、`crates/resguard/src/timefmt.rs`
- Modify: `crates/resguard/src/daemon/core.rs`（加命令方法）、`crates/resguard/src/daemon/testsupport.rs`（`Rig::new` 记下初始配置；加 `block_write_back`）
- Modify: `crates/resguard/src/daemon/mod.rs`（加 `pub mod shared;`）、`crates/resguard/src/lib.rs`（加 `pub mod timefmt;`）

> Task 30 的 `DaemonCore` 只会走拍。本任务补上两拍之间发生的事：API 的三个写命令（`PUT /api/control`、`PUT /api/http`、`POST /api/cleanup`）、配置重载（SIGHUP 与文件监听都落到 `reload_config`，L3），以及 serve 一侧对 HTTP 监听状态的回报。
>
> **`PUT /api/control`、`PUT /api/http` 的修改写回配置文件，再走一次配置重载**（总览 §4，Task 24）。写成了，把写进去的字节交给 `reload_config`——与 SIGHUP 同一个函数，所以立即生效、记一条 info「配置已重载」，重载去重也记下它（文件监听稍后的触发不算第二次）。写不进去，修改只在内存里生效，记一条 error，状态里 `overridden` 为真；请求里显式的 `null` 是放弃这份修改，回到文件里的值。
>
> 命令产生的事件与走拍的事件走同一条路：留在 `DaemonCore` 里，由下一次 `tick` 带给调用方（最多晚 1 秒打到 stderr）。这样 `run.rs` 只有事件的一个出口。
>
> `DaemonShared` 是 API 与控制回路之间的桥：API 跑在 tokio 线程上，`tick` 在主线程上，两边拿同一把锁——写回配置文件也都在这把锁下面，是串行的。`Backend` 的实现写在这里，路由（Task 29）只认那个 trait。HTTP 的应有状态由它经一条 watch 通道播给 serve 一侧（Task 32 订阅）：开关或配置一变就启停，不等下一拍；值没变不播。

- [ ] **Step 1：写失败测试**——五处改动。

(1) `daemon/mod.rs` 追加 `pub mod shared;`；`crates/resguard/src/lib.rs` 追加 `pub mod timefmt;`。

(2) `daemon/testsupport.rs` 两处：`Rig::new` 整个替换为下面第一个（Task 31 的 `prime_reload` 就是为了它）；`MAX_WAIT_TICKS` 之后追加第二个。

```rust
    /// 默认配置（`CONFIG`），并把这份内容记进重载去重：之后同样的内容不算一次重载。
    pub fn new(collector: FakeCollector) -> Self {
        let mut rig = Self::with_config(collector, config::parse(CONFIG).unwrap());
        rig.core.prime_reload(CONFIG.as_bytes());
        rig
    }
```

```rust
/// 让 `path` 上的写回失败（总览 §4 的「写不进去」）：用一个目录占住临时文件的位置。
/// 谁来写都写不进去，root 也一样——CI 的 Linux 任务就是 root。返回那个目录，撤掉障碍时删它。
pub fn block_write_back(path: &Path) -> PathBuf {
    let temporary = crate::daemon::config_write::temporary_path(path);
    std::fs::create_dir_all(&temporary).unwrap();
    temporary
}
```

(3) `core.rs` 测试模块：`use crate::daemon::testsupport::{…}` 的名单里加 `CONFIG` 与 `block_write_back`；`use resguard_api::proto::ApiError;` 改为 `use resguard_api::proto::{ApiError, Patch};`。测试模块末尾追加十一个测试。

前五个看 `PUT /api/control`。除第一个之外都用 `low_memory()`：CPU 在目标带里，不会因为 D 自己在涨而冒出 worker 增减的事件，断言里看到的 `control` 事件只能来自命令。写回成功的事件顺序是固定的：先是重载的 info，再是命令自己的 control。

```rust
    #[test]
    fn a_new_target_is_written_to_the_config_file_and_takes_effect_on_the_next_tick() {
        let mut rig = Rig::new(FakeCollector::steady(idle()));
        rig.tick();
        assert_eq!(rig.core.status().control.workers, 1, "目标 30：D = 0.8");
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(60.0)) };
        let view = rig.core.control(&patch, rig.now_ms).unwrap();
        assert_eq!((view.target_cpu, view.overridden), (60.0, false), "写回了文件：内存与文件一致");
        // 配置文件里是新值；原有的 HTTP 开关那一行还在
        let text = std::fs::read_to_string(&rig.config_path).unwrap();
        assert_eq!(config::parse(&text).unwrap().control.target_cpu, 60.0, "{text}");
        assert!(text.contains("http_enabled = false"), "{text}");
        // 命令产生的事件由下一拍带出：写回之后走了一次配置重载（info），命令本身一条 control；
        // 新目标也在这一拍的决策里生效：D = 0.8 + 50 / 23.3 ≈ 2.9，向上取整是 3 个 worker
        let events = rig.tick();
        assert_eq!(kinds(&events), ["info", "control", "control"], "{events:?}");
        assert!(events[1].message.contains("target_cpu = 60.0"), "{events:?}");
        assert!(events[2].message.contains("CPU worker 数 1 → 3"), "{events:?}");
    }

    #[test]
    fn disabling_control_releases_the_workers_but_keeps_the_holder() {
        let mut rig = Rig::new(FakeCollector::steady(idle()));
        rig.tick();
        let patch = ControlPatch { enabled: Patch::Set(Some(false)), target_cpu: Patch::Keep };
        let view = rig.core.control(&patch, rig.now_ms).unwrap();
        assert_eq!((view.enabled, view.d), (false, 0.8), "命令本身不改 D：下一拍的决策才改");
        assert_eq!(kinds(&rig.tick()), ["info", "control", "control"]);
        let status = rig.core.status();
        assert_eq!((status.control.workers, status.control.d), (0, 0.0), "关掉 CPU 维持：worker 全部结束");
        assert!(status.memory.holder_alive, "内存维持不受影响");
    }

    #[test]
    fn an_invalid_patch_is_rejected_and_leaves_no_trace() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(150.0)) };
        // 文案来自 `config::validate`：API 与配置文件报的是同一套错
        assert_eq!(rig.core.control(&patch, rig.now_ms), Err(ApiError::bad_request("control.target_cpu", "必须在 1–99 之间，实际 150")));
        assert!(rig.tick().is_empty(), "被拒的命令不记事件");
        assert_eq!(rig.core.status().control.target_cpu, 30.0);
        assert_eq!(std::fs::read_to_string(&rig.config_path).unwrap(), CONFIG, "被拒的请求不碰文件");
    }

    #[test]
    fn a_change_that_cannot_be_written_takes_effect_in_memory_and_null_drops_it() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let _obstacle = block_write_back(&rig.config_path);
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(45.0)) };
        let view = rig.core.control(&patch, rig.now_ms).unwrap();
        assert_eq!((view.target_cpu, view.overridden), (45.0, true), "写不进去：修改只在内存里生效，状态里看得出来");
        // 新目标 45 高于夹具的 30%：下一拍多拉起一个 worker，那是回路的 control，不是命令的
        let events = rig.tick();
        assert_eq!(kinds(&events), ["error", "control", "control"], "{events:?}");
        assert!(events[0].message.contains("运行时修改写回配置文件失败"), "{events:?}");
        assert!(events[2].message.contains("CPU worker 数 0 → 1"), "{events:?}");
        assert_eq!(std::fs::read_to_string(&rig.config_path).unwrap(), CONFIG, "写不进去，文件没动");
        // null：放弃这份修改，回到文件里的值。没有要写的了，不碰文件，也就没有重载
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(None) };
        let view = rig.core.control(&patch, rig.now_ms).unwrap();
        assert_eq!((view.target_cpu, view.overridden), (30.0, false));
        assert_eq!(kinds(&rig.tick()), ["control"]);
    }

    #[test]
    fn a_later_change_that_can_be_written_takes_the_failed_one_along() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let obstacle = block_write_back(&rig.config_path);
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(45.0)) };
        rig.core.control(&patch, rig.now_ms).unwrap();
        rig.tick();
        assert!(rig.core.status().control.overridden, "上一次没写回去");
        // 障碍撤掉，改另一个开关：上一次没写成的目标一起落盘，重载之后内存与文件一致
        std::fs::remove_dir(obstacle).unwrap();
        let patch = HttpPatch { enabled: Patch::Set(Some(true)) };
        let view = rig.core.set_http(&patch, rig.now_ms).unwrap();
        assert_eq!((view.enabled, view.overridden), (true, false));
        let status = rig.core.status();
        assert_eq!((status.control.target_cpu, status.control.overridden), (45.0, false));
        let text = std::fs::read_to_string(&rig.config_path).unwrap();
        let parsed = config::parse(&text).unwrap();
        assert_eq!((parsed.control.target_cpu, parsed.api.http_enabled), (45.0, true), "{text}");
        // 目标还是 45，而夹具的 CPU 恒为 30%：D 每一拍继续上调，又多一个 worker（回路的 control）
        let events = rig.tick();
        assert_eq!(kinds(&events), ["info", "control", "control"], "{events:?}");
        assert!(events[2].message.contains("CPU worker 数 1 → 2"), "{events:?}");
    }
```

> 勘误（总览 E-41）：**这两个测试的预期事件序列漏了控制回路自己发的 `control`**，实测必红。新目标 45 高于夹具恒定的 30%：下一拍多拉起一个 worker，那是回路的 `control`，不是命令的。预期改成 `["error", "control", "control"]` 与 `["info", "control", "control"]`，并断言多出来的那条是 worker 数的变化。

接下来是 HTTP 开关与清理：

```rust
    #[test]
    fn the_http_switch_reports_whether_the_server_is_really_listening() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        assert!(!rig.core.http_wanted(), "配置里 HTTP 是关的");
        let patch = HttpPatch { enabled: Patch::Set(Some(true)) };
        let view = rig.core.set_http(&patch, rig.now_ms).unwrap();
        assert_eq!((view.enabled, view.listening, view.overridden), (true, false, false), "写回了文件；serve 一侧还没监听上");
        assert!(rig.core.http_wanted());
        assert_eq!(kinds(&rig.tick()), ["info", "control"], "写回之后的重载是一条 info");
        // 端口被占用，起不来：serve 一侧回报一次失败，面板上仍是「没在监听」
        rig.core.report_http_failure("Address already in use", rig.now_ms);
        assert!(!rig.core.status().http.listening);
        assert_eq!(kinds(&rig.tick()), ["error"]);
        // 起来了：开始监听是一条 info
        rig.core.report_listening(true, rig.now_ms);
        assert!(rig.core.status().http.listening);
        assert_eq!(kinds(&rig.tick()), ["info"]);
        // 关掉：serve 一侧停了之后回报，又是一条 info
        let patch = HttpPatch { enabled: Patch::Set(Some(false)) };
        assert!(!rig.core.set_http(&patch, rig.now_ms).unwrap().enabled);
        assert_eq!(kinds(&rig.tick()), ["info", "control"]);
        rig.core.report_listening(false, rig.now_ms);
        assert_eq!(kinds(&rig.tick()), ["info"]);
    }

    #[test]
    fn cleanup_validates_its_argument_and_defaults_to_the_configured_retention() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let error = rig.core.cleanup(&CleanupBody { older_than_days: Some(0) }, rig.now_ms).unwrap_err();
        assert_eq!(error, ApiError::bad_request("older_than_days", "必须在 1–3650 之间"));
        assert!(rig.tick().is_empty(), "被拒的命令不记事件");
        let report = rig.core.cleanup(&CleanupBody { older_than_days: None }, rig.now_ms).unwrap();
        assert_eq!(report, CleanupView { older_than_days: 7, samples_1m: 0, events: 0 }, "不带参数：用配置里的保留期");
        let events = rig.tick();
        assert_eq!(kinds(&events), ["control"]);
        assert!(events[0].message.contains("保留 7 天"), "{events:?}");
    }

    #[test]
    fn cleanup_on_a_degraded_store_is_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let collector = FakeCollector::steady(low_memory());
        let mut parts = parts(&collector, dir.path());
        // 父目录的位置上是一个普通文件：库打不开（父目录只是不存在的话，`Store::open` 会顺手建出来）
        std::fs::write(dir.path().join("nope"), b"not a directory").unwrap();
        parts.store_path = dir.path().join("nope").join("history.db");
        let (mut core, _) = DaemonCore::new(parts);
        assert_eq!(
            core.cleanup(&CleanupBody { older_than_days: None }, 1_000),
            Err(ApiError::StoreUnavailable("存储降级中".into()))
        );
        core.shutdown(2_000);
    }
```

> 勘误（总览 E-36）：`cleanup_on_a_degraded_store_is_unavailable` 用的是 Task 30 那个测试的同一份夹具，同改。

最后三个看配置重载。`Rig::new` 已经把 `CONFIG` 记进去重，所以「同样的内容」不算重载；重载后的文本都带着 `http_enabled = false`，免得 HTTP 的应有状态在测试中途变掉。第一个测试重载进去的文本与磁盘上的文件不同——它模拟的是「文件被别人改了之后 SIGHUP」，只看内存这一侧：

```rust
    #[test]
    fn a_reload_takes_effect_at_once_and_the_file_wins() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(45.0)) };
        rig.core.control(&patch, rig.now_ms).unwrap();
        rig.tick();
        // 运行时修改已经写回文件，内存与文件一致。之后文件被改了：重载之后以文件为准
        let text = "[control]\ntarget_cpu = 50.0\n[store]\nretention_days = 3\n[api]\nhttp_enabled = false\n";
        rig.core.reload_config(text.as_bytes(), rig.now_ms);
        // 目标从 45 提到 50：这一拍再多一个 worker（回路的 control）
        let events = rig.tick();
        assert_eq!(kinds(&events), ["info", "control"], "{events:?}");
        assert!(events[1].message.contains("CPU worker 数 1 → 2"), "{events:?}");
        assert_eq!(rig.core.status().control.target_cpu, 50.0);
        assert!(!rig.core.status().control.overridden);
        // 保留期立即生效：不带参数的清理用的是新值
        let report = rig.core.cleanup(&CleanupBody { older_than_days: None }, rig.now_ms).unwrap();
        assert_eq!(report.older_than_days, 3);
    }

    #[test]
    fn fields_that_need_a_restart_are_reported_and_keep_their_old_values() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let text = "[api]\nhttp_listen = \"127.0.0.1:7789\"\nhttp_enabled = false\n[store]\nretention_days = 2\n";
        rig.core.reload_config(text.as_bytes(), rig.now_ms);
        let events = rig.tick();
        assert_eq!(kinds(&events), ["info", "warn"], "{events:?}");
        assert!(events[1].message.contains("api.http_listen"), "{events:?}");
        assert_eq!(rig.core.status().http.listen, "127.0.0.1:7788", "监听地址要重启才生效，仍是旧值");
        // 不需要重启的字段照常生效
        let report = rig.core.cleanup(&CleanupBody { older_than_days: None }, rig.now_ms).unwrap();
        assert_eq!(report.older_than_days, 2);
    }

    #[test]
    fn unchanged_content_is_not_a_reload_and_a_rejected_config_keeps_the_old_one() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        // 与启动时同一份内容：不算重载
        rig.core.reload_config(CONFIG.as_bytes(), rig.now_ms);
        assert!(rig.tick().is_empty(), "内容没变");
        // 非法配置：拒绝，保留旧配置，记 error
        rig.core.reload_config(b"[control]\ntarget_cpu = 200\n", rig.now_ms);
        let events = rig.tick();
        assert_eq!(kinds(&events), ["error"], "{events:?}");
        assert!(events[0].message.contains("control.target_cpu"), "{events:?}");
        assert_eq!(rig.core.status().control.target_cpu, 30.0);
        // 改对了：这一份内容放行
        rig.core.reload_config(b"[control]\ntarget_cpu = 35\n[api]\nhttp_enabled = false\n", rig.now_ms);
        assert_eq!(kinds(&rig.tick()), ["info"]);
        assert_eq!(rig.core.status().control.target_cpu, 35.0);
    }
```

> 勘误（总览 E-41）：同上。重载把目标从 45 提到 50，这一拍再多一个 worker，预期改成 `["info", "control"]`。

(4) `daemon/shared.rs` 只写下面的测试模块。API 调用放在另一个线程上，和运行时里的真实位置一致：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::testsupport::{idle, kinds, parts, FakeCollector};
    use resguard_api::proto::{HttpPatch, Patch};

    #[test]
    fn the_serve_side_hears_http_switch_changes_at_once() {
        let collector = FakeCollector::steady(idle());
        let dir = tempfile::tempdir().unwrap();
        let (core, _) = DaemonCore::new(parts(&collector, dir.path()));
        let shared = DaemonShared::new(core).into_shared();
        let mut wanted = shared.http_wanted();
        assert!(!*wanted.borrow_and_update(), "启动时按配置：CONFIG 里 HTTP 是关的");
        // 开：马上通知 serve 一侧，不用等下一拍
        shared.set_http(&HttpPatch { enabled: Patch::Set(Some(true)) }).unwrap();
        assert!(wanted.has_changed().unwrap(), "开了开关要有通知");
        assert!(*wanted.borrow_and_update());
        // 还是开：不算变化。serve 一侧若被白白叫醒，会把好好的监听拆掉重来
        shared.set_http(&HttpPatch { enabled: Patch::Set(Some(true)) }).unwrap();
        assert!(!wanted.has_changed().unwrap(), "值没变不重复通知");
        // 配置重载把开关改回去：同样马上通知
        shared.reload_config(b"[api]\nhttp_enabled = false\n", 3_000);
        assert!(wanted.has_changed().unwrap(), "重载改了开关");
        assert!(!*wanted.borrow_and_update());
    }

    #[test]
    fn the_api_and_the_loop_share_one_core() {
        let collector = FakeCollector::steady(idle());
        let dir = tempfile::tempdir().unwrap();
        let (core, _) = DaemonCore::new(parts(&collector, dir.path()));
        let shared = DaemonShared::new(core).into_shared();
        // 控制回路走拍：拉起 worker 与 holder
        assert_eq!(kinds(&shared.tick(1_000)), ["control", "control"]);
        let status = shared.status();
        assert_eq!(status.control.workers, 1);
        assert!(status.memory.holder_alive);
        assert_eq!(status.uptime_ms, 1_000);
        // API 在另一个线程上（tokio 运行时）：经同一把锁改目标
        let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(60.0)) };
        let api = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || shared.control(&patch).unwrap().target_cpu)
        };
        assert_eq!(api.join().unwrap(), 60.0);
        assert_eq!(kinds(&shared.tick(2_000)), ["info", "control", "control"], "写回之后的重载是一条 info");
        assert_eq!(shared.status().control.workers, 3, "新目标在下一拍生效");
        // 事件真的写进了库：API 读得到
        let events = shared.events(Some(100)).unwrap();
        assert!(events.iter().any(|event| event.message.contains("target_cpu = 60.0")), "{events:?}");
        // 退出路径：shutdown 的事件照样拿得到
        assert_eq!(kinds(&shared.shutdown(3_000)), ["info"]);
        assert!(!shared.status().memory.holder_alive);
    }
}
```

> 勘误（总览 E-40）：两处调不通。`shared.set_http(&patch, now_ms)`——`Backend::set_http` 只有一个参数；`Backend::status(&shared)`——`shared` 是 `Arc<DaemonShared>`，按路径调 trait 方法推不出 impl（E0277）。两处都改成方法调用 `shared.set_http(&patch)` 与 `shared.status()`。断言未动。

(5) `timefmt.rs` 只写下面的测试模块。`utc` 不看时区，结果处处相同；`local` 跟着系统时区走，只验形状与走向：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_renders_the_calendar_date_and_the_clock() {
        assert_eq!(utc(0), "1970-01-01 00:00:00");
        assert_eq!(utc(1_797_292_800_000), "2026-12-15 00:00:00");
        assert_eq!(utc(959_999), "1970-01-01 00:15:59", "毫秒截到秒");
        assert_eq!(utc(951_782_400_000), "2000-02-29 00:00:00", "闰日");
        assert_eq!(utc(-1_000), "1969-12-31 23:59:59", "纪元之前");
    }

    #[test]
    fn local_time_keeps_the_shape_and_follows_the_instant() {
        // 2026-12-15 00:00:00 UTC。今天的时区偏移都是整分钟，所以秒数不随时区变
        let noon = 1_797_292_800_000;
        let first = local(noon);
        let later = local(noon + 1_000);
        assert_eq!((first.len(), &first[10..11]), (19, " "), "{first}");
        assert!(first.ends_with(":00"), "{first}");
        assert_eq!((&later[..17], &later[17..]), (&first[..17], "01"), "晚一秒：只差秒数：{first} → {later}");
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard -- daemon timefmt`

预期：构建失败，`no method named control found for struct DaemonCore`（后面的 `prime_reload`、`http_wanted`、`DaemonShared`、`utc`、`local` 同样找不到）。

> 勘误（总览 E-38）：`cargo test` 只收一个位置过滤词，改成 `cargo test -p resguard -- daemon timefmt`。

- [ ] **Step 3：最小实现**——三个文件。

`core.rs` 四处改动。

(a) 导入：`use resguard_api::proto::{…}` 的名单换成下面第一行，后面加两行：

```rust
use resguard_api::proto::{
    ApiError, CleanupBody, CleanupView, ControlPatch, ControlView, EventDto, HistoryPointDto, HttpPatch, HttpView, MemoryView, StatusResponse,
};
use resguard_core::config::{self, limits, reload::ReloadGate, Config, ConfigError};
use super::settings::WriteBack;
```

> 勘误（总览 E-39）：导入清单漏了 `MemoryView`（`status()` 在用），补上。

(b) `DaemonCore` 加一个字段（放在 `log` 之后），`new()` 的结构体字面量末尾同步加一行：

```rust
    /// 配置重载的去重（L3）。
    reload: ReloadGate,
```

```rust
            reload: ReloadGate::default(),
```

(c) `impl DaemonCore` 里，`block_size()` 之后追加：

```rust
    /// `PUT /api/control`（总览 §4）：修改写回配置文件，再走一次配置重载；写不进去就只在内存里生效。
    /// 校验与配置文件是同一套规则（L9）：越界的值被拒，文件不动，也不记事件。新目标在下一拍的决策里生效。
    pub fn control(&mut self, patch: &ControlPatch, now_ms: i64) -> Result<ControlView, ApiError> {
        let written = self.settings.set_control(patch).map_err(config_error)?;
        self.after_write_back(written, now_ms);
        let view = self.status().control;
        self.emit(now_ms, "control", format!("CPU 控制更新：enabled = {}，target_cpu = {:.1}", view.enabled, view.target_cpu));
        Ok(view)
    }

    /// HTTP 的应有状态：内存里生效的值（写回成功的，就是配置文件里的值）。`run.rs` 据此启停 HTTP 服务。
    pub fn http_wanted(&self) -> bool {
        self.settings.http_enabled()
    }

    /// `PUT /api/http`（总览 §4）：同 `control`。
    pub fn set_http(&mut self, patch: &HttpPatch, now_ms: i64) -> Result<HttpView, ApiError> {
        let written = self.settings.set_http(patch);
        self.after_write_back(written, now_ms);
        self.emit(now_ms, "control", if self.http_wanted() { "HTTP 开关：开" } else { "HTTP 开关：关" });
        Ok(self.status().http)
    }

    /// 运行时修改写回之后（总览 §4）。写成了：把写进去的字节当一次配置重载——与 SIGHUP 同一条路，
    /// 去重也记下它，文件监听稍后的触发不算第二次（L3）。没写进去：修改只在内存里生效，记一条 error。
    fn after_write_back(&mut self, written: WriteBack, now_ms: i64) {
        match written {
            WriteBack::Saved(bytes) => self.reload_config(&bytes, now_ms),
            WriteBack::Unchanged => {}
            WriteBack::Failed(error) => {
                self.emit(now_ms, "error", format!("运行时修改写回配置文件失败，只在内存里生效，重启后回到文件里的值：{error}"));
            }
        }
    }

    /// serve 一侧的回报：HTTP 开始监听了，或者已经停了。状态没变就不记事件。
    pub fn report_listening(&mut self, listening: bool, now_ms: i64) {
        if self.http_listening == listening {
            return;
        }
        self.http_listening = listening;
        let message = if listening {
            format!("HTTP 开始监听 {}", self.settings.config.api.http_listen)
        } else {
            "HTTP 已停止监听".to_owned()
        };
        self.emit(now_ms, "info", message);
    }

    /// serve 一侧的回报：HTTP 应当开着，却起不来（多半是端口被占用）。面板上仍显示「没在监听」。
    pub fn report_http_failure(&mut self, reason: &str, now_ms: i64) {
        self.http_listening = false;
        self.emit(now_ms, "error", format!("HTTP 起不来，稍后重试：{reason}"));
    }

    /// `POST /api/cleanup`：不带 `older_than_days` 时用配置里的保留期。
    pub fn cleanup(&mut self, body: &CleanupBody, now_ms: i64) -> Result<CleanupView, ApiError> {
        let days = body.older_than_days.unwrap_or(self.settings.config.store.retention_days);
        if !(limits::RETENTION_DAYS.0..=limits::RETENTION_DAYS.1).contains(&days) {
            return Err(ApiError::bad_request(
                "older_than_days",
                format!("必须在 {}–{} 之间", limits::RETENTION_DAYS.0, limits::RETENTION_DAYS.1),
            ));
        }
        match self.store.cleanup(days, now_ms) {
            Ok(report) => {
                self.emit(
                    now_ms,
                    "control",
                    format!("手动清理：保留 {days} 天，删除 {} 个聚合点、{} 条事件", report.samples_1m, report.events),
                );
                Ok(CleanupView { older_than_days: days, samples_1m: report.samples_1m, events: report.events })
            }
            Err((error, notices)) => {
                for notice in notices {
                    self.notice(now_ms, &notice);
                }
                Err(store_error(error))
            }
        }
    }

    /// 记下启动时那份配置的内容：之后文件没变就不算一次重载。
    pub fn prime_reload(&mut self, bytes: &[u8]) {
        self.reload.admit(bytes);
    }

    /// 配置重载（SIGHUP 或文件监听，L3）。内容没变什么都不做。
    /// 非法配置保留旧配置并记 error（架构说明 §5）；需要重启才生效的字段维持旧值并告警。
    pub fn reload_config(&mut self, bytes: &[u8], now_ms: i64) {
        if self.reload.admit(bytes).is_none() {
            return;
        }
        let text = String::from_utf8_lossy(bytes);
        match config::parse(&text) {
            Ok(new) => {
                let restart = self.settings.reload(new);
                let store = &self.settings.config.store;
                self.store.set_retention_policy(store.retention_days, store.auto_cleanup);
                self.emit(now_ms, "info", "配置已重载");
                if !restart.is_empty() {
                    self.emit(now_ms, "warn", format!("有配置项要重启才生效，仍是旧值：{}", restart.join("、")));
                }
            }
            Err(error) => self.emit(now_ms, "error", format!("新配置被拒，继续用旧配置：{error}")),
        }
    }
```

(d) `store_error` 之后追加：

```rust
fn config_error(error: ConfigError) -> ApiError {
    ApiError::BadRequest { field: error.field, message: error.message }
}
```

`daemon/shared.rs` 在测试模块上方写入：

```rust
//! API 与控制回路共享同一个 `DaemonCore`：API 跑在 tokio 线程上，控制回路的 `tick` 在主线程上，中间只有一把锁。
//!
//! `DaemonCore` 的每个方法都很短（最慢的是 `shutdown`，要等子进程退出；其次是写回配置文件的 `control` 与
//! `set_http`，读一次、写一次文件），锁不会被长时间占住，所以在单线程运行时上直接拿锁，不另开阻塞线程池。

use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::watch;

use resguard_api::proto::{
    ApiError, Backend, CleanupBody, CleanupView, ControlPatch, ControlView, EventDto, HistoryPointDto, HttpPatch, HttpView, StatusResponse,
};
use resguard_api::router::EVENTS_DEFAULT;
use resguard_core::time::now_ms;

use super::core::{DaemonCore, Event};

pub struct DaemonShared {
    core: Mutex<DaemonCore>,
    /// HTTP 应有状态的广播。开关或配置改了它，serve 一侧立刻跟着启停，不用等下一拍（Task 32 订阅）。
    http_wanted: watch::Sender<bool>,
}

impl DaemonShared {
    pub fn new(core: DaemonCore) -> Self {
        let http_wanted = watch::channel(core.http_wanted()).0;
        Self { core: Mutex::new(core), http_wanted }
    }

    /// 包成 `Arc`：路由要的是 `Arc<dyn Backend>`，serve 一侧与主循环也各留一份。
    pub fn into_shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// HTTP 应有状态的订阅端，交给 `supervise_http`。
    pub fn http_wanted(&self) -> watch::Receiver<bool> {
        self.http_wanted.subscribe()
    }

    /// 拿锁。持锁的线程 panic 过也照常继续用：`DaemonCore` 里没有会被 panic 打断到一半的状态。
    pub fn lock(&self) -> MutexGuard<'_, DaemonCore> {
        self.core.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 走一拍（主循环每秒一次）。
    pub fn tick(&self, now_ms: i64) -> Vec<Event> {
        self.lock().tick(now_ms)
    }

    pub fn reload_config(&self, bytes: &[u8], now_ms: i64) {
        self.lock().reload_config(bytes, now_ms);
        self.sync_http();
    }

    /// SIGTERM / SIGINT：结束全部子进程并落盘。
    pub fn shutdown(&self, now_ms: i64) -> Vec<Event> {
        self.lock().shutdown(now_ms)
    }

    /// 把 HTTP 的应有状态播出去。值没变就不播：serve 一侧被白白叫醒，会把正常的监听拆掉重来。
    fn sync_http(&self) {
        let wanted = self.lock().http_wanted();
        if *self.http_wanted.borrow() != wanted {
            // 没有订阅者时 send 失败，不算错误
            let _ = self.http_wanted.send(wanted);
        }
    }

    /// 事件打到 stderr，一行一条：`2026-12-15 10:00:00 [warn] 采样失败…`。
    /// 写不进 stderr 也没有别的去处，所以不看 `eprintln!` 的结果。
    pub fn print(events: &[Event]) {
        for event in events {
            eprintln!("{} [{}] {}", crate::timefmt::local(event.ts), event.kind, event.message);
        }
    }
}

/// 路由背后的实现：每个端点拿一次锁，调 `DaemonCore` 的对应方法。`limit` 路由已经给过默认值，这里的只是兜底。
impl Backend for DaemonShared {
    fn status(&self) -> StatusResponse {
        self.lock().status()
    }

    fn history(&self, from_ms: Option<i64>, to_ms: Option<i64>) -> Result<Vec<HistoryPointDto>, ApiError> {
        self.lock().history(from_ms, to_ms, now_ms())
    }

    fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ApiError> {
        self.lock().events(limit.unwrap_or(EVENTS_DEFAULT))
    }

    fn control(&self, patch: &ControlPatch) -> Result<ControlView, ApiError> {
        let result = self.lock().control(patch, now_ms());
        // 写回之后走了一次配置重载：之前没写回去的 HTTP 开关可能跟着落盘，应有状态要重新播一遍
        self.sync_http();
        result
    }

    fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ApiError> {
        let result = self.lock().set_http(patch, now_ms());
        self.sync_http();
        result
    }

    fn cleanup(&self, body: &CleanupBody) -> Result<CleanupView, ApiError> {
        self.lock().cleanup(body, now_ms())
    }
}
```

`timefmt.rs` 在测试模块上方写入：

```rust
//! 时间的显示格式：stderr 日志与 TUI 共用。

/// Unix 毫秒 → UTC 的 `YYYY-MM-DD HH:MM:SS`。不看时区，所以结果处处相同；也是 `local` 失败时的退路。
pub fn utc(ms: i64) -> String {
    let secs = ms.div_euclid(1_000);
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let clock = secs.rem_euclid(86_400);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", clock / 3_600, clock / 60 % 60, clock % 60)
}

/// Unix 毫秒 → 本地时间的 `YYYY-MM-DD HH:MM:SS`。时区取系统的；系统给不出时退回 UTC。
pub fn local(ms: i64) -> String {
    // 不写类型名：musl 目标上 `libc::time_t` 带 deprecated 标记，`-D warnings` 下是错误。类型由 `localtime_r` 的签名推出来
    let secs = ms.div_euclid(1_000) as _;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 tm 的合法初值
    // SAFETY: 传入的是有效的 time_t 与可写的 tm；localtime_r 不用全局状态，线程安全。
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return utc(ms);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// 天数（1970-01-01 起算，可为负）→ 公历年月日。出自 Howard Hinnant 的 `civil_from_days`。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m as u32, d as u32)
}
```

> 勘误（总览 E-42）：`libc::time_t` 在 musl 目标上是 deprecated（libc 0.2.191），musl 的 `-D warnings` 下编译不过。改成 `as _`，目标类型由 `localtime_r` 的参数推出。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard -- daemon timefmt`

预期：`daemon::core` 为 `22 passed`（Task 30 的 11 个加本任务的 11 个），`daemon::shared` 为 `2 passed`，`timefmt` 为 `2 passed`。

> 勘误（总览 E-38）：`cargo test` 只收一个位置过滤词，改成 `cargo test -p resguard -- daemon timefmt`。

哪个失败先看：

- 重载的三个测试里多出一条 `info`「配置已重载」：`Rig::new` 没有调 `prime_reload`，见 Step 1 (2)。
- `a_new_target_*`、`disabling_control_*`、`the_api_and_the_loop_*` 少了打头的 `info`，或者 `overridden` 是 `true`：`control` 没有经 `after_write_back` 走 `reload_config`，或者 `Rig` 的 `config_path` 不是 `parts()` 写出配置文件的那个路径（Task 30）。
- `a_change_that_cannot_be_written_*` 报的 error 不是「运行时修改写回配置文件失败」：`block_write_back` 占的目录必须正好是 `config_write::temporary_path` 算出来的那个位置。
- `the_http_switch_*` 的事件对不上：`report_listening` 在状态没变时必须直接返回，不记事件；`set_http` 写回成功后先有一条 `info`「配置已重载」。
- `the_serve_side_hears_*` 报「值没变不重复通知」：`sync_http` 少了与当前值的比较，或者 `set_http` 先 `sync_http` 后又拿了一次锁。
- `local_time_*` 在 CI 上失败而本机通过：CI 容器没有时区数据时 `localtime_r` 按 utc 处理，秒数与分钟数的断言仍然成立；若仍失败，打印出的字符串发出来，不要改断言凑数。

- [ ] **Step 5：提交**

```bash
git add crates/resguard/src
git commit -m "feat: 控制命令、配置重载与 DaemonShared"
```

## Task 32：监听——Unix socket 常驻，HTTP 可开关

**Files:**
- Create: `crates/resguard/src/daemon/serve.rs`
- Modify: `crates/resguard/src/daemon/mod.rs`（加 `pub mod serve;`）
- Modify: `crates/resguard/Cargo.toml`（加 `axum = { workspace = true }`）

> 勘误（总览 E-47）：`serve.rs` 直接用 `axum::Router` 与 `axum::serve`，而 `resguard` 这个 crate 的依赖里没有 `axum`（只有 `resguard-api` 有，也没有再导出）。`crates/resguard/Cargo.toml` 加 `axum = { workspace = true }`。

> 规格 §5.1：Unix socket 常驻，HTTP 可开关，两者共用同一路由。socket 文件权限 0600、退出时删掉（总览 D-17）；HTTP 的启停跟随「应有状态」（Task 31 的 `http_wanted`），起不来时面板上要看得出来是「开着，但没在监听」。
>
> 写法依据（已对照 tokio 1.54.2 与 axum 0.8.1 的源码核实，执行时仍以编译器为准）：
>
> - tokio 的 `UnixListener` 没有实现 `FromRawFd`，只能由 `std::os::unix::net::UnixListener` 经 `from_std` 转过来；`from_std` 要求监听器已是**非阻塞**，并且**必须在运行时里调用**（离开运行时直接 panic）。所以建 socket、改权限、绑定、转成 tokio 监听器都放在 `serve_unix` 里，整个函数只在运行时里被调用。
> - `axum::serve` 对 `tokio::net::TcpListener` 与 `tokio::net::UnixListener` 都适用，返回 `io::Result<()>`；一般的 accept 错误它自己重试，_future_ 真正返回只可能是监听器的致命错误。
> - 被测的服务照例在后台线程里各起一个单线程运行时，测试本身用阻塞的客户端去连（见本子计划「执行约定」）。

- [ ] **Step 1：写失败测试**——`daemon/mod.rs` 追加 `pub mod serve;`；`serve.rs` 只写下面的测试模块。

测试里 HTTP 不绑默认的 7788：开发机上那上面可能正跑着真的守护进程。让内核挑一个空闲端口。

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read, Write};
    use std::net::TcpStream;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;

    use resguard_api::{http1, router::api_router};
    use resguard_api::proto::{HttpPatch, Patch};

    use crate::daemon::core::{DaemonCore, Event};
    use crate::daemon::testsupport::{FakeCollector, low_memory, parts, wait_until};

    /// 一个真的 `DaemonCore`（假采集器、假负载程序）连同它的临时目录。
    /// 字段顺序有意如此：`shared` 先销毁，子进程先被结束，目录再被清掉。
    struct Harness {
        shared: Arc<DaemonShared>,
        _dir: tempfile::TempDir,
        now_ms: i64,
    }

    impl Harness {
        fn new() -> Self {
            let collector = FakeCollector::steady(low_memory());
            let dir = tempfile::tempdir().unwrap();
            let (core, _) = DaemonCore::new(parts(&collector, dir.path()));
            Self { shared: DaemonShared::new(core).into_shared(), _dir: dir, now_ms: 0 }
        }

        /// 反复走拍（假时钟每次 1 秒，真实等待 20 毫秒），直到 `accept` 认可这一拍的事件；最多 5 秒。
        /// 返回那一拍的事件；超时返回最后一拍的事件，让断言把内容打出来。
        fn tick_until(&mut self, accept: impl Fn(&[Event]) -> bool) -> Vec<Event> {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                self.now_ms += 1_000;
                let events = self.shared.tick(self.now_ms);
                if accept(&events) || std::time::Instant::now() > deadline {
                    return events;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// 在后台线程的单线程运行时里跑 `supervise_http`（重试间隔 100 毫秒）。`wanted` 的发送端被丢弃时它自己退出。
    fn supervisor(wanted: watch::Receiver<bool>, listen: &str, shared: Arc<DaemonShared>) -> std::thread::JoinHandle<()> {
        let router = api_router(shared.clone());
        let listen = listen.to_owned();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
                .block_on(supervise_http(wanted, &listen, router, shared, Duration::from_millis(100)));
        })
    }

    /// 一个现在空着的回环地址：让内核挑一个端口，再放开。
    fn free_address() -> String {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().to_string()
    }

    /// 在接通的流上发一个 GET，返回应答的 JSON。读超时或应答不是 200 都是 `None`。
    fn get_on(stream: impl Read + Write, target: &str) -> Option<serde_json::Value> {
        let mut stream = stream;
        http1::write_request(&mut stream, "GET", target, None).ok()?;
        let response = http1::read_response(&mut BufReader::new(stream)).ok()?;
        (response.status == 200).then(|| serde_json::from_slice(&response.body).ok()).flatten()
    }

    /// 连上 HTTP 发一个 GET；读超时 2 秒。
    fn get_http(listen: &str) -> Option<serde_json::Value> {
        let stream = TcpStream::connect(listen).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        get_on(stream, "/api/status")
    }

    /// 连上 Unix socket 发一个 GET；读超时 2 秒。
    fn get_unix(path: &Path) -> Option<serde_json::Value> {
        let stream = UnixStream::connect(path).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        get_on(stream, "/api/status")
    }

    #[test]
    fn the_unix_socket_is_private_serves_the_api_and_is_removed_on_exit() {
        let dir = tempfile::tempdir().unwrap();
        let harness = Harness::new();
        let router = api_router(harness.shared.clone());
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let probe = dir.path().join("resguard.sock");
        let path = probe.clone();
        let served = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
                tokio::select! {
                    result = serve_unix(&path, router) => panic!("serve_unix 不该自己返回：{result:?}"),
                    _ = stop_rx => {}
                }
            });
        });
        wait_until(|| get_unix(&probe).is_some());
        assert_eq!(std::fs::metadata(&probe).unwrap().permissions().mode() & 0o777, 0o600, "只有本用户能连");
        let _ = stop_tx.send(());
        served.join().unwrap();
        assert!(!probe.exists(), "退出时删掉 socket 文件（总览 D-17）");
    }

    #[test]
    fn a_path_that_does_not_fit_the_socket_address_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let long = dir.path().join("x".repeat(200));
        let error = unix_addr(&long).unwrap_err();
        assert!(error.to_string().contains("过长"), "{error}");
        let inner = dir.path().join("a\0b");
        assert!(unix_addr(&inner).is_err(), "路径里不能有 NUL");
    }

    #[test]
    fn a_path_already_taken_by_another_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resguard.sock");
        std::fs::write(&path, "别人的文件").unwrap();
        let harness = Harness::new();
        let router = api_router(harness.shared.clone());
        // 要在运行时里调用（`from_std` 的要求）
        let error = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(serve_unix(&path, router)).expect_err("地址已被占用");
        assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse, "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "别人的文件", "绑定失败：那个位置上的文件不是我们建的，不动它");
    }

    #[test]
    fn http_follows_the_switch_and_reports_whether_it_is_really_listening() {
        let mut harness = Harness::new();
        let (wanted_tx, wanted_rx) = watch::channel(false);
        let listen = free_address();
        let supervisor = supervisor(wanted_rx, &listen, Arc::clone(&harness.shared));
        assert!(get_http(&listen).is_none(), "开关是关的：不该有人在监听");
        // 开：先监听上，再回报
        wanted_tx.send(true).unwrap();
        wait_until(|| get_http(&listen).is_some());
        let events = harness.tick_until(|events| events.iter().any(|event| event.message.contains("HTTP 开始监听")));
        assert!(harness.shared.lock().status().http.listening, "{events:?}");
        // 关：端口随即放开，记一条「已停止」
        wanted_tx.send(false).unwrap();
        wait_until(|| get_http(&listen).is_none());
        let events = harness.tick_until(|events| events.iter().any(|event| event.message.contains("HTTP 已停止监听")));
        assert!(!harness.shared.lock().status().http.listening, "{events:?}");
        // 再开：又监听上
        wanted_tx.send(true).unwrap();
        wait_until(|| get_http(&listen).is_some());
        // 发送端被丢弃（守护进程退出）：supervise_http 结束，端口放开
        drop(wanted_tx);
        supervisor.join().unwrap();
        assert!(get_http(&listen).is_none());
    }

    #[test]
    fn an_occupied_port_is_reported_once_and_retried_until_it_is_free() {
        let mut harness = Harness::new();
        // 先把这个端口占住
        let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let listen = squatter.local_addr().unwrap().to_string();
        let (wanted_tx, wanted_rx) = watch::channel(true);
        let supervisor = supervisor(wanted_rx, &listen, Arc::clone(&harness.shared));
        let events = harness.tick_until(|events| events.iter().any(|event| event.kind == "error"));
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(events[0].message.contains("HTTP 起不来"), "{events:?}");
        // 面板上看得出问题：开关是开着的（这里直接驱动开关，修改照常写回配置文件），但没在监听
        harness.shared.lock().set_http(&HttpPatch { enabled: Patch::Set(Some(true)) }, harness.now_ms).unwrap();
        let _ = harness.tick_until(|events| !events.is_empty());
        let status = harness.shared.lock().status();
        assert_eq!((status.http.enabled, status.http.listening), (true, false));
        // 每 100 毫秒重试一次；同一轮失败只报一次
        std::thread::sleep(Duration::from_millis(350));
        harness.now_ms += 1_000;
        assert!(harness.shared.tick(harness.now_ms).is_empty(), "重试不重复报");
        // 端口放开了：下一次重试就监听上
        drop(squatter);
        wait_until(|| get_http(&listen).is_some());
        drop(wanted_tx);
        supervisor.join().unwrap();
    }
}
```

> 勘误（2026-12-16，总览 E-45、E-46、E-48）：E-45，`api_router` 定义在 `router` 模块里，crate 根没有再导出；E-48，`api_router` 要 `Arc<dyn Backend>`，`Arc::clone(&shared)` 的返回类型推不回去，改成方法调用，`Arc<DaemonShared>` 在实参处加宽，断言未动；E-46，`a_path_already_taken_by_another_file_is_left_alone` 是新增的：绑定成功之后再出错要删掉绑定建出的 socket 文件，绑定没成功则不动那个位置上的文件，这一条计划里没有测试守着。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard daemon::serve`

预期：构建失败，`cannot find function serve_unix`（`supervise_http`、`unix_addr` 同样找不到）。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! 监听（规格 §5.1）：Unix socket 常驻，HTTP 可开关。两者共用同一个路由与 `Backend`，跑在同一个单线程运行时上。

use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::watch;

use resguard_core::time::now_ms;

use super::shared::DaemonShared;

/// socket 文件的权限。socket 上的 API 不鉴权，连得上就能改目标：只让本用户连（总览 D-17）。
const SOCKET_MODE: u32 = 0o600;
/// 等待连接的队列长度。
const BACKLOG: libc::c_int = 128;

/// 在 `path` 上服务，直到将来被丢弃（收到退出信号，或运行时关闭）；丢弃时删掉 socket 文件（总览 D-17）。
/// **只能在运行时里调用**（原因见 `bind`）。
pub async fn serve_unix(path: &Path, router: Router) -> io::Result<()> {
    let listener = bind(path)?;
    let _socket_file = SocketFile(listener.local_addr()?.as_pathname().map(Path::to_path_buf));
    axum::serve(listener, router).await
}

/// 以 0600 绑定 Unix socket，返回 tokio 的监听器。
///
/// tokio 的 `UnixListener` 只能由标准库的监听器经 `from_std` 转过来，而 `from_std` 离开运行时会 panic，
/// 并且要求监听器已经是非阻塞的——所以绑定只能发生在运行时里。
fn bind(path: &Path) -> io::Result<UnixListener> {
    // SAFETY: 描述符由 bind_raw 新建，随后交给标准库的监听器，由它负责关闭。
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(bind_raw(path)?) };
    listener.set_nonblocking(true)?;
    UnixListener::from_std(listener)
}

/// 建 socket 并绑定、监听，返回描述符。任何一步出错都先收尾再返回：描述符关掉，绑定建出的 socket 文件删掉。
///
/// 顺序是建 socket → 设 close-on-exec → 绑定 → 改权限 → 开始监听。不能用 `std::net::UnixListener::bind`：
/// 它一返回别人就能连，改权限就晚了；这里先改权限再监听，监听之前谁也连不上（实测 ECONNREFUSED）。
///
/// 权限改的是路径，不是描述符。macOS 上对 socket 描述符调 `fchmod` 一律 EINVAL，绑定前后都一样，
/// 绑定建出的文件是 0777 去掉 umask（常见 755）；按路径 `chmod` 在 macOS 与 Linux 上都行。
unsafe fn bind_raw(path: &Path) -> io::Result<RawFd> {
    let fd: RawFd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // 绑定成功过，这个位置上的文件就是我们建出来的
    let mut created = false;
    let bound = unix_addr(path).and_then(|(addr, length)| {
        // 子进程不该继承监听 socket：worker 与 holder 是 exec 出来的，close-on-exec 随之生效
        if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::bind(fd, &addr as *const libc::sockaddr_un as *const libc::sockaddr, length) != 0 {
            return Err(io::Error::last_os_error());
        }
        created = true;
        Ok(())
    });
    let ready = bound.and_then(|()| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(SOCKET_MODE))?;
        if libc::listen(fd, BACKLOG) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    });
    if let Err(error) = ready {
        libc::close(fd);
        // 没走到监听就删掉它，不留一个没人管的 socket。
        // 绑定就没成功（地址已被占用、路径不合法）：那里的东西不是我们的，不动
        if created {
            let _ = std::fs::remove_file(path);
        }
        return Err(error);
    }
    Ok(fd)
}

/// socket 路径 → 绑定用的地址与长度。长度按 `sun_path` 的起始位置 + 1 + 路径字节数算，和标准库一致。
fn unix_addr(path: &Path) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    let bytes = path.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 sockaddr_un 的合法初值
    let capacity = addr.sun_path.len();
    if bytes.contains(&0) || bytes.len() >= capacity {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("socket 路径不合法或过长（最多 {} 字节）：{}", capacity - 1, path.display()),
        ));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    // SAFETY: bytes 是合法的字节切片，长度已经确认放得进 sun_path。
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr.sun_path.as_mut_ptr().cast(), bytes.len()) };
    let length = std::mem::offset_of!(libc::sockaddr_un, sun_path) + 1 + bytes.len();
    // macOS 从结构体自己的 sun_len 读长度；Linux 没有这个字段
    #[cfg(target_os = "macos")]
    {
        addr.sun_len = length as u8;
    }
    Ok((addr, length as libc::socklen_t))
}

/// 丢弃时删掉 socket 文件。
struct SocketFile(Option<PathBuf>);

impl Drop for SocketFile {
    fn drop(&mut self) {
        let Some(path) = &self.0 else { return };
        if let Err(e) = std::fs::remove_file(path) {
            eprintln!("resguard: 删除 socket 文件失败，{}：{e}", path.display());
        }
    }
}

/// 绑定 HTTP 的监听地址。要在运行时里调用（`TcpListener::from_std` 的要求）。
fn bind_http(listen: &str) -> io::Result<TcpListener> {
    let listener = std::net::TcpListener::bind(listen)?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

/// 按「应有状态」启停 HTTP，直到 `wanted` 的发送端被丢弃（守护进程退出）。
///
/// - 变成开：绑定并开始服务，回报「开始监听」。绑定失败（多半是端口被占用）只报一次，之后每隔 `retry` 再试；
///   试成功之前面板上显示的是「开着，但没在监听」。
/// - 变成关：服务随即停止（进行中的请求断开），回报「已停止」。
pub async fn supervise_http(mut wanted: watch::Receiver<bool>, listen: &str, router: Router, shared: Arc<DaemonShared>, retry: Duration) {
    let mut failure_reported = false;
    loop {
        if !*wanted.borrow_and_update() {
            if wanted.changed().await.is_err() {
                return;
            }
            continue;
        }
        match bind_http(listen) {
            Ok(listener) => {
                failure_reported = false;
                shared.lock().report_listening(true, now_ms());
                tokio::select! {
                    changed = wanted.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    served = axum::serve(listener, router.clone()) => {
                        // 走到这里说明监听器出了致命错误（一般的 accept 错误 axum 自己重试）
                        let reason = match served {
                            Ok(()) => "监听器关闭".to_owned(),
                            Err(error) => error.to_string(),
                        };
                        shared.lock().report_http_failure(&format!("HTTP 服务意外停止：{reason}"), now_ms());
                        tokio::time::sleep(retry).await;
                    }
                }
                shared.lock().report_listening(false, now_ms());
            }
            Err(error) => {
                if !failure_reported {
                    failure_reported = true;
                    shared.lock().report_http_failure(&error.to_string(), now_ms());
                }
                tokio::select! {
                    changed = wanted.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    _ = tokio::time::sleep(retry) => {}
                }
            }
        }
    }
}
```

> 勘误（总览 E-46）：**`bind_raw` 是生产代码的改动。** 计划的顺序是「建 socket → close-on-exec → 改权限 → `bind` → `listen`」，macOS 上走不通：对 socket 描述符调 `fchmod` 一律 EINVAL，绑定前后都一样，`serve_unix` 必然返回 Invalid argument，守护进程起不来；按计划顺序绑定建出的文件是 755。改成「建 socket → close-on-exec → `bind` → 按路径 `chmod 0600` → `listen`」。保证不变：监听之前 `connect` 是 ECONNREFUSED，权限收紧之后才开始监听；`SOCKET_MODE` 相应从 `libc::mode_t` 改为 `u32`。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard daemon::serve`

预期：`5 passed`，单个耗时几十毫秒到一秒（占用端口的那个要等 100 毫秒的重试）。

> 勘误（总览 E-46）：多了上面那个测试，这一步是 `5 passed`。

哪个失败先看：

- `the_unix_socket_*` 报路径过长：macOS 的 `sun_path` 只有 104 字节，`tempfile` 的目录在 `/var/folders/…` 下；看一下 `TMPDIR` 是不是异常地长。
- `http_follows_the_switch_*` 报「3 秒内条件未满足」：多半是 `from_std` 那一行 panic 了（监听器不是非阻塞，或不在运行时里）。后台线程的 panic 不会被测试捕获，只会表现为端口一直连不上。

- [ ] **Step 5：提交**

```bash
git add Cargo.lock crates/resguard/Cargo.toml crates/resguard/src
git commit -m "feat: Unix socket 与可开关的 HTTP 监听"
```

> 勘误（总览 E-47）：加了 `axum` 依赖，`Cargo.toml` 与 `Cargo.lock` 一并提交。

## Task 33：`resguard daemon`——启动、单实例与退出

**Files:**
- Create: `crates/resguard/src/cli.rs`、`crates/resguard/src/daemon/config_file.rs`、`crates/resguard/src/daemon/launch.rs`
- Create: `crates/resguard/tests/support/mod.rs`、`crates/resguard/tests/daemon.rs`
- Modify: `crates/resguard/src/main.rs`（换成经 `cli.rs` 的分派）、`crates/resguard/src/lib.rs`（加 `pub mod cli;`）
- Modify: `crates/resguard/src/daemon/mod.rs`（加 `pub mod config_file;`、`pub mod launch;`）
- Modify: `crates/resguard/tests/cli.rs`（加一个帮助输出的测试）

> 到这里各块都有了，本任务把它们接成真的守护进程：读配置 → 拿单实例锁（Task 26）→ 每秒一拍（Task 30）→ Unix socket 常驻、HTTP 可开关（Task 32）→ SIGTERM / SIGINT 退出（架构说明 §5）。配置重载（SIGHUP 与文件监听）是下一个任务。
>
> **L5 落在这里**：守护进程就是 `resguard daemon`，没有 `--daemon` 开关（总览 D-15）。常驻交给 systemd 服务单元（以 root 运行的系统单元，子计划 5 Task 44，总览 D-19）；没有 systemd 的环境用 `nohup`、`tmux` 一类工具。
>
> **配置文件在哪（总览 D-16）**：`--config PATH` 指定的文件最优先；不给就依次找 `$XDG_CONFIG_HOME/resguard/config.toml`、`~/.config/resguard/config.toml`、`/etc/resguard/config.toml`；都没有就用默认值。排在前面的文件存在但读不了或不合法时直接报错退出——悄悄换成别的配置比启动失败更糟。
>
> **运行时修改写回哪个文件（总览 §4）**：启动时读到哪个文件就写哪个——`--config` 指定的，或按查找顺序找到的，都一样，所以重启之后读得到。启动时哪里都没有配置文件的，第一次写回时新建一个：系统实例（以 root 运行）在 `/etc/resguard/config.toml`，用户实例在自己配置目录里的那个（`$XDG_CONFIG_HOME/resguard/config.toml`，没设就是 `~/.config/resguard/config.toml`）。两个环境变量都没有时没有地方可写，运行时修改只在内存里生效（Task 24 的 `WriteError::Nowhere`）。
>
> 集成测试拉起的是真的二进制：真的采集器、真的 worker 子进程。运行时目录、配置、库文件都放进临时目录，HTTP 关着——不碰机器上真实的 `~/.config`、`~/.local/share`，也不占 7788。

- [ ] **Step 1：写失败测试**——五处。

(1) `crates/resguard/tests/cli.rs` 末尾追加：

```rust
#[test]
fn help_lists_the_daemon_and_hides_internal_switches() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard")).arg("--help").output().expect("启动 resguard");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("daemon"), "{text}");
    assert!(!text.contains("worker"), "内部子命令不在帮助里：{text}");
    assert!(!text.contains("--daemon"), "L5：守护进程是子命令，没有 --daemon 开关：{text}");
}
```

(2) `daemon/mod.rs` 追加 `pub mod config_file;`。（`pub mod launch;` 与 `crates/resguard/src/lib.rs` 的 `pub mod cli;` 挪到 Step 3 建了文件之后再加，见下方勘误。）

> 勘误（总览 E-50）：`launch.rs`、`cli.rs` 要到 Step 3 才建，两行声明现在加的话整个 crate 以 E0583 编译不过，Step 2 预期的 `cannot find function resolve` 根本到不了。

(3) `daemon/config_file.rs` 只写下面的测试模块。三个环境变量都指进临时目录，不碰机器上真实的配置。共五个测试：前四个找文件，最后一个定写回的目标（总览 §4）：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use resguard_core::config;

    const VALID: &str = "[control]\ntarget_cpu = 30\n";

    /// `home` 与系统级配置都落在临时目录里，`$XDG_CONFIG_HOME` 没设。
    fn env_in(root: &Path) -> Env {
        Env {
            xdg_config_home: None,
            home: Some(root.join("home").into_os_string()),
            system_config: root.join("etc/resguard/config.toml"),
        }
    }

    /// 用户目录里的那份：`~/.config/resguard/config.toml`。
    fn home_config(env: &Env) -> PathBuf {
        PathBuf::from(env.home.as_deref().unwrap()).join(".config").join(USER_CONFIG)
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn path_of(source: &Result<Source, Unusable>) -> PathBuf {
        match source {
            Ok(Source::File { path, .. }) => path.clone(),
            other => panic!("应找到一个配置文件，实际 {other:?}"),
        }
    }

    #[test]
    fn an_explicit_path_wins_and_has_to_exist() {
        let dir = tempfile::tempdir().unwrap();
        let env = env_in(dir.path());
        let explicit = dir.path().join("mine.toml");
        write(&explicit, VALID);
        assert_eq!(
            resolve(Some(&explicit), &env),
            Ok(Source::File { path: explicit.clone(), bytes: VALID.as_bytes().to_vec(), config: config::parse(VALID).unwrap() })
        );
        // 指定的路径不存在：报错，不悄悄退回默认位置
        let missing = dir.path().join("nope.toml");
        let error = resolve(Some(&missing), &env).unwrap_err();
        assert_eq!(error.path, missing);
        assert!(error.error.message.contains("没有这个文件"), "{}", error.error.message);
    }

    #[test]
    fn xdg_config_home_beats_home_and_home_beats_the_system_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = env_in(dir.path());
        let home = home_config(&env);
        let xdg = dir.path().join("xdg");
        write(&env.system_config, "[control]\ntarget_cpu = 10\n");
        // 只有系统级文件：用它
        assert_eq!(path_of(&resolve(None, &env)), env.system_config);
        write(&home, "[control]\ntarget_cpu = 20\n");
        assert_eq!(path_of(&resolve(None, &env)), home);
        write(&xdg.join(USER_CONFIG), "[control]\ntarget_cpu = 40\n");
        env.xdg_config_home = Some(xdg.clone().into_os_string());
        assert_eq!(path_of(&resolve(None, &env)), xdg.join(USER_CONFIG));
        // `$XDG_CONFIG_HOME` 设了但是空的：按没设处理
        env.xdg_config_home = Some(Default::default());
        assert_eq!(path_of(&resolve(None, &env)), home);
    }

    #[test]
    fn defaults_apply_only_when_no_candidate_exists() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(resolve(None, &env_in(dir.path())), Ok(Source::Defaults));
    }

    #[test]
    fn a_broken_file_stops_the_search_instead_of_falling_through() {
        let dir = tempfile::tempdir().unwrap();
        let env = env_in(dir.path());
        write(&env.system_config, VALID);
        let home = home_config(&env);
        write(&home, "[control]\ntarget_cpu = 150\n");
        // 用户目录里的文件不合法：报它的错，不去用系统级那份
        let error = resolve(None, &env).unwrap_err();
        assert_eq!((error.path, error.error.field), (home, "control.target_cpu".to_owned()));
    }

    #[test]
    fn a_system_instance_writes_to_the_system_file_and_a_user_instance_to_their_own_directory() {
        let dir = tempfile::tempdir().unwrap();
        let env = env_in(dir.path());
        // 用户实例：写 ~/.config/resguard/config.toml，不去动系统级的那份
        assert_eq!(write_target(&env, false), Some(home_config(&env)));
        // 系统实例（以 root 运行）：写系统级的那份
        assert_eq!(write_target(&env, true), Some(PathBuf::from(SYSTEM_CONFIG)));
        let env = Env { xdg_config_home: Some(dir.path().join("xdg").into_os_string()), ..env };
        assert_eq!(write_target(&env, false), Some(dir.path().join("xdg").join(USER_CONFIG)));
        // 既没有 $XDG_CONFIG_HOME 也没有 HOME：没有地方可写
        let env = Env { xdg_config_home: None, home: None, ..env };
        assert_eq!(write_target(&env, false), None);
    }
}
```

(4) `crates/resguard/tests/support/mod.rs`——集成测试共用的脚手架（下一个任务也用）：

```rust
//! 集成测试共用的脚手架：拉起一个真的 `resguard daemon`，经 Unix socket 与它对话。
//! 运行时目录、配置、库文件、stderr 日志都在一个临时目录里，不碰机器上真实的那些，也不占默认的 7788 端口。

// 每个测试文件只用到这里的一部分。
#![allow(dead_code)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use resguard::client::{Client, ClientError};
use resguard_api::proto::StatusResponse;

/// 控制与内存维持都关掉：守护进程只采样，最省机器。不需要负载子进程的测试用它。
pub const QUIET: &str = "[control]\nenabled = false\n[memory]\nenabled = false\n";
/// 真的拉起一个 worker：目标 90%、上限 1 个。除非机器本来就快满载，否则第一个成功采样之后就有 worker。
pub const ONE_WORKER: &str = "[control]\ntarget_cpu = 90.0\nmax_workers = 1\n[memory]\nenabled = false\n";

/// 一个在跑的守护进程，连同它的临时目录。字段顺序有意如此：先结束进程，再清目录。
pub struct Daemon {
    /// `Child::try_wait` 要 `&mut`，而探测闭包借走的是整个 `&self`：包一层，`&self` 的方法里也查得到子进程状态。
    child: RefCell<Child>,
    pub root: PathBuf,
    pub config_path: PathBuf,
    pub socket: PathBuf,
    stderr: PathBuf,
    _dir: tempfile::TempDir,
}

impl Daemon {
    /// 用 `sections` 起一个守护进程，等它拿出第一个成功采样。
    /// 库文件与 HTTP 开关由这里统一给出（HTTP 关着），`sections` 接在后面。
    pub fn start(sections: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let text = format!("[store]\npath = \"{}\"\n[api]\nhttp_enabled = false\n{}", dir.path().join("history.db").display(), sections);
        std::fs::write(dir.path().join("config.toml"), text).unwrap();
        let stderr = dir.path().join("stderr.log");
        let child = spawn(&dir.path().join("config.toml"), dir.path(), Stdio::from(std::fs::File::create(&stderr).unwrap()));
        let daemon = Self {
            child: RefCell::new(child),
            root: dir.path().to_path_buf(),
            config_path: dir.path().join("config.toml"),
            socket: dir.path().join("resguard.sock"),
            stderr,
            _dir: dir,
        };
        daemon.wait_for(|status| status.snapshot.is_some(), "拿出第一个成功采样");
        daemon
    }

    /// 连上它的 socket。
    pub fn client(&self) -> Result<Client, ClientError> {
        Client::connect_any(std::slice::from_ref(&self.socket))
    }

    /// 最新的状态；连不上（还没起好，或已经退出）是 `None`。
    pub fn status(&self) -> Option<StatusResponse> {
        self.client().ok()?.status().ok()
    }

    /// 反复查 `/api/status`，直到 `accept` 认可；最多 10 秒。
    pub fn wait_for(&self, accept: impl Fn(&StatusResponse) -> bool, what: &str) -> StatusResponse {
        self.poll(what, || self.status().filter(|status| accept(status)))
    }

    /// 每 50 毫秒问一次，直到 `probe` 返回 `Some`；最多 10 秒。
    /// 子进程退出就立刻带着退出状态与 stderr 失败，不等 10 秒；到时仍没成，也带着 stderr 失败。
    pub fn poll<T>(&self, what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(value) = probe() {
                return value;
            }
            if let Some(status) = self.child.borrow_mut().try_wait().expect("查询子进程状态")
            {
                panic!(
                    "没能{what}：子进程已退出（{status}）。stderr：\n{}",
                    self.stderr_text()
                );
            }
            assert!(
                Instant::now() < deadline,
                "10 秒内没能{what}。stderr：\n{}",
                self.stderr_text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 发信号，等它退出，返回 (退出码, 从发信号到退出的用时)。
    pub fn signal(&mut self, signal: libc::c_int) -> (Option<i32>, Duration) {
        let started = Instant::now();
        self.send(signal);
        (self.wait_exit(), started.elapsed())
    }

    /// 发 SIGHUP，不等它退出。
    pub fn hang_up(&self) {
        self.send(libc::SIGHUP);
    }

    /// 让它退出（SIGTERM），再用同一份配置与运行时目录拉起一个新的，返回旧进程的退出码。
    /// 新进程的 stderr 接在同一个文件后面。
    pub fn restart(&mut self) -> Option<i32> {
        let (code, _) = self.signal(libc::SIGTERM);
        let stderr = std::fs::OpenOptions::new().append(true).open(&self.stderr).unwrap();
        *self.child.borrow_mut() = spawn(&self.config_path, &self.root, Stdio::from(stderr));
        code
    }

    /// 它的 stderr（写进了一个文件）。
    pub fn stderr_text(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap_or_default()
    }

    fn send(&self, signal: libc::c_int) {
        // SAFETY: pid 是本测试拉起的子进程；信号由调用方指定。
        assert_eq!(unsafe { libc::kill(self.child.borrow().id() as libc::pid_t, signal) }, 0, "发信号失败：{}", std::io::Error::last_os_error());
    }

    /// 等它退出（最多 10 秒），返回退出码。到时不退就强杀并失败。
    fn wait_exit(&mut self) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = self.child.borrow_mut().try_wait().expect("查询子进程状态") {
                break status;
            }
            if Instant::now() >= deadline {
                let stderr = self.stderr_text();
                ensure_dead(&mut self.child.borrow_mut());
                panic!("10 秒内没有退出。stderr：\n{stderr}");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        status.code()
    }
}

impl Drop for Daemon {
    /// 测试失败时不留下还在跑的守护进程。
    fn drop(&mut self) {
        ensure_dead(&mut self.child.borrow_mut());
    }
}

/// 结束子进程（如果它还活着）。
pub fn ensure_dead(child: &mut Child) {
    if child.try_wait().expect("查询子进程状态").is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// `resguard daemon --config PATH`，运行时目录是 `runtime_dir`。
pub fn spawn(config_path: &Path, runtime_dir: &Path, stderr: Stdio) -> Child {
    Command::new(env!("CARGO_BIN_EXE_resguard"))
        .args(["daemon", "--config"])
        .arg(config_path)
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .expect("拉起 resguard daemon")
}
```

> 勘误（2026-12-16，总览 E-51、E-56）：E-51，`child: Child` 加 `poll(&self)` 调 `self.child.try_wait()`，而 `try_wait` 要 `&mut`（E0596）；把 `poll` 改成 `&mut self` 又与借走 `&self` 的探测闭包冲突（E0502），`wait_for` 也跟着要 `&mut`，Task 34 的测试全是 `daemon.wait_for(...)`。字段改成 `RefCell<Child>`，计划的方法签名一个没动；E-56，`&[self.socket.clone()]` 是多余克隆（clippy），改成 `std::slice::from_ref`。
>
> 勘误（2026-12-16，总览 E-60）：`poll` 原来只在 10 秒超时的断言里看一眼子进程状态，守护进程在等待期间退出（配置非法、崩溃、被杀）要空等满 10 秒才失败（O-2，用户裁定修）。改为每轮探测先查 `try_wait`，退出就立刻带着退出状态与 stderr 失败；超时兜底不变。

(5) `crates/resguard/tests/daemon.rs`：

```rust
//! 真正的 `resguard daemon`（规格 §8：daemon 用真实进程测）：启动、经 Unix socket 对话、单实例、退出。

mod support;

use std::io::Read;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use resguard_api::proto::{ControlPatch, Patch};

use support::{ensure_dead, spawn, Daemon, ONE_WORKER, QUIET};

#[test]
fn the_daemon_serves_the_api_and_stops_within_two_seconds() {
    let mut daemon = Daemon::start(ONE_WORKER);
    // 真的采到了这台机器，也真的拉起了一个 worker
    let status = daemon.wait_for(|status| status.control.workers == 1, "拉起 worker");
    let snapshot = status.snapshot.as_ref().expect("已有采样");
    assert!(snapshot.mem_total > 0, "{snapshot:?}");
    assert!(!snapshot.cpu_cores.is_empty(), "{snapshot:?}");
    assert_eq!(status.control.worker_pids.len(), 1, "{status:?}");
    assert!(!status.store_degraded, "{status:?}");
    assert!(!status.http.enabled, "测试配置里 HTTP 是关的");

    // 写命令经同一个 socket 生效：写回配置文件、走一次重载，新目标随即出现在状态里
    let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(50.0)) };
    let view = daemon.client().unwrap().control(&patch).unwrap();
    assert_eq!((view.target_cpu, view.overridden), (50.0, false), "写回了文件：内存与文件一致");
    assert_eq!(daemon.wait_for(|status| status.control.target_cpu == 50.0, "应用新目标").control.target_cpu, 50.0);

    // 历史与事件写进了库，又读得回来（第一个采样入库时立即提交一次）
    assert!(!daemon.client().unwrap().history(None, None).unwrap().is_empty(), "至少有一个历史点");
    let events = daemon.client().unwrap().events(None).unwrap();
    assert!(events.iter().any(|event| event.message == "ResGuard 已启动"), "{events:?}");

    // SIGTERM：worker 随之结束，落盘，退出（架构说明 §5：目标 2 秒内）
    let worker_pid = status.control.worker_pids[0];
    let (code, elapsed) = daemon.signal(libc::SIGTERM);
    assert_eq!(code, Some(0), "stderr：\n{}", daemon.stderr_text());
    assert!(elapsed < Duration::from_secs(2), "从 SIGTERM 到退出用了 {elapsed:?}。stderr：\n{}", daemon.stderr_text());
    assert!(!daemon.socket.exists(), "退出时删掉 socket 文件（总览 D-17）");
    assert!(daemon.root.join("history.db").exists(), "库文件留在临时目录里");
    // SAFETY: 信号 0 只做存在性检查，不发任何信号。
    assert_ne!(unsafe { libc::kill(worker_pid as libc::pid_t, 0) }, 0, "worker 已随守护进程结束");
}

#[test]
fn a_runtime_change_is_written_to_the_config_file_and_outlives_a_restart() {
    let mut daemon = Daemon::start(QUIET);
    let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(45.0)) };
    let view = daemon.client().unwrap().control(&patch).unwrap();
    assert_eq!((view.target_cpu, view.overridden), (45.0, false), "写回了文件：内存与文件一致");
    // 配置文件里是新值，原有的部分原样保留
    let text = std::fs::read_to_string(&daemon.config_path).unwrap();
    assert!(text.contains("target_cpu = 45.0"), "配置文件里是新值：{text}");
    assert!(text.contains("http_enabled = false") && text.contains("[memory]"), "其余部分原样保留：{text}");
    // 重启之后还在：运行时修改不是只在内存里的
    assert_eq!(daemon.restart(), Some(0), "stderr：\n{}", daemon.stderr_text());
    let status = daemon.wait_for(|status| status.snapshot.is_some(), "重启后拿出第一个成功采样");
    assert_eq!(status.control.target_cpu, 45.0, "{status:?}");
    assert!(!status.control.overridden, "{status:?}");
}

#[test]
fn a_second_instance_in_the_same_runtime_dir_refuses_to_start() {
    let daemon = Daemon::start(QUIET);
    let stderr = failed_start(&daemon.config_path, &daemon.root);
    assert!(stderr.contains("已有 ResGuard 实例"), "{stderr}");
    // 先来的那个不受影响
    assert!(daemon.status().unwrap().snapshot.is_some());
}

#[test]
fn a_bad_config_stops_startup_and_names_the_offending_field() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    std::fs::write(&config_path, "[control]\ntarget_cpu = 150\n").unwrap();
    let stderr = failed_start(&config_path, dir.path());
    assert!(stderr.contains("control.target_cpu") && stderr.contains("150"), "{stderr}");
    assert!(!dir.path().join("resguard.sock").exists(), "没走到绑定 socket 那一步");
}

#[test]
fn a_missing_config_path_is_an_error_not_a_silent_default() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("nope.toml");
    let stderr = failed_start(&config_path, dir.path());
    assert!(stderr.contains("nope.toml"), "{stderr}");
}

/// 注定起不来的守护进程：不论测试怎么失败，退出前都结束它。
struct Doomed(Child);

impl Drop for Doomed {
    fn drop(&mut self) {
        ensure_dead(&mut self.0);
    }
}

/// 跑一次注定起不来的 `resguard daemon --config PATH`：等它退出，确认退出码是 1，返回它的 stderr。
/// 它要是不退出（不该启动的却启动了），10 秒后失败。
fn failed_start(config_path: &Path, runtime_dir: &Path) -> String {
    let mut doomed = Doomed(spawn(config_path, runtime_dir, Stdio::piped()));
    let child = &mut doomed.0;
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("查询子进程状态") {
            break status;
        }
        assert!(Instant::now() < deadline, "resguard daemon 没有因为启动失败而退出");
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut stderr = String::new();
    child.stderr.take().expect("stderr 已接通").read_to_string(&mut stderr).unwrap();
    assert_eq!(status.code(), Some(1), "启动失败的退出码是 1。stderr：\n{stderr}");
    stderr
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard`

预期：构建失败，`daemon/config_file.rs` 的测试里 `cannot find function resolve`、`cannot find type Env`（`Source`、`Unusable`、`write_target` 同样找不到）。构建通过之后，`tests/daemon.rs` 的 5 个与 `tests/cli.rs` 新加的那个仍然全部 `FAILED`：`daemon` 还不是子命令，二进制以退出码 2 拒绝。

- [ ] **Step 3：最小实现**——六个文件。

`crates/resguard/src/cli.rs`：

```rust
//! 命令行（README「命令」一节）：子命令在这里定义，`main.rs` 只负责分派。

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::daemon::worker_main::WorkerRole;

#[derive(Parser)]
#[command(name = "resguard", version, about = "把 CPU 与内存利用率维持在设定水平线的轻量守护进程")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// 守护进程，前台运行（常驻交给 systemd）
    Daemon {
        /// 配置文件路径。不给则依次找 ~/.config/resguard/config.toml、/etc/resguard/config.toml，都没有就用默认值
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
    },
    /// 内部使用：守护进程把自己再拉起来一次，扮演 CPU worker 或内存 holder
    #[command(hide = true)]
    Worker {
        #[arg(long, value_enum)]
        role: WorkerRole,
        /// holder 的块尺寸（字节）
        #[arg(long)]
        block_size: Option<usize>,
        /// 父进程 pid（macOS 上子进程用它监听父进程退出）
        #[arg(long)]
        parent: Option<u32>,
    },
}
```

`crates/resguard/src/main.rs` 整体替换为：

```rust
use std::process::ExitCode;

use clap::Parser;
use resguard::cli::{Cli, Command};
use resguard::daemon::{launch, worker_main};

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Daemon { config } => launch::daemon(config),
        Command::Worker { role, block_size, parent } => ExitCode::from(worker_main::run(role, block_size, parent) as u8),
    }
}
```

`daemon/config_file.rs` 在测试模块上方写入：

```rust
//! 配置文件在哪（README「配置」一节）：`--config` 指定的文件最优先；否则依次找用户目录与系统目录，都没有就用默认值。

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use resguard_core::config::{self, Config, ConfigError};

/// 系统级配置文件（README：`/etc/resguard/config.toml`）。
pub const SYSTEM_CONFIG: &str = "/etc/resguard/config.toml";
/// 用户配置目录下的相对位置。
const USER_CONFIG: &str = "resguard/config.toml";

/// 找配置文件要看的几个环境变量。测试里指进临时目录，不碰机器上真实的 `~/.config` 与 `/etc`。
pub struct Env {
    pub xdg_config_home: Option<OsString>,
    pub home: Option<OsString>,
    pub system_config: PathBuf,
}

impl Env {
    pub fn from_env() -> Self {
        Self {
            // 设了但是空的，按没设处理
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()),
            home: std::env::var_os("HOME"),
            system_config: PathBuf::from(SYSTEM_CONFIG),
        }
    }
}

/// 找到了配置文件，但它读不了或不合法。
#[derive(Debug, Clone, PartialEq)]
pub struct Unusable {
    pub path: PathBuf,
    pub error: ConfigError,
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "配置文件 {} 不可用：{}", self.path.display(), self.error)
    }
}

/// 配置文件的来源。
#[derive(Debug, PartialEq)]
pub enum Source {
    /// 找到的文件、它的原文与解析结果。原文留给重载去重（L3）：之后内容没变就不算一次重载。
    File {
        path: PathBuf,
        bytes: Vec<u8>,
        config: Config,
    },
    /// 哪里都没有配置文件：全部取默认值。
    Defaults,
}

/// 依次找：`--config` → `$XDG_CONFIG_HOME/resguard/config.toml` → `~/.config/resguard/config.toml` → `/etc/resguard/config.toml`。
///
/// 排在前面的文件存在但读不了或不合法时直接报错，不往后找：悄悄换成别的配置比启动失败更糟。
pub fn resolve(explicit: Option<&Path>, env: &Env) -> Result<Source, Unusable> {
    let candidates: Vec<PathBuf> = match explicit {
        Some(path) => vec![path.to_path_buf()],
        None => user_config(env).into_iter().chain(std::iter::once(env.system_config.clone())).collect(),
    };
    for path in candidates {
        match std::fs::read(&path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                return match config::parse(&text) {
                    Ok(config) => Ok(Source::File { path, bytes, config }),
                    Err(error) => Err(Unusable { path, error }),
                };
            }
            // 没有这个文件：看下一个位置；全部落空则用默认值
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let error = ConfigError { field: String::new(), message: format!("读取配置失败：{e}") };
                return Err(Unusable { path, error });
            }
        }
    }
    match explicit {
        // `--config` 指定的路径必须有：不存在是错误，不悄悄退回默认位置
        Some(path) => Err(Unusable {
            path: path.to_path_buf(),
            error: ConfigError { field: String::new(), message: "读取配置失败：没有这个文件".into() },
        }),
        None => Ok(Source::Defaults),
    }
}

/// 用户配置的位置：`$XDG_CONFIG_HOME/resguard/config.toml`；没设就是 `~/.config/resguard/config.toml`。
/// 两个环境变量都没有时没有用户级的位置，只剩系统级的那一个。
fn user_config(env: &Env) -> Option<PathBuf> {
    // 设了但是空的，按没设处理。判断放在这里而不只放在 `Env::from_env`：手工构造的 `Env` 也要守这条
    let dir = match env.xdg_config_home.as_deref().filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => env.home.as_ref().map(|home| PathBuf::from(home).join(".config"))?,
    };
    Some(dir.join(USER_CONFIG))
}

/// 运行时修改写回到哪个文件（总览 §4）。启动时读到了配置文件的，写回的就是那个文件，不用到这里来；
/// 这里定的是启动时哪里都没有配置文件时、第一次写回新建在哪：
///
/// - 系统实例（以 root 运行，总览 D-19）：系统级位置。
/// - 用户实例：自己配置目录里的位置，不去动 `/etc`。既没有 `$XDG_CONFIG_HOME` 也没有 `HOME` 时没有地方可写，
///   返回 `None`：运行时修改只在内存里生效（Task 24 的 `WriteError::Nowhere`）。
pub fn write_target(env: &Env, system: bool) -> Option<PathBuf> {
    if system {
        return Some(PathBuf::from(SYSTEM_CONFIG));
    }
    user_config(env)
}
```

> 勘误（2026-12-16，总览 E-52、E-53）：E-52，`resolve` 里 `map` 与 `map_err` 两个闭包都移动 `path`（E0382），改成 `match`，三种结果不变；E-53，计划自己的实现与测试打架——测试 `xdg_config_home_beats_home_and_home_beats_the_system_file` 的末段要求「`$XDG_CONFIG_HOME` 设了但是空的按没设处理」，`user_config` 加上空值判断。生产行为不变：`Env::from_env` 本来就把空值滤掉了，受影响的只有手工构造的 `Env`。

`daemon/launch.rs`：

```rust
//! `resguard daemon` 的装配（架构说明 §5）：读配置 → 拿单实例锁 → 每秒一拍，直到 SIGTERM / SIGINT。
//!
//! 这里只做接线。规则都在各自的模块里：控制与存储在 `DaemonCore`，监听在 `serve`，单实例在 `lock`，配置文件在 `config_file`。

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tokio::signal::unix::{Signal, SignalKind, signal};

use resguard_api::{proto::Backend, router::api_router};
use resguard_core::{collector, config, time::now_ms};

use super::{
    config_file::{self, Source, Unusable},
    core::{DaemonCore, Event, Parts},
    lock::{self, InstanceLock, LockError},
    serve,
    shared::DaemonShared,
};

/// 启动失败、或服务意外中断时的退出码。systemd 看到非零退出码就按 `Restart=` 重启。
pub const EXIT_FAILURE: u8 = 1;
/// 一拍多久（架构说明 §5：每秒一拍）。
const TICK: Duration = Duration::from_secs(1);
/// HTTP 起不来时多久试一次。
const HTTP_RETRY: Duration = Duration::from_secs(10);

/// `resguard daemon [--config PATH]`。
pub fn daemon(config_path: Option<PathBuf>) -> ExitCode {
    let started = match start(config_path.as_deref(), &config_file::Env::from_env()) {
        Ok(ready) => ready,
        Err(error) => return failed(error),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => return failed(format!("建不了 tokio 运行时：{error}")),
    };
    runtime.block_on(serve_until_signal(started))
}

fn failed(error: impl fmt::Display) -> ExitCode {
    eprintln!("resguard: 无法启动：{error}");
    ExitCode::from(EXIT_FAILURE)
}

/// 服务开始之前准备好的一切。
struct Ready {
    shared: Arc<DaemonShared>,
    /// socket 路径。绑定放在 `serve_unix` 里：tokio 的监听器只能在运行时里建。
    socket: PathBuf,
    /// HTTP 的监听地址。配置重载不会改它（`api.http_listen` 要重启才生效）。
    listen: String,
    /// 启动时的事件，服务开始后第一个打到 stderr。
    events: Vec<Event>,
    /// 一直持有到进程结束：丢弃即放开单实例锁。
    _lock: InstanceLock,
}

/// 启动阶段的错误。都发生在服务开始之前：带着原因退出。
#[derive(Debug)]
enum StartError {
    /// 找到了配置文件，但它读不了或不合法。
    Config(Unusable),
    /// `store.path` 以 `~` 开头，但环境里没有 `HOME`。
    NoHome,
    Lock(LockError),
    Io(String),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::Config(unusable) => write!(f, "{unusable}"),
            StartError::NoHome => write!(f, "store.path 以 ~ 开头，但环境里没有 HOME"),
            StartError::Lock(error) => write!(f, "{error}"),
            StartError::Io(message) => write!(f, "{message}"),
        }
    }
}

fn start(config_path: Option<&Path>, env: &config_file::Env) -> Result<Ready, StartError> {
    let (config, write_to, initial) = match config_file::resolve(config_path, env).map_err(StartError::Config)? {
        // 写回的就是启动时读的这个文件：符号链接也算它（Task 24 写的时候跟到真正的文件）
        Source::File { path, bytes, config } => (config, Some(path), Some(bytes)),
        Source::Defaults => {
            eprintln!("resguard: 没有找到配置文件，全部使用默认值（文件放在哪里见 README「配置」一节）");
            (config::Config::default(), config_file::write_target(env, is_root()), None)
        }
    };
    // 先拿锁，再做别的（定案 M3）：同一目录已有实例时不留下任何痕迹
    let runtime_dir = paths::runtime_dir(std::env::var_os("XDG_RUNTIME_DIR").as_deref());
    let instance = lock::acquire(&runtime_dir).map_err(StartError::Lock)?;
    let store_path = config::expand_path(&config.store.path, env.home.as_deref()).ok_or(StartError::NoHome)?;
    let program = std::env::current_exe().map_err(|error| StartError::Io(format!("找不到自己的可执行文件路径：{error}")))?;
    let listen = config.api.http_listen.clone();
    let (mut core, events) = DaemonCore::new(Parts {
        collector: collector::platform(),
        program,
        config,
        config_path: write_to,
        store_path,
        now_ms: now_ms(),
    });
    if let Some(bytes) = &initial {
        core.prime_reload(bytes);
    }
    let socket = instance.socket_path().to_path_buf();
    let shared = DaemonShared::new(core).into_shared();
    warn_foreign_instances(&socket);
    Ok(Ready { shared, socket, listen, events, _lock: instance })
}

/// 以 root 运行的是系统实例（总览 D-19）：没有配置文件时，运行时修改写到系统级位置。
fn is_root() -> bool {
    // SAFETY: geteuid 只读进程自己的有效用户号，不碰内存，哪儿都能调。
    let euid = unsafe { libc::geteuid() };
    euid == 0
}

/// 别的运行时目录里还有实例在运行（定案 M3）：只告警，不拒绝启动。
/// 两个实例各按各的目标调同一台机器的 CPU，会互相拉扯。
fn warn_foreign_instances(own_socket: &Path) {
    let others = paths::foreign_instances(own_socket);
    if !others.is_empty() {
        let listed = others.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("、");
        eprintln!("resguard: 另外的运行时目录里还有 ResGuard 实例在运行（{listed}）。它们会各自调同一台机器的 CPU，建议只留一个。");
    }
}

/// 要处理的信号。`Signal` 的 `recv` 要 `&mut`，放进结构体免得在主循环里到处借用。
struct Signals {
    terminate: Signal,
    interrupt: Signal,
}

impl Signals {
    /// 只能在运行时里调用。
    fn install() -> io::Result<Self> {
        Ok(Self { terminate: signal(SignalKind::terminate())?, interrupt: signal(SignalKind::interrupt())? })
    }
}

/// 主循环：每秒一拍；HTTP 按应有状态启停；Unix socket 常驻。SIGTERM / SIGINT 到了就走退出流程。
async fn serve_until_signal(ready: Ready) -> ExitCode {
    // 只借不拆：`ready` 要整体活到函数结束，单实例锁才不会在服务中途被放开
    let Ready { shared, socket, listen, events, .. } = &ready;
    DaemonShared::print(events);
    let mut signals = match Signals::install() {
        Ok(signals) => signals,
        Err(error) => return failed(format!("注册不了信号处理：{error}")),
    };
    let backend: Arc<dyn Backend> = shared.clone();
    let router = api_router(backend);
    let unix = serve::serve_unix(socket, router.clone());
    tokio::pin!(unix);
    let http = serve::supervise_http(shared.http_wanted(), listen, router, Arc::clone(shared), HTTP_RETRY);
    tokio::pin!(http);
    let mut ticker = tokio::time::interval(TICK);
    // 一拍要是拖过了一秒，下一拍顺延，不追着补拍
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let failure = loop {
        tokio::select! {
            _ = ticker.tick() => {
                let events = shared.tick(now_ms());
                DaemonShared::print(&events);
            }
            _ = signals.terminate.recv() => break None,
            _ = signals.interrupt.recv() => break None,
            // 两个服务自己返回都是意外的（一般的 accept 错误 axum 自己重试）。
            // 没有它们守护进程就失控了：退出，交给 systemd 重启
            served = &mut unix => break Some(format!("Unix socket 服务意外停止：{}", stopped(served))),
            _ = &mut http => break Some("HTTP 启停循环意外结束".to_owned()),
        }
    };

    // 退出流程（架构说明 §5）：结束全部子进程 → 落盘，目标 2 秒内。
    // 函数返回时两个服务的 Future 被丢弃，socket 文件随之删除；最后才放开单实例锁。
    let events = shared.shutdown(now_ms());
    DaemonShared::print(&events);
    match failure {
        None => ExitCode::SUCCESS,
        Some(reason) => {
            eprintln!("resguard: {reason}");
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

fn stopped(served: io::Result<()>) -> String {
    match served {
        Ok(()) => "监听器关闭".to_owned(),
        Err(error) => error.to_string(),
    }
}
```

> 勘误（2026-12-16，总览 E-45、E-49、E-54、E-55）：E-45，`api_router` 从 `router` 模块导入；E-49，`resguard_core` 没有 `paths` 模块，它是本 crate 的 `daemon::paths`，从 `super` 导入；E-54，`Arc::clone(shared)` 同 E-48，改成 `shared.clone()`；E-55，函数尾表达式写成 `unsafe { … } == 0` 解析不过，先把 `euid` 绑定到局部变量。
>
> 另（总览 E-50）：Step 1(2) 挪过来的两行声明在这一步加——`daemon/mod.rs` 追加 `pub mod launch;`，`crates/resguard/src/lib.rs` 追加 `pub mod cli;`。
>
> 勘误（2026-12-16，总览 E-61）：`warn_foreign_instances` 的告警只看 `/run` 与 `/run/user/*`，本机（macOS、非 root、`/run` 不存在）触发不了，这一行没有被任何集成测试或冒烟实际执行过（O-3）；`paths` 的单测覆盖了判定本身。真机路径的覆盖暂缓到子计划 5 的 Linux 容器 e2e（用户裁定）。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard`

预期：`daemon::config_file` 为 `5 passed`，`tests/cli.rs` 为 `2 passed`，`tests/worker.rs` 为 `4 passed`，`tests/daemon.rs` 为 `5 passed`。

哪个失败先看：

- `the_daemon_serves_*` 等 10 秒后报「拿出第一个成功采样」，stderr 里有「运行时目录里已有 ResGuard 实例」：上一个测试的守护进程没退干净。每个测试各用一个临时目录，正常不会出现。
- 同一个测试报「拉起 worker」超时：先看 stderr 里有没有「拉起负载子进程失败」。没有的话，多半是这台机器本来就 CPU 满载（目标 90% 已被外部负载占住），不是代码问题。
- 两个发 `PUT` 的测试里 `overridden` 是 `true`，stderr 里有「运行时修改写回配置文件失败」：`Parts` 的 `config_path` 没有给成启动时读到的那个文件，写回没有目标。查 `start()`。
- `a_runtime_change_*` 报「配置文件里是新值」：把打印出来的文件内容与 Task 24 的写回规则对照（新键接在它所属的表的末尾）。
- 「从 SIGTERM 到退出用了 …」超过 2 秒：`shutdown` 在等某个子进程。先用 `ps` 看是哪个没退。**不要放宽 2 秒。**
- `a_second_instance_*`：`failed_start` 断言的退出码不是 1 时，把打印出来的 stderr 与 Task 26 的 `LockError` 对照。

- [ ] **Step 5：提交**

```bash
git add crates/resguard
git commit -m "feat: resguard daemon——启动、单实例与退出"
```

## Task 34：SIGHUP 与文件监听热重载配置（L3）

**Files:**
- Create: `crates/resguard/tests/daemon_reload.rs`
- Modify: `crates/resguard/src/daemon/launch.rs`（主循环接上重载）
- Modify: `crates/resguard/tests/support/mod.rs`（加 `write_config`、`wait_for_event`、`reloads`）

> 架构说明 §5：SIGHUP 热重载配置，非法配置保留旧值并记事件；规格 §6 另有文件监听。两条路都落到 `DaemonShared::reload_config`（Task 31）：内容没变不重载（`ReloadGate`），文件监听的去抖在 `config::watch`（Task 23）。
>
> 监听的是配置文件**所在的目录**（编辑器保存常是「写临时文件再改名」）。目录里任何动静都会重读一次配置文件——内容没变就被去重拦下，所以多触发没有代价。
>
> 运行时修改写回配置文件（Task 24、Task 31）也是「写临时文件再改名」，同样会惊动监听。写回之后 `DaemonCore` 已经把写进去的字节当一次重载处理过，去重记下了它，所以监听这次触发不算第二次。
>
> 启动时没有配置文件（用的默认值）的不监听：之后写了配置文件——包括运行时修改写回时新建的那个——重启才生效；重启时按查找顺序找得到它（Task 33）。

- [ ] **Step 1：写失败测试**

`tests/support/mod.rs`：导入改成 `use resguard_api::proto::{EventDto, StatusResponse};`，`impl Daemon` 里追加三个方法：

```rust
    /// 以「打补丁」的方式改配置文件：把 `patch` 里的表合并进当前文件（表内按键合并，键没提到的保留），
    /// 其余部分原样不动。脚手架统一给出的库文件路径、HTTP 开关与内存开关因此不会被整份覆写冲掉，
    /// 重载也就不会把它们送回默认值。`patch` 本身不是合法 TOML 的（有的用例就是要喂非法内容），原文写入。
    /// `via_rename` 为真时走编辑器那种「写临时文件再改名」的保存方式。
    pub fn write_config(&self, patch: &str, via_rename: bool) {
        let merged = match patch.parse::<toml_edit::DocumentMut>() {
            Ok(patch_doc) => {
                let mut doc = std::fs::read_to_string(&self.config_path)
                    .ok()
                    .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
                    .unwrap_or_default();
                for (key, item) in patch_doc.iter() {
                    let merged_into_table = item.as_table().is_some()
                        && doc
                            .get_mut(key)
                            .is_some_and(|existing| match existing.as_table_mut() {
                                Some(table) => {
                                    for (name, value) in item.as_table().unwrap().iter() {
                                        table.insert(name, value.clone());
                                    }
                                    true
                                }
                                None => false,
                            });
                    if !merged_into_table {
                        doc.insert(key, item.clone());
                    }
                }
                doc.to_string()
            }
            Err(_) => patch.to_string(),
        };
        if via_rename {
            let tmp = self.config_path.with_extension("toml.tmp");
            std::fs::write(&tmp, merged).unwrap();
            std::fs::rename(&tmp, &self.config_path).unwrap();
        } else {
            std::fs::write(&self.config_path, merged).unwrap();
        }
    }

    /// 等一条 `accept` 认可的事件出现，返回它。事件新的在前，所以先看到的是最新的那条。
    pub fn wait_for_event(&self, accept: impl Fn(&EventDto) -> bool, what: &str) -> EventDto {
        self.poll(what, || self.client().ok()?.events(None).ok()?.into_iter().find(|event| accept(event)))
    }

    /// 事件里「配置已重载」的条数。
    pub fn reloads(&self) -> usize {
        self.client().unwrap().events(None).unwrap().iter().filter(|event| event.message == "配置已重载").count()
    }
```

`crates/resguard/tests/daemon_reload.rs`：

```rust
//! 配置热重载（架构说明 §5、规格 §6、L3），对着真的守护进程：
//! SIGHUP 与文件监听为同一份内容只重载一次；内容没变不算重载；非法配置保留旧值并说明原因；
//! 运行时修改写回配置文件之后，文件监听不为它多记一次。

mod support;

use std::time::Duration;

use resguard_api::proto::{ControlPatch, Patch};

use support::Daemon;

/// 控制关着、内存维持关着，目标由参数给出：只验证配置怎么生效，不产生负载。
/// （内存维持不带就落在默认值上——开；不许被测的守护进程在测试里做内存控制。）
fn config_with_target(target: u32) -> String {
    format!("[control]\nenabled = false\ntarget_cpu = {target}\n[memory]\nenabled = false\n")
}

#[test]
fn a_change_seen_by_both_sighup_and_the_watcher_reloads_only_once() {
    let daemon = Daemon::start(&config_with_target(30));
    daemon.write_config(&config_with_target(40), false);
    daemon.hang_up();
    assert_eq!(daemon.wait_for(|status| status.control.target_cpu == 40.0, "SIGHUP 触发重载").control.target_cpu, 40.0);
    // 文件监听稍后也会为这次保存触发一次：内容没变，不该再记一条。
    // 再改一次、不发信号；等监听把这一份应用上，就知道前一次的回调已经处理完了。
    daemon.write_config(&config_with_target(50), false);
    assert_eq!(daemon.wait_for(|status| status.control.target_cpu == 50.0, "文件监听触发重载").control.target_cpu, 50.0);
    assert_eq!(daemon.reloads(), 2, "40 那份只算一次，加上 50 这份");
    // 运行时修改写回配置文件之后也走了一次重载（Task 31）：文件监听随后为这次写回触发，同样不该再记一条。
    // 停 2.5 秒（去抖窗口 500 毫秒再加余量），让监听的回调先处理完。
    let patch = ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(60.0)) };
    assert_eq!(daemon.client().unwrap().control(&patch).unwrap().target_cpu, 60.0);
    assert_eq!(daemon.wait_for(|status| status.control.target_cpu == 60.0, "应用运行时修改").control.target_cpu, 60.0);
    std::thread::sleep(Duration::from_millis(2_500));
    assert_eq!(daemon.reloads(), 3, "写回之后的那次重载只算一次");
}

#[test]
fn an_edited_file_is_reloaded_without_a_signal_and_unchanged_content_is_not() {
    let daemon = Daemon::start(&config_with_target(30));
    // 编辑器常见的保存方式：写临时文件再改名
    daemon.write_config(&config_with_target(45), true);
    assert_eq!(daemon.wait_for(|status| status.control.target_cpu == 45.0, "文件监听触发重载").control.target_cpu, 45.0);
    // 内容没变的保存：不算重载。停 2.5 秒（去抖窗口 500 毫秒再加余量），让这次保存的回调先处理完
    daemon.write_config(&config_with_target(45), false);
    std::thread::sleep(Duration::from_millis(2_500));
    daemon.write_config(&config_with_target(50), false);
    assert_eq!(daemon.wait_for(|status| status.control.target_cpu == 50.0, "再次由文件监听触发重载").control.target_cpu, 50.0);
    assert_eq!(daemon.reloads(), 2, "45 一次、50 一次；内容没变的保存不计");
}

/// 重载只应改动测试写的那一部分：脚手架统一给出的库文件路径、HTTP 开关与内存开关，
/// 不因重载回到默认值（整份覆写会让 HTTP 以默认值重新打开、内存维持重新开启）。
#[test]
fn a_reload_only_changes_the_parts_the_test_wrote() {
    let daemon = Daemon::start(&config_with_target(30));
    daemon.write_config(&config_with_target(40), false);
    daemon.hang_up();
    let status = daemon.wait_for(|status| status.control.target_cpu == 40.0, "SIGHUP 触发重载");
    assert!(!status.http.enabled, "{status:?}");
    assert!(!status.memory.enabled, "{status:?}");
}

#[test]
fn a_rejected_reload_keeps_the_old_config_and_says_why() {
    let mut daemon = Daemon::start(&config_with_target(30));
    daemon.write_config("[control]\nenabled = false\ntarget_cpu = 150\n", false);
    daemon.hang_up();
    let event = daemon.wait_for_event(|event| event.message.contains("新配置被拒"), "记下被拒的重载");
    assert!(event.message.contains("control.target_cpu") && event.message.contains("150"), "{event:?}");
    let status = daemon.status().unwrap();
    assert_eq!(status.control.target_cpu, 30.0, "旧配置原样保留：{status:?}");
    assert!(!status.control.enabled, "{status:?}");
    // 改对了再发一次信号：这一份放行
    daemon.write_config(&config_with_target(35), false);
    daemon.hang_up();
    assert_eq!(daemon.wait_for(|status| status.control.target_cpu == 35.0, "重载修好的配置").control.target_cpu, 35.0);
    // 重载过之后的退出仍然干净
    let (code, _) = daemon.signal(libc::SIGTERM);
    assert_eq!(code, Some(0), "stderr：\n{}", daemon.stderr_text());
}
```

> 勘误（总览 E-58）：前两个测试只调 `&self` 的方法，`let mut daemon` 的 `mut` 是多余的（`-D warnings` 报错），去掉。第三个测试调 `signal(&mut self)`，保留。
>
> 勘误（2026-12-16，总览 E-59）：`write_config` 原是整份覆写，会把脚手架统一给出的库文件路径、HTTP 开关与内存开关一起冲掉——重载之后守护进程以默认值重新打开 HTTP（127.0.0.1:7788）、重新开启内存维持（O-1，用户裁定修）。改为打补丁式合并（`toml_edit`：补丁里的表按键合并进现有文件，键没提到的保留；补丁不是合法 TOML 时按原文写入）；`config_with_target` 补上 `[memory] enabled = false`；追加测试 `a_reload_only_changes_the_parts_the_test_wrote`（重载后 HTTP 与内存维持仍是关着的）。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard --test daemon_reload`

预期：`3 failed`。此时 SIGHUP 没有被处理，默认动作是结束进程——带 `hang_up()` 的第一、第三个测试里，守护进程在那一步直接退出，报「子进程状态 Exited」；第二个测试在「文件监听触发重载」上等满 10 秒。

- [ ] **Step 3：最小实现**——只改 `daemon/launch.rs`，四处。

(a) 导入与常量。`use tokio::signal::unix::…` 之下加一行，`HTTP_RETRY` 之下加一个常量：

```rust
use tokio::sync::mpsc;
```

```rust
/// 文件监听事件的去抖窗口（`config::reload::WATCH_DEBOUNCE_MS` 换成 `Duration`）。
const WATCH_QUIET: Duration = Duration::from_millis(config::reload::WATCH_DEBOUNCE_MS as u64);
```

> 勘误（总览 E-57）：常量定义在 `config::reload` 里，`config` 模块根没有再导出，写成 `config::reload::WATCH_DEBOUNCE_MS`。

(b) `Ready` 加一个字段（放在 `events` 之后），`start()` 里开头相应改动（写回的目标 `write_to` 与 `Parts` 里的一样，Task 33）：

```rust
    /// 启动时读的那个配置文件；用的是默认值时为 `None`（没有文件可监听，SIGHUP 也无从读起）。
    config_file: Option<PathBuf>,
```

```rust
    let (config, config_file, initial, write_to) = match config_file::resolve(config_path, env).map_err(StartError::Config)? {
        Source::File { path, bytes, config } => {
            // 启动时读的这个文件：监听它所在的目录，运行时修改也写回它
            let write_to = Some(path.clone());
            (config, Some(path), Some(bytes), write_to)
        }
        Source::Defaults => {
            eprintln!("resguard: 没有找到配置文件，全部使用默认值（文件放在哪里见 README「配置」一节）");
            (config::Config::default(), None, None, config_file::write_target(env, is_root()))
        }
    };
```

```rust
    Ok(Ready { shared, socket, listen, events, config_file, _lock: instance })
```

(c) `Signals` 与 `serve_until_signal` 整体替换，并在它们之后追加 `watch_config` 与 `reload`：

```rust
/// 要处理的三个信号。`Signal` 的 `recv` 要 `&mut`，放进结构体免得在主循环里到处借用。
struct Signals {
    hangup: Signal,
    terminate: Signal,
    interrupt: Signal,
}

impl Signals {
    /// 只能在运行时里调用。
    fn install() -> io::Result<Self> {
        Ok(Self {
            hangup: signal(SignalKind::hangup())?,
            terminate: signal(SignalKind::terminate())?,
            interrupt: signal(SignalKind::interrupt())?,
        })
    }
}

/// 主循环：每秒一拍；HTTP 按应有状态启停；Unix socket 常驻；SIGHUP 与文件监听重载配置。
/// SIGTERM / SIGINT 到了就走退出流程。
async fn serve_until_signal(ready: Ready) -> ExitCode {
    // 只借不拆：`ready` 要整体活到函数结束，单实例锁才不会在服务中途被放开
    let Ready { shared, socket, listen, events, config_file, .. } = &ready;
    DaemonShared::print(events);
    let mut signals = match Signals::install() {
        Ok(signals) => signals,
        Err(error) => return failed(format!("注册不了信号处理：{error}")),
    };
    // 文件监听在它自己的线程里（notify 的回调是同步的），经这个通道叫醒运行时。句柄留着：丢弃即停止监听
    let (reload_tx, mut reload_rx) = mpsc::unbounded_channel::<()>();
    let _watcher = watch_config(config_file.as_deref(), move || {
        let _ = reload_tx.send(());
    });
    let backend: Arc<dyn Backend> = shared.clone();
    let router = api_router(backend);
    let unix = serve::serve_unix(socket, router.clone());
    tokio::pin!(unix);
    let http = serve::supervise_http(shared.http_wanted(), listen, router, Arc::clone(shared), HTTP_RETRY);
    tokio::pin!(http);
    let mut ticker = tokio::time::interval(TICK);
    // 一拍要是拖过了一秒，下一拍顺延，不追着补拍
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let failure = loop {
        tokio::select! {
            _ = ticker.tick() => {
                let events = shared.tick(now_ms());
                DaemonShared::print(&events);
            }
            // 两条路都落到 reload：内容没变不重载，非法配置保留旧配置（都在 reload_config 里）
            _ = signals.hangup.recv() => reload(shared, config_file.as_deref()),
            Some(()) = reload_rx.recv() => reload(shared, config_file.as_deref()),
            _ = signals.terminate.recv() => break None,
            _ = signals.interrupt.recv() => break None,
            // 两个服务自己返回都是意外的（一般的 accept 错误 axum 自己重试）。
            // 没有它们守护进程就失控了：退出，交给 systemd 重启
            served = &mut unix => break Some(format!("Unix socket 服务意外停止：{}", stopped(served))),
            _ = &mut http => break Some("HTTP 启停循环意外结束".to_owned()),
        }
    };

    // 退出流程（架构说明 §5）：结束全部子进程 → 落盘，目标 2 秒内。
    // 函数返回时两个服务的 Future 被丢弃，socket 文件随之删除；最后才放开单实例锁。
    let events = shared.shutdown(now_ms());
    DaemonShared::print(&events);
    match failure {
        None => ExitCode::SUCCESS,
        Some(reason) => {
            eprintln!("resguard: {reason}");
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

/// 监听配置文件所在的目录，变化平息之后叫一次 `on_change`。
/// 没有配置文件，或监听起不来时返回 `None`：SIGHUP 仍然可以重载。
fn watch_config(config_file: Option<&Path>, on_change: impl Fn() + Send + 'static) -> Option<config::watch::Watcher> {
    let path = config_file?;
    match config::watch::spawn(path.to_path_buf(), WATCH_QUIET, on_change) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            eprintln!("resguard: 监听不了配置文件所在的目录（{}）：{error}。改完配置后用 SIGHUP 重载", path.display());
            None
        }
    }
}

/// SIGHUP 与文件监听都落到这里（L3）：读文件，交给 `reload_config`——内容没变不重载，非法配置保留旧配置。
fn reload(shared: &DaemonShared, config_file: Option<&Path>) {
    let Some(path) = config_file else {
        eprintln!("resguard: 收到重载请求，但启动时没有配置文件（用的是默认值）：写好文件后重启才生效");
        return;
    };
    match std::fs::read(path) {
        Ok(bytes) => shared.reload_config(&bytes, now_ms()),
        Err(error) => eprintln!("resguard: 读不了配置文件 {}，继续用旧配置：{error}", path.display()),
    }
}
```

> 勘误（总览 E-54）：`Arc::clone(shared)` 同 Task 33，改成 `shared.clone()`。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard --test daemon_reload`

预期：`3 passed`（第二个测试里有一次 2.5 秒的等待）。

哪个失败先看：

- 报「子进程状态 Exited」：SIGHUP 没被处理，`Signals::install` 里漏了 `hangup`。
- `an_edited_file_*` 的条数是 3 而不是 2：内容没变的保存被当成了一次重载。查 `start()` 里有没有 `prime_reload`。
- `a_change_seen_by_both_*` 的条数是 4：同一份内容被重载了两次。查两条路是不是都走的 `reload`（`DaemonShared::reload_config`），而不是有一条绕过了 `ReloadGate`。
- 同一个测试报「写回之后的那次重载只算一次」：写回没有把写进去的字节交给 `reload_config`，去重没记下它。查 Task 31 的 `after_write_back`。
- macOS 上第二个测试超时：看 stderr 里有没有「监听不了配置文件所在的目录」。没有的话，把 `TMPDIR` 的值发出来——目录路径异常长或含特殊字符时 FSEvents 可能不回调。

- [ ] **Step 5：提交**

```bash
git add crates/resguard
git commit -m "feat: SIGHUP 与文件监听热重载配置"
```

## 子计划 3 完成标准

- [ ] `cargo test --workspace` 全绿；`cargo clippy --workspace --all-targets -- -D warnings` 无输出。
- [ ] `resguard daemon --config <一个临时配置>` 能启动、经 Unix socket 应答、收到 SIGTERM 后 2 秒内退出并删掉 socket 文件；同一运行时目录的第二个实例以退出码 1 结束；SIGHUP 与修改配置文件都能重载，非法配置保留旧值；`PUT /api/control` 的修改写进了配置文件，重启之后还在。
- [ ] `git log --oneline` 能看到 Task 22–34 各自的提交。
