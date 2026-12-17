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

fn serialize_field<M, T>(
    fields: &mut M,
    name: &'static str,
    patch: Patch<T>,
) -> Result<(), M::Error>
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

/// `PUT /api/memory` 的请求体：`{"enabled":false}`、`{"target_percent":45}`。字段可省略；
/// `null` 表示放弃这个字段上写回配置文件失败的修改。与 `ControlPatch` 同构（2026-12-17 起开放内存目标）。
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryPatch {
    #[serde(default, deserialize_with = "patch_field")]
    pub enabled: Patch<bool>,
    #[serde(default, deserialize_with = "patch_field")]
    pub target_percent: Patch<f32>,
}

impl Serialize for MemoryPatch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = serializer.serialize_map(None)?;
        serialize_field(&mut fields, "enabled", self.enabled)?;
        serialize_field(&mut fields, "target_percent", self.target_percent)?;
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

/// `PUT /api/schedule` 的请求体：`{"enabled":true}`。P1 只开计划启停这一个高频开关；
/// every / cron / at / duration 是「写一次」的字段，只经配置文件改。
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchedulePatch {
    #[serde(default, deserialize_with = "patch_field")]
    pub enabled: Patch<bool>,
}

impl Serialize for SchedulePatch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = serializer.serialize_map(None)?;
        serialize_field(&mut fields, "enabled", self.enabled)?;
        fields.end()
    }
}

/// 平台能力（规格 §7）：只读。`maintenance` 是 `supported` / `unsupported`。
/// 字段用 `String`：应答要能从网络反序列化，`&'static str` 派生不了 `Deserialize`（计划草稿的缺陷）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformView {
    pub os: String,
    pub maintenance: String,
}

/// 当前平台的能力视图。Windows 第一步：维持不可用；第二步置 supported 即全线解锁（规格 §10-4）。
pub fn platform_view() -> PlatformView {
    #[cfg(windows)]
    {
        PlatformView {
            os: "windows".into(),
            maintenance: "unsupported".into(),
        }
    }
    #[cfg(not(windows))]
    {
        PlatformView {
            os: if cfg!(target_os = "macos") {
                "macos".into()
            } else {
                "linux".into()
            },
            maintenance: "supported".into(),
        }
    }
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
    /// 运行计划；配置里没有 `[[schedule]]` 时为 null。
    #[serde(default)]
    pub schedule: Option<ScheduleView>,
    pub uptime_ms: i64,
    /// 本机平台能力（规格 §7）：客户端据此禁用维持开关。只读。
    pub platform: PlatformView,
}

/// CPU 控制状态。`PUT /api/control` 成功时原样返回它。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ControlView {
    pub enabled: bool,
    pub target_cpu: f32,
    /// 目标软上限的生效值（%）：显式的 `control.max_target_cpu`，或缺省 `max(90, target_cpu)`。
    /// 各端调目标以它为上限；只经配置文件修改，运行时改不动（`ControlPatch` 不含此字段）。
    #[serde(default)]
    pub max_target_cpu: f32,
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
    /// 目标步进的整数边界：区间内每个整数都过校验。`status()` 恒有值；`null` 表示应答缺字段
    /// （防御路径），消费端按「步进不可用」处理，不得自带兜底公式。
    #[serde(default)]
    pub target_bounds: Option<TargetBounds>,
}

/// 目标步进的整数边界：区间内每个整数都过校验（守护进程按配置现算，端上只认它）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetBounds {
    pub low: u32,
    pub high: u32,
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
    /// `enabled` 或 `target_percent` 的生效值与配置文件不一致：运行时修改写回失败，只在内存里生效。
    /// 与 `ControlView.overridden` 同一口径。
    #[serde(default)]
    pub overridden: bool,
    /// 内存目标步进的整数边界。语义同 `ControlView.target_bounds`。
    #[serde(default)]
    pub target_bounds: Option<TargetBounds>,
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

/// 运行计划状态。`PUT /api/schedule` 成功时原样返回它。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScheduleView {
    /// 计划总开关。
    pub enabled: bool,
    /// 当前是否在计划窗口内（窗口开着且计划启用）。
    pub active: bool,
    /// 窗口开始（Unix 毫秒）：在窗口内是本窗口，否则是下一个窗口；过期的一次性计划为 null。
    pub start_ms: Option<i64>,
    /// 与 `start_ms` 对应的窗口结束（Unix 毫秒）。
    pub end_ms: Option<i64>,
    /// 下一个开始时刻（Unix 毫秒）：窗口内是本窗口结束后的下一个；过期为 null。
    pub next_ms: Option<i64>,
    /// 触发描述，如 `every 2h`、`cron 0 8 * * 1-5`、`at 2030-01-01T08:00`。
    pub trigger: String,
    /// 窗口时长（毫秒）。
    pub duration_ms: i64,
    /// 一次性计划的时刻已整体过去。
    pub expired: bool,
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
        Self {
            ts: row.ts,
            kind: row.kind,
            message: row.message,
        }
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
    BadRequest {
        field: String,
        message: String,
    },
    NotFound,
    MethodNotAllowed,
    /// 存储不可用：降级中，或读写失败。
    StoreUnavailable(String),
    Internal(String),
}

