//! 内嵌网页（架构说明 §6、规格 §5.4）：`web/` 目录在发布构建时编进二进制，经 `GET /` 提供。
//! 只挂在 HTTP 那一侧，Unix socket 上的路由里没有它；HTTP 侧的另一个非 API 端点 `/metrics`
//! 见 `metrics` 模块。
//!
//! 调试构建不内嵌：rust-embed 直接从磁盘上的 `web/` 读。排除规则两边一样——`web/test/` 不提供。

use std::sync::Arc;

use axum::extract::Path;
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use rust_embed::RustEmbed;

// `api_router` 定义在 `router` 模块里，未在 crate 根重导出，导入要带模块路径
use crate::proto::{ApiError, Backend};
use crate::router::api_router;

/// 响应头 `Content-Security-Policy` 的值。页面不带内联脚本与内联样式（Task 42 的测试守着），
/// 所以可以一律禁止：脚本与样式只认本站，接口只连本站，图也只认本站（标签页图标是站内文件，
/// 早先给空图标占位放行的 `data:` 已随它退场），不嵌进别人的页面，也不提交表单。
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// `web/` 目录。相对路径从本 crate 的根算起。
#[derive(RustEmbed)]
#[folder = "../../web/"]
#[exclude = "test/*"]
struct Web;

/// HTTP 那一侧的路由：六个 API 端点、`/metrics`（Prometheus 文本格式），加上内嵌网页。
/// Unix socket 上用的是 `api_router`：没有网页，也没有 `/metrics`。
pub fn http_router(backend: Arc<dyn Backend>) -> Router {
    Router::new()
        .route("/metrics", get(crate::metrics::serve))
        .with_state(Arc::clone(&backend))
        .merge(api_router(backend))
        .route("/", get(index))
        .route("/{*path}", get(asset))
}

/// `GET /`：页面本身，带内容安全策略。
async fn index() -> Response {
    file("index.html", true)
}

/// `GET /<文件>`：页面引到的脚本、样式、图表库。路径不合格或文件不存在都是 404。
async fn asset(Path(path): Path<String>) -> Response {
    // axum 0.8 的 `{*path}` 捕获不带前导斜杠，这里补上；`asset_path` 收的是带斜杠的 URL 路径
    match asset_path(&format!("/{path}")) {
        Some(name) => file(name, false),
        None => ApiError::NotFound.into_response(),
    }
}

/// URL 里的路径 → `web/` 下的文件名。只认一层层拼起来的普通文件名：任何一段是空的、以点开头
/// （`.`、`..`、隐藏文件），或者带着字母数字与 `.` `-` `_` 以外的字符，都不收。
/// 有了这一道，交给 rust-embed 的路径走不出 `web/`。
fn asset_path(path: &str) -> Option<&str> {
    let name = path.strip_prefix('/')?;
    let plain = |segment: &str| {
        !segment.is_empty()
            && !segment.starts_with('.')
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    };
    name.split('/').all(plain).then_some(name)
}

/// 从 `web/` 里读出 `name`，连响应头一起给出。`page` 为真的是页面本身。
fn file(name: &str, page: bool) -> Response {
    let Some(file) = Web::get(name) else {
        return ApiError::NotFound.into_response();
    };
    let mut response = file.data.into_response();
    let headers = response.headers_mut();
    // 这几个文件名的类型都是写死的，解析不会失败；万一失败了按二进制流给
    headers.insert(
        header::CONTENT_TYPE,
        content_type(name)
            .parse()
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    // 每次都来问一次有没有变：换了版本，浏览器不会抱着旧脚本不放
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // 只按 `Content-Type` 解释，不许浏览器自己嗅探
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if page {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_SECURITY_POLICY),
        );
    }
    response
}

