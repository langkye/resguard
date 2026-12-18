//! 内嵌网页对着真的守护进程：开了 HTTP，页面引到的每个文件都拿得到，带对了响应头。

mod support;

use std::process::{Command, Output};

use resguard_api::http1::Message;
use resguard_api::web::CONTENT_SECURITY_POLICY;
use support::{free_address, http_request, Daemon, QUIET};

/// 跑一次 `resguard <args…>`，客户端连到 `daemon` 的运行时位置（unix 目录；windows 对象基名）。
fn run(daemon: &Daemon, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_resguard"))
        .args(args)
        .env(daemon.runtime_env.key, &daemon.runtime_env.value)
        .output()
        .expect("启动 resguard")
}

/// `source` 里用双引号写着的站内路径：HTML 里是 `src="/…"`、`href="/…"`，模块里是 `from "./…"`。
/// 都换成以 `/` 开头。API 的路径（`/api/…`）不是文件，跳过；不是普通路径字符的也不收——
/// 模块里会有带双引号的正则（csv.mjs 的 CSV 转义），按引号劈开会劈出 `/g, '` 这样的碎片。
fn quoted_paths(source: &[u8]) -> Vec<String> {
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

/// 这个文件里还会引到别的文件：只有页面与模块脚本会。
fn leads_somewhere(path: &str) -> bool {
    path == "/" || path.ends_with(".mjs")
}

#[test]
fn every_file_the_page_reaches_for_is_served_over_http() {
    let listen = free_address();
    let daemon = Daemon::start_with_http(QUIET, &listen);
    // HTTP 开着之前没有网页
    assert!(http_request(&listen, "GET", "/").is_none());
    let output = run(&daemon, &["http", "on"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // 从页面出发，把页面引到的文件、以及模块再引到的模块都取一遍
    let mut queue = vec!["/".to_owned()];
    let mut fetched: Vec<(String, Message)> = Vec::new();
    while let Some(path) = queue.pop() {
        if fetched.iter().any(|(done, _)| *done == path) {
            continue;
        }
        let message =
            http_request(&listen, "GET", &path).unwrap_or_else(|| panic!("{path} 没有应答"));
        assert_eq!(message.status, 200, "{path}");
        assert_eq!(
            message.header("x-content-type-options"),
            Some("nosniff"),
            "{path}"
        );
        if leads_somewhere(&path) {
            queue.extend(quoted_paths(&message.body));
        }
        fetched.push((path, message));
    }
    let message_of = |path: &str| {
        fetched
            .iter()
            .find(|(done, _)| done == path)
            .map(|(_, message)| message)
    };

    let page = message_of("/").expect("取到了页面");
    assert_eq!(
        page.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        page.header("content-security-policy"),
        Some(CONTENT_SECURITY_POLICY)
    );
    assert!(
        page.body.starts_with(b"<!doctype html>"),
        "{}",
        String::from_utf8_lossy(&page.body)
    );

    for (path, content_type) in [
        ("/app.mjs", "application/javascript; charset=utf-8"),
        (
            "/vendor/uplot.iife.min.js",
            "text/javascript; charset=utf-8",
        ),
        ("/style.css", "text/css; charset=utf-8"),
        ("/vendor/uplot.min.css", "text/css; charset=utf-8"),
    ] {
        let message = message_of(path).unwrap_or_else(|| panic!("页面没有引到 {path}"));
        assert_eq!(message.header("content-type"), Some(content_type), "{path}");
        assert!(!message.body.is_empty(), "{path}");
    }
    // 模块脚本一层层引到的：最底下的 model 也到了浏览器
    let mut names: Vec<&str> = fetched.iter().map(|(path, _)| path.as_str()).collect();
    names.sort_unstable();
    for name in [
        "/api.mjs",
        "/chart.mjs",
        "/cores.mjs",
        "/csv.mjs",
        "/dom.mjs",
        "/latest.mjs",
        "/model.mjs",
        "/view.mjs",
    ] {
        assert!(names.contains(&name), "{name} 没被引到：{names:?}");
    }

    // 没有的路径是 404；API 还在原处
    let missing = http_request(&listen, "GET", "/nope").expect("有应答");
    assert_eq!(missing.status, 404);
    let api = http_request(&listen, "GET", "/api/status").expect("有应答");
    assert_eq!(api.status, 200);
}

/// 标签页图标按 design 源文件的字节原样给出：ico 兜底与两张 png，各自的 Content-Type
/// 与正文都对得上源文件（`web/` 里的是拷贝，源在 `design/logo/final/favicon/`）。
#[test]
fn favicon_paths_serve_the_source_bytes_with_icon_types() {
    let listen = free_address();
    let daemon = Daemon::start_with_http(QUIET, &listen);
    let output = run(&daemon.root, &["http", "on"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    for (path, content_type, source) in [
        (
            "/favicon.ico",
            "image/x-icon",
            include_bytes!("../../../design/logo/final/favicon/favicon.ico").as_slice(),
        ),
        (
            "/favicon-16.png",
            "image/png",
            include_bytes!("../../../design/logo/final/favicon/favicon-16.png").as_slice(),
        ),
        (
            "/favicon-32.png",
            "image/png",
            include_bytes!("../../../design/logo/final/favicon/favicon-32.png").as_slice(),
        ),
    ] {
        let message =
            http_request(&listen, "GET", path).unwrap_or_else(|| panic!("{path} 没有应答"));
        assert_eq!(message.status, 200, "{path}");
        assert_eq!(message.header("content-type"), Some(content_type), "{path}");
        assert_eq!(message.body, source, "{path} 的字节与 design 源文件不一致");
    }
}
