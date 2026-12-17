//! 路由（架构说明 §6）：Unix socket 与 HTTP 共用同一套。这里只做 HTTP 解析与 JSON 编码，业务都在 `Backend` 里。
//! 内嵌网页（`/`）只挂在 HTTP 那一侧，见 `web` 模块。

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::http::{Method, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{extract::State, Json, Router};

use crate::proto::*;

#[cfg(test)]
use crate::info::RuntimeInfo;

/// `/api/events` 不带 `limit` 时的条数，以及上限（总览 D-13）。
pub const EVENTS_DEFAULT: u32 = 100;
pub const EVENTS_MAX: u32 = 1000;

#[derive(Clone)]
struct Ctx {
    backend: Arc<dyn Backend>,
}

/// API 端点，其余路径一律 404。
pub fn api_router(backend: Arc<dyn Backend>) -> Router {
    Router::new()
        .route("/api/status", any(status))
        .route("/api/info", any(info))
        .route("/api/history", any(history))
        .route("/api/events", any(events))
        .route("/api/control", any(control))
        .route("/api/http", any(set_http))
        .route("/api/memory", any(set_memory))
        .route("/api/schedule", any(set_schedule))
        .route("/api/cleanup", any(cleanup))
        .fallback(not_found)
        .with_state(Ctx { backend })
}

/// 每个端点只接受一种方法，其余回答 405。
fn allow(expected: Method, actual: Method) -> Result<(), Response> {
    if actual == expected {
        Ok(())
    } else {
        Err(ApiError::MethodNotAllowed.into_response())
    }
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
    let mut values = query.split('&').filter_map(|pair| {
        pair.split_once('=')
            .filter(|(key, _)| *key == name)
            .map(|(_, value)| value)
    });
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(ApiError::bad_request(name, "重复出现").into_response());
    }
    let parsed = value.parse::<i64>().map_err(|_| {
        ApiError::bad_request(name, format!("必须是整数，实际 {value}")).into_response()
    })?;
    Ok(Some(parsed))
}

async fn status(State(ctx): State<Ctx>, method: Method) -> Response {
    if let Err(response) = allow(Method::GET, method) {
        return response;
    }
    Json(ctx.backend.status()).into_response()
}

/// 运行时信息：只读元数据，采集在实现方完成、不会失败。
async fn info(State(ctx): State<Ctx>, method: Method) -> Response {
    if let Err(response) = allow(Method::GET, method) {
        return response;
    }
    Json(ctx.backend.info()).into_response()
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
        Ok(Some(limit)) => {
            return ApiError::bad_request(
                "limit",
                format!("必须在 1–{EVENTS_MAX} 之间，实际 {limit}"),
            )
            .into_response()
        }
        Err(response) => return response,
    };
    finish(ctx.backend.events(Some(limit)))
}

async fn control(
    State(ctx): State<Ctx>,
    method: Method,
    patch: Result<Json<ControlPatch>, JsonRejection>,
) -> Response {
    if let Err(response) = allow(Method::PUT, method) {
        return response;
    }
    match json_body(patch) {
        Ok(patch) => finish(ctx.backend.control(&patch)),
        Err(response) => response,
    }
}

async fn set_http(
    State(ctx): State<Ctx>,
    method: Method,
    patch: Result<Json<HttpPatch>, JsonRejection>,
) -> Response {
    if let Err(response) = allow(Method::PUT, method) {
        return response;
    }
    match json_body(patch) {
        Ok(patch) => finish(ctx.backend.set_http(&patch)),
        Err(response) => response,
    }
}

async fn set_memory(
    State(ctx): State<Ctx>,
    method: Method,
    patch: Result<Json<MemoryPatch>, JsonRejection>,
) -> Response {
    if let Err(response) = allow(Method::PUT, method) {
        return response;
    }
    match json_body(patch) {
        Ok(patch) => finish(ctx.backend.set_memory(&patch)),
        Err(response) => response,
    }
}