/// 文件名 → `Content-Type`。文字类（HTML、CSS、JavaScript）带上字符集；认不出的扩展名按二进制流。
fn content_type(name: &str) -> String {
    let mime = mime_guess::from_path(name)
        .first_or_octet_stream()
        .to_string();
    let textual = mime.starts_with("text/")
        || matches!(mime.as_str(), "application/javascript" | "application/json");
    if textual {
        format!("{mime}; charset=utf-8")
    } else {
        mime
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http1::Message;
    use crate::proto::{
        CleanupBody, CleanupView, ControlPatch, ControlView, EventDto, HistoryPointDto, HttpPatch,
        HttpView, MemoryPatch, MemoryView, SchedulePatch, ScheduleView, StatusResponse,
    };
    use crate::testsupport;

    /// 一个到了就该失败的后端：除了 `/api/*`，网页的请求没有谁该碰它。
    struct NoApi;

    impl Backend for NoApi {
        fn status(&self) -> StatusResponse {
            unreachable!("网页的请求不该问到后端")
        }

        fn info(&self) -> crate::info::RuntimeInfo {
            unreachable!("网页的请求不该问到后端")
        }

        fn history(
            &self,
            _from_ms: Option<i64>,
            _to_ms: Option<i64>,
        ) -> Result<Vec<HistoryPointDto>, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn events(&self, _limit: Option<u32>) -> Result<Vec<EventDto>, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn control(&self, _patch: &ControlPatch) -> Result<ControlView, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn set_http(&self, _patch: &HttpPatch) -> Result<HttpView, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn set_memory(&self, _patch: &MemoryPatch) -> Result<MemoryView, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn set_schedule(&self, _patch: &SchedulePatch) -> Result<ScheduleView, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn cleanup(&self, _body: &CleanupBody) -> Result<CleanupView, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }
    }

    /// 对着网页路由发一个不带正文的请求。
    fn call(method: &str, path: &str) -> Message {
        testsupport::call(http_router(Arc::new(NoApi)), method, path, None)
    }

    #[test]
    fn the_page_is_html_with_a_strict_content_security_policy() {
        let response = call("GET", "/");
        assert_eq!(response.status, 200);
        assert_eq!(
            response.header("content-type"),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(
            response.header("content-security-policy"),
            Some(CONTENT_SECURITY_POLICY)
        );
        assert_eq!(response.header("cache-control"), Some("no-cache"));
        assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
        // 是页面本身，不是错误体
        assert!(
            response.body.starts_with(b"<!doctype html>"),
            "{}",
            String::from_utf8_lossy(&response.body)
        );
    }

    #[test]
    fn the_scripts_and_styles_are_served_with_their_types() {
        for (path, content_type) in [
            ("/app.mjs", "application/javascript; charset=utf-8"),
            (
                "/vendor/uplot.iife.min.js",
                "text/javascript; charset=utf-8",
            ),
            ("/style.css", "text/css; charset=utf-8"),
            ("/vendor/uplot.min.css", "text/css; charset=utf-8"),
        ] {
            let response = call("GET", path);
            assert_eq!(response.status, 200, "{path}");
            assert_eq!(
                response.header("content-type"),
                Some(content_type),
                "{path}"
            );
            assert!(!response.body.is_empty(), "{path}");
            // 策略头只管文档
            assert_eq!(response.header("content-security-policy"), None, "{path}");
        }
    }

    #[test]
    fn head_is_served_like_get_and_other_methods_are_refused() {
        let response = call("HEAD", "/");
        assert_eq!(response.status, 200);
        assert!(response.body.is_empty());
        assert_eq!(
            response.header("content-security-policy"),
            Some(CONTENT_SECURITY_POLICY)
        );
        for path in ["/", "/app.mjs"] {
            let response = call("POST", path);
            assert_eq!(response.status, 405, "{path}");
            assert_eq!(response.header("allow"), Some("GET,HEAD"), "{path}");
        }
    }

    #[test]
    fn unknown_and_unsafe_paths_are_not_found() {
        // 没有的文件、测试文件（不嵌进去）、空的一段、隐藏文件、`..`
        for path in [
            "/nope",
            "/api/nope",
            "/test/chart.test.mjs",
            "/app.mjs/",
            "/vendor//uplot.min.css",
            "/.git/config",
            "/../Cargo.toml",
        ] {
            let response = call("GET", path);
            let body: serde_json::Value =
                serde_json::from_slice(&response.body).unwrap_or(serde_json::Value::Null);
            assert_eq!(
                (response.status, body["code"].as_str().unwrap_or("")),
                (404, "not_found"),
                "{path}"
            );
        }
        // 分隔线编码过的穿越：解开后同样走不出 `web/`。这里只要求「不是 200」
        for path in [
            "/..%2F..%2FCargo.toml",
            "/vendor/..%2F..%2F..%2FCargo.toml",
            "/%2e%2e/Cargo.toml",
        ] {
            assert_ne!(call("GET", path).status, 200, "{path}");
        }
    }

    #[test]
    fn asset_path_accepts_only_plain_file_names() {
        assert_eq!(asset_path("/app.mjs"), Some("app.mjs"));
        assert_eq!(
            asset_path("/vendor/uplot.min.css"),
            Some("vendor/uplot.min.css")
        );
        for path in [
            "",
            "/",
            "app.mjs",
            "/app.mjs/",
            "/vendor//x.css",
            "/../Cargo.toml",
            "/vendor/../../Cargo.toml",
            "/.git/config",
            "/a b.mjs",
            "/a%2Fb",
            "/a\\b",
            "/图.mjs",
        ] {
            assert_eq!(asset_path(path), None, "{path:?}");
        }
    }

    #[test]
    fn text_files_declare_a_charset() {
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(
            content_type("app.mjs"),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(
            content_type("vendor/uplot.iife.min.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("style.css"), "text/css; charset=utf-8");
        // 认不出的扩展名：二进制流，不带字符集
        assert_eq!(content_type("no.something-new"), "application/octet-stream");
    }

    /// 集成测试（`crates/resguard/tests/web.rs`）里 `quoted_paths` 的同一条规则：源码里双引号
    /// 包着的站内路径（`/…` 开头，或 `./…` 换成 `/`）。不是普通路径字符的碎片不收——csv.mjs
    /// 里有带双引号的正则，按引号劈开会劈出 `/g, '` 这样的碎片。
    fn quoted_site_paths(source: &[u8]) -> Vec<String> {
        let text = String::from_utf8_lossy(source);
        let mut paths = Vec::new();
        for rest in text.split('"').skip(1).step_by(2) {
            let path = match rest.strip_prefix("./") {
                Some(name) => format!("/{name}"),
                None => rest.to_owned(),
            };
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_');
            if path.starts_with('/')
                && !path.starts_with("/api/")
                && path.chars().all(plain)
                && !paths.contains(&path)
            {
                paths.push(path);
            }
        }
        paths
    }

    /// 页面引到的每个站内路径，都必须在嵌入资源里有一字不差的键。不查文件系统、只比
    /// `Web::iter()` 给出的精确键名字符串：大小写不敏感的文件系统会把错的键也解析到对的
    /// 文件上（磁盘上是 `uPlot.*`、页面引用 `uplot.*`，macOS 上查得到，
    /// Linux（产品主平台）上就是 404）。
    #[test]
    fn every_path_the_page_quotes_is_an_exact_embedded_key() {
        let keys: Vec<String> = Web::iter().map(|key| key.into_owned()).collect();
        let mut quoted: Vec<String> = Vec::new();
        for key in &keys {
            // 只有页面与模块脚本会引用别的文件（集成测试 leads_somewhere 的同一条规则）
            if key != "index.html" && !key.ends_with(".mjs") {
                continue;
            }
            let source = Web::get(key).unwrap_or_else(|| panic!("{key} 应该取得到"));
            for path in quoted_site_paths(&source.data) {
                if !quoted.contains(&path) {
                    quoted.push(path);
                }
            }
        }
        // 抽取规则要是失效了，这条先红：页面至少引到样式、脚本与两个图表库文件
        assert!(quoted.len() >= 4, "从页面源码里认出的引用太少：{quoted:?}");
        for path in &quoted {
            let name = path.strip_prefix('/').unwrap_or(path);
            assert!(
                keys.iter().any(|key| key == name),
                "{path} 被页面引用，嵌入键里却没有一字不差的同名文件（小心大小写）：{keys:?}"
            );
        }
    }
}