impl ApiError {
    pub fn bad_request(field: &str, message: impl Into<String>) -> Self {
        ApiError::BadRequest {
            field: field.into(),
            message: message.into(),
        }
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
            ApiError::BadRequest { message, .. }
            | ApiError::StoreUnavailable(message)
            | ApiError::Internal(message) => message.clone(),
            ApiError::NotFound => "没有这个路径".into(),
            ApiError::MethodNotAllowed => "这个路径不支持该请求方法".into(),
        };
        let field = match self {
            ApiError::BadRequest { field, .. } => field.clone(),
            _ => String::new(),
        };
        ErrorBody {
            code: self.code().into(),
            message,
            field,
        }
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
    /// 运行时信息（`GET /api/info`）：只读元数据，采集不会失败（取不到的字段带占位）。
    fn info(&self) -> crate::info::RuntimeInfo;
    /// `from_ms` / `to_ms` 为空时取默认窗口（最近一小时，总览 C-2）。单位：Unix 毫秒。
    fn history(
        &self,
        from_ms: Option<i64>,
        to_ms: Option<i64>,
    ) -> Result<Vec<HistoryPointDto>, ApiError>;
    /// `limit` 为空时取最近 100 条。
    fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ApiError>;
    fn control(&self, patch: &ControlPatch) -> Result<ControlView, ApiError>;
    fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ApiError>;
    fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ApiError>;
    fn set_schedule(&self, patch: &SchedulePatch) -> Result<ScheduleView, ApiError>;
    fn cleanup(&self, body: &CleanupBody) -> Result<CleanupView, ApiError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_field_keeps_the_current_value() {
        let patch: ControlPatch = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert_eq!(
            patch,
            ControlPatch {
                enabled: Patch::Set(Some(false)),
                target_cpu: Patch::Keep
            }
        );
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
        // 目标软上限只经配置文件：补丁里写它不算未知字段里的例外，一样拒绝
        assert!(serde_json::from_str::<ControlPatch>(r#"{"max_target_cpu":95}"#).is_err());
    }

    #[test]
    fn a_control_view_carries_the_target_cap() {
        let json = serde_json::to_value(ControlView {
            max_target_cpu: 90.0,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(json["max_target_cpu"], 90.0);
        // 没有这个键的旧应答也能解（serde default），只是上限为 0：各端按「未知上限」对待，不放开
        let view: ControlView = serde_json::from_str(
            r#"{"enabled":true,"target_cpu":30.0,"deadband":5.0,"max_workers":4,"zone":"inside","d":1.5,"workers":0,"worker_pids":[],"saturated":false,"worker_gain":25.0,"suspended":false,"overridden":false}"#,
        )
        .unwrap();
        assert_eq!(view.max_target_cpu, 0.0);
    }

    #[test]
    fn target_bounds_and_memory_overridden_round_trip() {
        let bounds = TargetBounds { low: 6, high: 94 };
        let text = serde_json::to_string(&bounds).unwrap();
        assert_eq!(text, r#"{"low":6,"high":94}"#);
        assert_eq!(serde_json::from_str::<TargetBounds>(&text).unwrap(), bounds);

        let view = ControlView {
            target_bounds: Some(bounds),
            ..Default::default()
        };
        let text = serde_json::to_string(&view).unwrap();
        assert!(
            text.contains(r#""target_bounds":{"low":6,"high":94}"#),
            "{text}"
        );
        let view = MemoryView {
            overridden: true,
            target_bounds: Some(bounds),
            ..Default::default()
        };
        let text = serde_json::to_string(&view).unwrap();
        assert!(text.contains(r#""overridden":true"#), "{text}");
        assert!(
            text.contains(r#""target_bounds":{"low":6,"high":94}"#),
            "{text}"
        );

        // 缺省：步进边界为 null（消费端按不可用处理）、overridden 为 false
        let text = serde_json::to_string(&ControlView::default()).unwrap();
        assert!(text.contains(r#""target_bounds":null"#), "{text}");
        let text = serde_json::to_string(&MemoryView::default()).unwrap();
        assert!(text.contains(r#""overridden":false"#), "{text}");
        assert!(text.contains(r#""target_bounds":null"#), "{text}");
    }

    #[test]
    fn views_without_the_new_fields_still_parse() {
        // 旧守护进程的应答没有这两个键：serde default 让它们解成 None / false，端上按步进不可用对待
        let view: ControlView = serde_json::from_str(
            r#"{"enabled":true,"target_cpu":30.0,"max_target_cpu":90.0,"deadband":5.0,"max_workers":4,"zone":"inside","d":1.5,"workers":0,"worker_pids":[],"saturated":false,"worker_gain":25.0,"suspended":false,"overridden":false}"#,
        )
        .unwrap();
        assert_eq!(view.target_bounds, None);
        let view: MemoryView = serde_json::from_str(
            r#"{"enabled":true,"target_percent":40.0,"deadband_percent":3.0,"safety_floor_percent":12.0,"phase":"normal","held_bytes":0,"held_target_bytes":0,"holder_alive":false,"holder_pid":null,"suspended":false}"#,
        )
        .unwrap();
        assert!(!view.overridden);
        assert_eq!(view.target_bounds, None);
    }

    #[test]
    fn a_wrong_type_is_rejected() {
        assert!(serde_json::from_str::<HttpPatch>(r#"{"enabled":"off"}"#).is_err());
        assert!(serde_json::from_str::<ControlPatch>(r#"{"target_cpu":"30"}"#).is_err());
    }

    #[test]
    fn status_carries_the_read_only_platform_view() {
        // 平台能力是「本机的实话」：每个 CI 各自断言自己的那一份（Linux/macOS=supported，Windows=unsupported）
        let expected_maintenance = if cfg!(windows) {
            "unsupported"
        } else {
            "supported"
        };
        let expected_os = if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        };
        // daemon 组装状态时注入的是 platform_view()（core.rs）：应答里就是本机的实话
        let json = serde_json::to_value(StatusResponse {
            platform: platform_view(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            json.get("platform"),
            Some(&serde_json::json!({
                "os": expected_os,
                "maintenance": expected_maintenance
            }))
        );
    }

    #[test]
    fn the_cleanup_body_is_optional() {
        assert_eq!(
            serde_json::from_str::<CleanupBody>(r#"{}"#).unwrap(),
            CleanupBody {
                older_than_days: None
            }
        );
        assert_eq!(
            serde_json::from_str::<CleanupBody>(r#"{"older_than_days":3}"#).unwrap(),
            CleanupBody {
                older_than_days: Some(3)
            }
        );
    }

    #[test]
    fn a_patch_serializes_only_the_fields_it_sets() {
        let json = serde_json::to_value(ControlPatch {
            enabled: Patch::Set(Some(false)),
            target_cpu: Patch::Keep,
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::to_value(serde_json::json!({ "enabled": false })).unwrap()
        );
        let json = serde_json::to_value(HttpPatch {
            enabled: Patch::Set(None),
        })
        .unwrap();
        assert_eq!(json, serde_json::json!({ "enabled": null }));
        assert_eq!(
            serde_json::to_value(ControlPatch::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn a_memory_patch_keeps_what_it_does_not_set() {
        let patch: MemoryPatch = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(patch.enabled, Patch::Keep);
        assert_eq!(patch.target_percent, Patch::Keep);
        let patch: MemoryPatch = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert_eq!(patch.enabled, Patch::Set(Some(false)));
        assert_eq!(patch.target_percent, Patch::Keep);
        let patch: MemoryPatch = serde_json::from_str(r#"{"enabled":null}"#).unwrap();
        assert_eq!(patch.enabled, Patch::Set(None));
        let patch: MemoryPatch = serde_json::from_str(r#"{"target_percent":45}"#).unwrap();
        assert_eq!(patch.target_percent, Patch::Set(Some(45.0)));
        assert_eq!(patch.enabled, Patch::Keep);
        let patch: MemoryPatch = serde_json::from_str(r#"{"target_percent":null}"#).unwrap();
        assert_eq!(patch.target_percent, Patch::Set(None));
    }

    #[test]
    fn a_memory_patch_rejects_unknown_fields_and_wrong_types() {
        assert!(serde_json::from_str::<MemoryPatch>(r#"{"enabled":false,"extra":1}"#).is_err());
        assert!(serde_json::from_str::<MemoryPatch>(r#"{"enabled":"off"}"#).is_err());
        assert!(serde_json::from_str::<MemoryPatch>(r#"{"target_percent":"45"}"#).is_err());
    }

    #[test]
    fn a_memory_patch_serializes_only_the_fields_it_sets() {
        let json = serde_json::to_value(MemoryPatch {
            enabled: Patch::Set(Some(true)),
            target_percent: Patch::Keep,
        })
        .unwrap();
        assert_eq!(json, serde_json::json!({ "enabled": true }));
        let json = serde_json::to_value(MemoryPatch {
            enabled: Patch::Keep,
            target_percent: Patch::Set(Some(45.0)),
        })
        .unwrap();
        assert_eq!(json, serde_json::json!({ "target_percent": 45.0 }));
        assert_eq!(
            serde_json::to_value(MemoryPatch::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn a_schedule_patch_keeps_what_it_does_not_set() {
        let patch: SchedulePatch = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(patch.enabled, Patch::Keep);
        let patch: SchedulePatch = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert_eq!(patch.enabled, Patch::Set(Some(false)));
        let patch: SchedulePatch = serde_json::from_str(r#"{"enabled":null}"#).unwrap();
        assert_eq!(patch.enabled, Patch::Set(None));
        // 未知字段、类型不对：拒绝
        assert!(serde_json::from_str::<SchedulePatch>(r#"{"every":"2h"}"#).is_err());
        assert!(serde_json::from_str::<SchedulePatch>(r#"{"enabled":"off"}"#).is_err());
        // 只序列化设置了的字段
        assert_eq!(
            serde_json::to_value(SchedulePatch {
                enabled: Patch::Set(Some(true))
            })
            .unwrap(),
            serde_json::json!({ "enabled": true })
        );
        assert_eq!(
            serde_json::to_value(SchedulePatch::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn a_status_response_carries_an_optional_schedule_section() {
        // 没有计划：schedule 为 null
        let json = serde_json::to_value(StatusResponse::default()).unwrap();
        assert_eq!(json["schedule"], serde_json::Value::Null);
        // 有计划：窗口与下次时刻都在
        let json = serde_json::to_value(StatusResponse {
            schedule: Some(ScheduleView {
                enabled: true,
                active: true,
                start_ms: Some(1_766_000_000_000),
                end_ms: Some(1_766_000_090_000),
                next_ms: Some(1_766_000_720_000),
                trigger: "every 2h".into(),
                duration_ms: 900_000,
                expired: false,
                overridden: false,
            }),
            ..StatusResponse::default()
        })
        .unwrap();
        assert_eq!(json["schedule"]["active"], true);
        assert_eq!(json["schedule"]["trigger"], "every 2h");
        assert_eq!(json["schedule"]["duration_ms"], 900_000);
        assert_eq!(json["schedule"]["next_ms"], 1_766_000_720_000_i64);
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
        let event = EventDto::from(EventRow {
            ts: 1_000,
            kind: "error".into(),
            message: "x".into(),
        });
        assert_eq!(
            event,
            EventDto {
                ts: 1_000,
                kind: "error".into(),
                message: "x".into()
            }
        );
    }

    #[test]
    fn errors_render_as_json_with_status_and_code() {
        let error = ApiError::bad_request("control.target_cpu", "必须在 1–99 之间");
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        assert_eq!(error.code(), "invalid_request");
        let json = serde_json::to_value(error.body()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "code": "invalid_request", "message": "必须在 1–99 之间", "field": "control.target_cpu" })
        );

        let error = ApiError::NotFound;
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
        let json = serde_json::to_value(error.body()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "code": "not_found", "message": "没有这个路径" }),
            "没有字段名时不输出 field"
        );

        assert_eq!(
            ApiError::MethodNotAllowed.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        assert_eq!(
            ApiError::StoreUnavailable("存储降级中".into()).status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            ApiError::Internal("boom".into()).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn a_cleanup_body_is_sent_without_the_field_it_does_not_carry() {
        // 客户端发的请求体：不带参数时是空对象，带上时只有这一个字段
        assert_eq!(
            serde_json::to_string(&CleanupBody::default()).unwrap(),
            "{}"
        );
        assert_eq!(
            serde_json::to_string(&CleanupBody {
                older_than_days: Some(3)
            })
            .unwrap(),
            r#"{"older_than_days":3}"#
        );
    }

    #[test]
    fn an_error_body_without_a_field_decodes_with_an_empty_field() {
        // 服务端没有字段名时不输出 field（见 errors_render_as_json_with_status_and_code）；客户端要能把这样的应答解回来
        let body: ErrorBody =
            serde_json::from_str(r#"{"code":"not_found","message":"没有这个路径"}"#).unwrap();
        assert_eq!(
            body,
            ErrorBody {
                code: "not_found".into(),
                message: "没有这个路径".into(),
                field: String::new()
            }
        );
    }
}