async fn set_schedule(
    State(ctx): State<Ctx>,
    method: Method,
    patch: Result<Json<SchedulePatch>, JsonRejection>,
) -> Response {
    if let Err(response) = allow(Method::PUT, method) {
        return response;
    }
    match json_body(patch) {
        Ok(patch) => finish(ctx.backend.set_schedule(&patch)),
        Err(response) => response,
    }
}

async fn cleanup(
    State(ctx): State<Ctx>,
    method: Method,
    body: Result<Json<CleanupBody>, JsonRejection>,
) -> Response {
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
            Arc::new(Self {
                calls: std::sync::Mutex::new(Vec::new()),
            })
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

        fn info(&self) -> RuntimeInfo {
            self.note("info");
            RuntimeInfo::default()
        }

        fn history(
            &self,
            from_ms: Option<i64>,
            to_ms: Option<i64>,
        ) -> Result<Vec<HistoryPointDto>, ApiError> {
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
            Err(ApiError::bad_request(
                "control.target_cpu",
                "必须在 1–99 之间",
            ))
        }

        fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ApiError> {
            self.note(format!("set_http {patch:?}"));
            Ok(HttpView {
                enabled: patch.enabled.applied(Some(false)).unwrap(),
                listen: "127.0.0.1:7788".into(),
                listening: true,
                overridden: false,
            })
        }

        fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ApiError> {
            self.note(format!("set_memory {patch:?}"));
            Ok(MemoryView {
                enabled: patch.enabled.applied(Some(true)).unwrap(),
                ..Default::default()
            })
        }

        fn set_schedule(&self, patch: &SchedulePatch) -> Result<ScheduleView, ApiError> {
            self.note(format!("set_schedule {patch:?}"));
            Ok(ScheduleView {
                enabled: patch.enabled.applied(Some(true)).unwrap_or(true),
                active: true,
                start_ms: Some(1_766_000_000_000),
                end_ms: Some(1_766_000_090_000),
                next_ms: Some(1_766_000_720_000),
                trigger: "every 2h".into(),
                duration_ms: 900_000,
                expired: false,
                overridden: false,
            })
        }

        fn cleanup(&self, body: &CleanupBody) -> Result<CleanupView, ApiError> {
            self.note(format!("cleanup {:?}", body.older_than_days));
            Ok(CleanupView {
                older_than_days: body.older_than_days.unwrap_or(7),
                samples_1m: 12,
                events: 3,
            })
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
                max_target_cpu: 90.0,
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
                // 死区 5、软上限 90（见本夹具的字段值）与安全底线 12 的整数边界
                target_bounds: Some(TargetBounds { low: 6, high: 90 }),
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
                overridden: false,
                target_bounds: Some(TargetBounds { low: 1, high: 80 }),
            },
            paused: false,
            fail_streak: 0,
            store_degraded: false,
            http: HttpView {
                enabled: true,
                listen: "127.0.0.1:7788".into(),
                listening: true,
                overridden: false,
            },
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
            uptime_ms: 60_000,
            platform: Default::default(),
        }
    }

    /// 对着路由发一个请求。
    /// 返回 (状态码, 应答 JSON；不是 JSON 时为 null)。起服务、发请求的写法在 `testsupport`。
    fn call(
        backend: Arc<FakeBackend>,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> (u16, serde_json::Value) {
        let response = crate::testsupport::call(api_router(backend), method, path, body);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap_or(serde_json::Value::Null),
        )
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
        let (status, json) = call(
            backend.clone(),
            "GET",
            "/api/history?from=1000&to=2000",
            None,
        );
        assert_eq!(status, 200);
        assert_eq!(
            json,
            serde_json::json!([{ "ts": 1000, "cpu_total": 30.0, "cpu_min": 20.0, "cpu_max": 35.0, "mem_used": 1073741824, "load_worker": 25.0, "load_holder": 0.5 }])
        );
        call(backend.clone(), "GET", "/api/history", None);
        assert_eq!(
            backend.calls(),
            vec!["history Some(1000) Some(2000)", "history None None"]
        );
        for (path, message) in [
            ("/api/history?from=abc", "必须是整数，实际 abc"),
            ("/api/history?from=1&from=2", "重复出现"),
        ] {
            let (status, json) = call(backend.clone(), "GET", path, None);
            assert_eq!(
                (status, json["field"].as_str().unwrap()),
                (400, "from"),
                "{path}"
            );
            assert_eq!(json["message"], message);
        }
    }

    #[test]
    fn events_default_to_100_and_are_capped_at_1000() {
        let backend = FakeBackend::shared();
        let (status, json) = call(backend.clone(), "GET", "/api/events", None);
        assert_eq!(
            (status, json["code"].as_str().unwrap()),
            (503, "store_unavailable")
        );
        assert_eq!(json["message"], "存储降级中");
        assert_eq!(backend.calls(), vec!["events Some(100)"]);
        for path in [
            "/api/events?limit=5000",
            "/api/events?limit=0",
            "/api/events?limit=x",
        ] {
            let (status, json) = call(backend.clone(), "GET", path, None);
            assert_eq!(
                (status, json["field"].as_str().unwrap()),
                (400, "limit"),
                "{path}"
            );
        }
    }

    #[test]
    fn control_takes_a_patch_and_rejects_a_malformed_one() {
        let backend = FakeBackend::shared();
        // 假后端对任何补丁都回 400；这里只看它收到了什么
        let (status, json) = call(
            backend.clone(),
            "PUT",
            "/api/control",
            Some(r#"{"target_cpu":45}"#),
        );
        assert_eq!(
            (status, json["field"].as_str().unwrap()),
            (400, "control.target_cpu")
        );
        assert_eq!(
            backend.calls(),
            vec![r#"control ControlPatch { enabled: Keep, target_cpu: Set(Some(45.0)) }"#]
        );
        // 未知字段、类型不对、不带请求体：由 JSON 提取器拒绝，统一成 400
        for body in [
            Some(r#"{"target":30}"#),
            Some(r#"{"target_cpu":"30"}"#),
            None,
        ] {
            let (status, json) = call(backend.clone(), "PUT", "/api/control", body);
            assert_eq!(
                (status, json["field"].as_str().unwrap()),
                (400, "body"),
                "{body:?}"
            );
        }
    }

    #[test]
    fn info_is_get_only_and_reaches_the_backend_once() {
        let backend = FakeBackend::shared();
        let (status, json) = call(backend.clone(), "GET", "/api/info", None);
        assert_eq!(status, 200);
        assert_eq!(json["instance"]["pid"], 0, "假后端应答的是默认值");
        assert_eq!(backend.calls(), vec!["info"]);
        // 方法不符：405，而且不该到后端
        for method in ["PUT", "POST", "DELETE"] {
            let (status, json) = call(backend.clone(), method, "/api/info", None);
            assert_eq!(
                (status, json["code"].as_str().unwrap()),
                (405, "method_not_allowed"),
                "{method}"
            );
        }
        assert_eq!(backend.calls(), vec!["info"]);
    }

    #[test]
    fn the_wrong_method_is_405_and_an_unknown_path_is_404() {
        let backend = FakeBackend::shared();
        for method in ["GET", "PATCH", "DELETE"] {
            let (status, json) = call(backend.clone(), method, "/api/control", None);
            assert_eq!(
                (status, json["code"].as_str().unwrap()),
                (405, "method_not_allowed"),
                "{method}"
            );
        }
        let (status, json) = call(backend.clone(), "GET", "/nope", None);
        assert_eq!((status, json["code"].as_str().unwrap()), (404, "not_found"));
        assert!(backend.calls().is_empty(), "这些请求都不该到后端");
    }

    #[test]
    fn the_http_switch_and_cleanup_round_trip() {
        let backend = FakeBackend::shared();
        let (status, json) = call(
            backend.clone(),
            "PUT",
            "/api/http",
            Some(r#"{"enabled":false}"#),
        );
        assert_eq!(status, 200);
        assert_eq!(
            json,
            serde_json::json!({ "enabled": false, "listen": "127.0.0.1:7788", "listening": true, "overridden": false })
        );
        // 清理不带参数时请求体是空对象
        for (body, days) in [(r#"{}"#, 7), (r#"{"older_than_days":3}"#, 3)] {
            let (status, json) = call(backend.clone(), "POST", "/api/cleanup", Some(body));
            assert_eq!(
                (status, json["older_than_days"].as_u64().unwrap()),
                (200, days),
                "{body}"
            );
            assert_eq!(json["events"], 3);
        }
        // 请求体不能省略
        let (status, json) = call(backend.clone(), "POST", "/api/cleanup", None);
        assert_eq!((status, json["field"].as_str().unwrap()), (400, "body"));
        assert_eq!(
            backend.calls().as_slice()[1..],
            ["cleanup None", "cleanup Some(3)"]
        );
    }

    #[test]
    fn the_memory_switch_round_trips() {
        let backend = FakeBackend::shared();
        let (status, json) = call(
            backend.clone(),
            "PUT",
            "/api/memory",
            Some(r#"{"enabled":false}"#),
        );
        assert_eq!(status, 200);
        assert_eq!(json["enabled"], serde_json::json!(false));
        // 缺体、坏体、未知字段：都是 400（field: body）
        for body in [None, Some("{"), Some(r#"{"enabled":false,"extra":1}"#)] {
            let (status, json) = call(backend.clone(), "PUT", "/api/memory", body);
            assert_eq!(status, 400, "{body:?}");
            assert_eq!(json["field"].as_str().unwrap(), "body", "{body:?}");
        }
        // 方法不符：405
        for method in ["GET", "POST", "DELETE"] {
            let (status, json) = call(backend.clone(), method, "/api/memory", None);
            assert_eq!(
                (status, json["code"].as_str().unwrap()),
                (405, "method_not_allowed"),
                "{method}"
            );
        }
        // 空补丁 = 什么都不改，也是 200
        let (status, _) = call(backend.clone(), "PUT", "/api/memory", Some("{}"));
        assert_eq!(status, 200);
    }

    #[test]
    fn the_schedule_switch_round_trips() {
        let backend = FakeBackend::shared();
        let (status, json) = call(
            backend.clone(),
            "PUT",
            "/api/schedule",
            Some(r#"{"enabled":false}"#),
        );
        assert_eq!(status, 200);
        assert_eq!(json["enabled"], serde_json::json!(false));
        assert_eq!(
            json["trigger"],
            serde_json::json!("every 2h"),
            "应答回的是假后端给的视图"
        );
        assert_eq!(
            backend.calls(),
            [r#"set_schedule SchedulePatch { enabled: Set(Some(false)) }"#]
        );
        // 缺体、坏体、未知字段：都是 400（field: body）
        for body in [None, Some("{"), Some(r#"{"every":"2h"}"#)] {
            let (status, json) = call(backend.clone(), "PUT", "/api/schedule", body);
            assert_eq!(status, 400, "{body:?}");
            assert_eq!(json["field"].as_str().unwrap(), "body", "{body:?}");
        }
        // 方法不符：405
        for method in ["GET", "POST", "DELETE"] {
            let (status, json) = call(backend.clone(), method, "/api/schedule", None);
            assert_eq!(
                (status, json["code"].as_str().unwrap()),
                (405, "method_not_allowed"),
                "{method}"
            );
        }
        // 空补丁 = 什么都不改，也是 200
        let (status, _) = call(backend.clone(), "PUT", "/api/schedule", Some("{}"));
        assert_eq!(status, 200);
    }

    #[test]
    fn status_carries_the_schedule_section_when_one_exists() {
        let backend = FakeBackend::shared();
        let (status, json) = call(backend.clone(), "GET", "/api/status", None);
        assert_eq!(status, 200);
        assert_eq!(json["schedule"]["active"], true);
        assert_eq!(json["schedule"]["trigger"], "every 2h");
        assert_eq!(
            json["schedule"]["next_ms"],
            serde_json::json!(1_766_000_720_000_i64)
        );
    }

    #[test]
    fn the_web_root_is_not_on_the_shared_router() {
        // 内嵌网页只在 HTTP 上提供（子计划 4 Task 43 追加）；Unix socket 上访问 `/` 是 404
        let (status, _) = call(FakeBackend::shared(), "GET", "/", None);
        assert_eq!(status, 404);
    }
}
