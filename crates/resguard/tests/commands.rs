//! README「命令」一节里的三个客户端命令，对着真的守护进程：`status`、`http`、`cleanup`。

mod support;

use std::process::{Command, Output};

use support::{free_address, http_request, Daemon, RuntimeEnv, QUIET};

/// 跑一次 `resguard <args…>`，客户端连到 `daemon` 的运行时位置（unix 目录；windows 对象基名）。
fn run(daemon: &Daemon, args: &[&str]) -> Output {
    run_in(daemon.runtime_env.clone(), args)
}

/// 同上，但隔离环境由调用方给定（「连不上守护进程」的用例用它指到一个空位置）。
fn run_in(runtime_env: RuntimeEnv, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_resguard"))
        .args(args)
        .env(runtime_env.key, &runtime_env.value)
        .output()
        .expect("启动 resguard")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// 回环地址 `listen` 上的 `/api/status`；没人监听或应答不是 200 时为 `None`。
fn status_over_http(listen: &str) -> Option<serde_json::Value> {
    let response = http_request(listen, "GET", "/api/status")?;
    (response.status == 200)
        .then(|| serde_json::from_slice(&response.body).ok())
        .flatten()
}

#[test]
fn schedule_commands_write_the_switch_and_status_describes_the_plan() {
    let daemon = Daemon::start(&format!(
        "{QUIET}[[schedule]]\nevery = \"2h\"\nduration = \"15m\"\nenabled = true # switch\n"
    ));
    for (arg, expected) in [("off", false), ("on", true)] {
        let output = run(&daemon.root, &["schedule", arg]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(stdout(&output).contains("every 2h"));
        let view = daemon.status().unwrap().schedule.unwrap();
        assert_eq!(view.enabled, expected);
        assert!(!view.overridden);
        let text = std::fs::read_to_string(&daemon.config_path).unwrap();
        assert!(
            text.contains(&format!("enabled = {expected} # switch")),
            "{text}"
        );
    }
    let output = run(&daemon.root, &["status"]);
    assert!(stdout(&output).contains("计划      every 2h"));
    let output = run(&daemon.root, &["status", "--json"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["schedule"]["duration_ms"], 900_000);
    let unplanned = Daemon::start(QUIET);
    let output = run(&unplanned.root, &["schedule", "on"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("schedule：未配置运行计划"));
}

#[test]
fn status_prints_the_state_and_json_is_machine_readable() {
    let daemon = Daemon::start(QUIET);
    let output = run(&daemon, &["status"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.starts_with("采样时间  20"), "{text}");
    assert!(text.contains("CPU       目标 30.0%"), "{text}");
    assert!(text.contains("控制已关闭"), "测试配置里控制是关的：{text}");
    assert!(text.contains("服务      存储 正常"), "{text}");

    let output = run(&daemon, &["status", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("--json 输出是合法 JSON");
    assert_eq!(json["control"]["target_cpu"], 30.0);
    assert_eq!(json["control"]["enabled"], false);
    assert!(
        json["snapshot"]["mem_total"].as_u64().unwrap() > 0,
        "{json}"
    );
    assert_eq!(json["http"]["enabled"], false);
}

#[test]
fn http_on_opens_the_port_and_off_closes_it() {
    let listen = free_address();
    let daemon = Daemon::start_with_http(QUIET, &listen);
    // 开：命令等到真的监听上才返回，顺带给出地址
    let output = run(&daemon, &["http", "on"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        stdout(&output).trim(),
        format!("HTTP 服务已开启：http://{listen}/")
    );
    assert_eq!(
        status_over_http(&listen).unwrap()["http"]["listening"],
        true
    );
    // 关：端口随即放开。开关两次都写回了配置文件（子计划 3 Task 31）：内存与文件一致
    let output = run(&daemon, &["http", "off"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "HTTP 服务已关闭");
    assert!(
        status_over_http(&listen).is_none(),
        "关了之后不该还有人监听"
    );
    let status = daemon.status().unwrap();
    assert_eq!(
        (status.http.enabled, status.http.overridden),
        (false, false),
        "开关写回了配置文件：内存与文件一致"
    );
    let text = std::fs::read_to_string(&daemon.config_path).unwrap();
    assert!(
        text.contains("http_enabled = false")
            && text.contains(&format!("http_listen = \"{listen}\"")),
        "写回只换了开关，监听地址那一行原样保留：{text}"
    );
}

#[test]
fn http_on_an_occupied_port_is_reported_as_not_listening() {
    // 先把这个地址占住
    let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let listen = squatter.local_addr().unwrap().to_string();
    let daemon = Daemon::start_with_http(QUIET, &listen);
    let output = run(&daemon, &["http", "on"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "没监听上算失败：{}",
        stdout(&output)
    );
    assert!(
        stderr(&output).contains("还没监听上"),
        "{}",
        stderr(&output)
    );
    // 开关本身拨过去了，也写回了配置文件：面板上看得出「开着，但没在监听」
    let status = daemon.wait_for(|status| status.http.enabled, "开关已打开");
    assert_eq!(
        (status.http.listening, status.http.overridden),
        (false, false)
    );
}

#[test]
fn cleanup_deletes_by_retention_and_rejects_a_bad_age() {
    let daemon = Daemon::start(QUIET);
    // 刚起的库：没有可清理的东西。不带参数时用配置里的保留期（默认 7 天）
    let output = run(&daemon, &["cleanup"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "没有可清理的数据（保留 7 天）");
    let output = run(&daemon, &["cleanup", "--older-than", "3"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "没有可清理的数据（保留 3 天）");
    // 越界的保留期由守护进程拒绝（L9 的范围）：命令把原因原样带出来
    let output = run(&daemon, &["cleanup", "--older-than", "0"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stderr(&output).trim(),
        "resguard: older_than_days：必须在 1–3650 之间"
    );
}

#[test]
fn without_a_daemon_every_command_fails_with_a_hint() {
    // 默认位置上真有实例在跑时，不能拿它做「连不上」的测试（unix 末位 socket；windows 系统管道）
    #[cfg(unix)]
    if std::os::unix::net::UnixStream::connect("/run/resguard.sock").is_ok() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    #[cfg(windows)]
    if std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(r"\\.\pipe\resguard")
        .is_ok()
    {
        eprintln!("跳过：默认命名管道上有实例在运行");
        return;
    }
    // 指到一个空的位置：unix 是临时目录，windows 是独占的对象基名
    let _dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let env = RuntimeEnv::for_dir(_dir.path());
    #[cfg(windows)]
    let env = RuntimeEnv::unique();
    let attempts: [&[&str]; 3] = [&["status"], &["http", "on"], &["cleanup"]];
    for args in attempts {
        let output = run_in(env.clone(), args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(
            stderr(&output).contains("连不上守护进程"),
            "{args:?}：{}",
            stderr(&output)
        );
    }
}
