//! `GET /metrics` 对着真的守护进程：HTTP 开关与端点同生同灭，输出过得了严格解析器，
//! 值与 `/api/status` 同源；别的方法是 405。

mod support;

use resguard_api::metrics::{parse_exposition, Family, CONTENT_TYPE};
use support::{cli, free_address, http_request, Daemon, QUIET};

fn family_of<'a>(families: &'a [Family], name: &str) -> &'a Family {
    families
        .iter()
        .find(|family| family.name == name)
        .unwrap_or_else(|| panic!("缺组 {name}"))
}

#[test]
fn metrics_live_and_die_with_the_http_switch() {
    let listen = free_address();
    let daemon = Daemon::start_with_http(QUIET, &listen);
    // HTTP 还没开：端口上没有东西，/metrics 自然不可达
    assert!(
        http_request(&listen, "GET", "/metrics").is_none(),
        "HTTP 关着时 /metrics 不该可达"
    );
    let output = cli(&daemon.root, &["http", "on"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // 方法与响应头
    let message = http_request(&listen, "GET", "/metrics").expect("有应答");
    assert_eq!(message.status, 200);
    assert_eq!(message.header("content-type"), Some(CONTENT_TYPE));
    let post = http_request(&listen, "POST", "/metrics").expect("有应答");
    assert_eq!(post.status, 405);

    // 全文过严格解析器，值与 /api/status 同源
    let text = String::from_utf8(message.body).expect("正文是 UTF-8");
    let families = parse_exposition(&text).expect("展示文本过严格解析器");
    let status = daemon.status().expect("socket 还连得上");
    let snapshot = status.snapshot.expect("启动后已有采样");
    let value_of = |name: &str| family_of(&families, name).samples[0].value;
    assert_eq!(
        value_of("resguard_cpu_total_percent"),
        f64::from(snapshot.cpu_total)
    );
    assert_eq!(
        value_of("resguard_memory_used_bytes"),
        snapshot.mem_used as f64
    );
    assert_eq!(
        value_of("resguard_memory_available_bytes"),
        snapshot.mem_available as f64
    );
    assert_eq!(
        value_of("resguard_self_load_worker"),
        f64::from(snapshot.load_worker)
    );
    let cores = family_of(&families, "resguard_cpu_core_percent");
    assert_eq!(cores.samples.len(), snapshot.cpu_cores.len());
    for sample in &cores.samples {
        assert!((0.0..=100.0).contains(&sample.value), "{}", sample.value);
    }
    assert!(
        (0.0..=100.0).contains(&value_of("resguard_cpu_total_percent")),
        "整机 CPU 超出值域"
    );

    // QUIET 配置：控制与内存维持都关了，计划没配置
    assert_eq!(value_of("resguard_control_enabled"), 0.0);
    assert!(
        families
            .iter()
            .all(|family| family.name != "resguard_schedule_enabled"),
        "没有计划时这组该省略"
    );
    // 版本来自守护进程的构建事实，与测试二进制同一个 workspace 版本
    assert_eq!(
        family_of(&families, "resguard_build_info").samples[0].labels[0].1,
        env!("CARGO_PKG_VERSION")
    );

    // 关掉 HTTP：监听器整体拆除，/metrics 随之不可达
    let output = cli(&daemon.root, &["http", "off"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    daemon.wait_for(|status| !status.http.listening, "HTTP 监听拆除");
    assert!(
        http_request(&listen, "GET", "/metrics").is_none(),
        "HTTP 关掉后 /metrics 不该再可达"
    );
}
