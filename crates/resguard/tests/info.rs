//! `GET /api/info` 的集成用例：对着真的守护进程，Unix socket 与 HTTP 各取一次；
//! 字段与夹具对得上；非 GET 回答 405。

mod support;

use resguard_api::proto::{HttpPatch, Patch};
use support::{free_address, http_request, Daemon, QUIET};

#[test]
fn the_socket_endpoint_answers_the_instance_facts() {
    let daemon = Daemon::start(QUIET);
    let info = daemon.client().unwrap().info().unwrap();
    // ① 版本与本测试连的是同一个包
    assert_eq!(info.build.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(info.instance.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(info.build.profile, "debug", "测试跑的是 debug 构建");
    // ③ 装配事实与夹具一致
    assert!(info.instance.pid > 0);
    assert!(
        info.instance.started_at_ms > 0,
        "启动时刻是真实时钟：{}",
        info.instance.started_at_ms
    );
    assert_eq!(
        info.instance.config_path.as_deref(),
        Some(daemon.config_path.to_string_lossy().as_ref()),
        "配置文件路径与夹具一致"
    );
    assert_eq!(
        info.instance.config_source, "--config 指定",
        "夹具总是显式给 --config"
    );
    // 运行时目录：unix 是夹具目录；Windows 第一步没有运行时目录——本地通道是命名管道，
    // 挂在全局 \\.\pipe\ 命名空间下，回填的就是管道根（两边都不是回退）
    #[cfg(unix)]
    {
        assert_eq!(
            info.instance.runtime_dir,
            daemon.root.to_string_lossy(),
            "运行时目录就是夹具目录，不是回退"
        );
        assert!(!info.instance.runtime_dir_is_fallback);
    }
    #[cfg(windows)]
    {
        assert_eq!(info.instance.runtime_dir, r"\\.\pipe\");
        assert!(!info.instance.runtime_dir_is_fallback);
    }
    assert_eq!(info.instance.socket_path, daemon.socket.to_string_lossy());
    // data_dir 取自配置里的 store 路径（夹具按 TOML 习惯写成正斜杠形态）：两边同形态比对
    assert_eq!(
        info.instance.data_dir,
        daemon.root.to_string_lossy().replace('\\', "/")
    );
    assert!(!info.instance.http.enabled, "夹具把 HTTP 关着");
    // ② 主机不变量（不依赖本机网卡情况）
    assert!(info.host.cpu_logical >= 1);
    assert!(info.host.mem_total.unwrap_or(0) > 0);
    if info.host.ips.is_empty() {
        assert!(info.host.ips_unavailable.is_some(), "没有地址时要说明原因");
    }
}

#[test]
fn the_http_endpoint_answers_the_same_facts_and_other_methods_are_405() {
    let listen = free_address();
    let daemon = Daemon::start_with_http(QUIET, &listen);
    // 经 socket 拨开 HTTP（不落子进程）：配置文件里的开关是关的，开完等它真的监听
    daemon
        .client()
        .unwrap()
        .set_http(&HttpPatch {
            enabled: Patch::Set(Some(true)),
        })
        .unwrap();
    daemon.wait_for(|status| status.http.listening, "在测试挑的端口上监听");

    let message = http_request(&listen, "GET", "/api/info").expect("HTTP 取 /api/info");
    assert_eq!(message.status, 200);
    let json: serde_json::Value = serde_json::from_slice(&message.body).unwrap();
    assert_eq!(
        json["instance"]["config_path"],
        daemon.config_path.to_string_lossy().as_ref()
    );
    assert!(
        json["instance"]["pid"].as_u64().unwrap_or(0) > 0,
        "{}",
        json["instance"]["pid"]
    );
    assert!(
        json["host"]["cpu_logical"].as_u64().unwrap_or(0) >= 1,
        "{}",
        json["host"]["cpu_logical"]
    );
    // 非 GET：405，HTTP 与 socket 一致
    for method in ["PUT", "POST"] {
        let message = http_request(&listen, method, "/api/info").expect(method);
        assert_eq!(message.status, 405, "{method}");
        let body: serde_json::Value = serde_json::from_slice(&message.body).unwrap();
        assert_eq!(body["code"], "method_not_allowed");
    }
    let response = daemon
        .client()
        .unwrap()
        .request("PUT", "/api/info", Some("{}"))
        .unwrap();
    assert_eq!(response.status, 405);
}
