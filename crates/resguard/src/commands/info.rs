//! `resguard -V/--info`：打印运行时信息后退出。
//! ① 版本与构建、② 主机在本机就能取到，始终打印；③ 实例三种情况（新版 / 未运行 / 版本过旧）
//! 都如实写明。渲染是纯函数（DTO → 文本），测试在下面。

use std::ffi::OsStr;
use std::fmt;
use std::process::ExitCode;

use resguard_api::info::{BuildInfo, InstanceInfo, RuntimeInfo};
use resguard_core::collector;
use resguard_core::collector::info::HostInfo;

use crate::client::{Client, ClientError};
use crate::fmt::bytes;
use crate::timefmt;

/// `-v` / `--version` 的一行；也是完整信息的第一行（本命令自己的版本）。
pub fn version_line() -> String {
    format!("resguard version: {}", env!("CARGO_PKG_VERSION"))
}

/// 打印完整运行时信息，退出码 0。主机信息的采集不会失败（取不到的字段带占位），
/// 守护进程不可达、版本过旧都如实写明后照常退出 0。
pub fn info(xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    let build = BuildInfo::current();
    let host = collector::info::collect();
    let instance = Client::connect(xdg_runtime_dir)
        .and_then(|client| client.info())
        .map(|RuntimeInfo { instance, .. }| instance);
    println!("{}", info_text(&build, &host, &instance));
    ExitCode::SUCCESS
}

/// 完整信息的文本：首行版本，随后 ①②③ 三组，每行「键: 值」；路径原样输出，可直接复制。
fn info_text(
    build: &BuildInfo,
    host: &HostInfo,
    instance: &Result<InstanceInfo, ClientError>,
) -> String {
    let mut lines = vec![version_line()];
    push_group(&mut lines, "版本与构建", build_lines(build));
    push_group(&mut lines, "主机", host_lines(host));
    push_group(
        &mut lines,
        "实例（守护进程）",
        instance_lines(build, instance),
    );
    lines.join("\n")
}

fn push_group(lines: &mut Vec<String>, title: &str, body: Vec<String>) {
    lines.push(String::new());
    lines.push(title.to_owned());
    lines.extend(body);
}

fn line(key: &str, value: impl fmt::Display) -> String {
    format!("  {key}: {value}")
}

/// `None` 渲染成「未知」：不留空、不编值。
fn known(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("未知")
}

fn shown<T: fmt::Display>(value: &Option<T>) -> String {
    value
        .as_ref()
        .map_or_else(|| "未知".to_owned(), ToString::to_string)
}

/// `std::env::consts::OS` 的人读形式；认不得的原样给出。
fn os_label(os: &str) -> &str {
    match os {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    }
}

fn build_lines(build: &BuildInfo) -> Vec<String> {
    vec![
        line("版本", &build.version),
        line("构建类型", &build.profile),
        line("目标", format!("{}（{}）", build.arch, os_label(&build.os))),
    ]
}

fn host_lines(host: &HostInfo) -> Vec<String> {
    let mut lines = vec![
        line("主机名", known(&host.hostname)),
        line("操作系统", os_line(host)),
        line("架构", &host.arch),
        line("CPU 型号", known(&host.cpu_model)),
        line("逻辑核数", host.cpu_logical),
        line("物理核数", shown(&host.cpu_physical)),
        line("物理内存", shown(&host.mem_total.map(bytes))),
    ];
    if host.ips.is_empty() {
        let reason = host
            .ips_unavailable
            .as_deref()
            .unwrap_or("没有发现非回环的 IP 地址");
        lines.push(line("IP 地址", format!("取不到（{reason}）")));
    } else {
        for ip in &host.ips {
            lines.push(line(&format!("IP 地址（{}）", ip.interface), &ip.address));
        }
    }
    lines
}

fn os_line(host: &HostInfo) -> String {
    match (&host.os_name, &host.kernel) {
        (Some(name), Some(kernel)) => format!("{name}（内核 {kernel}）"),
        (Some(name), None) => name.clone(),
        (None, Some(kernel)) => format!("未知（内核 {kernel}）"),
        (None, None) => "未知".to_owned(),
    }
}

fn instance_lines(build: &BuildInfo, instance: &Result<InstanceInfo, ClientError>) -> Vec<String> {
    match instance {
        Ok(info) => {
            let mut lines = vec![
                line("状态", "运行中"),
                line("版本", &info.version),
                line("构建类型", &info.profile),
                line("PID", info.pid),
                line("启动时间", timefmt::local(info.started_at_ms)),
                line("工作目录", known(&info.cwd)),
                line("运行时目录", runtime_dir_line(info)),
                line("Socket", &info.socket_path),
                line("配置文件", config_line(info)),
                line("HTTP 面板", http_line(&info.http)),
                line("数据目录", &info.data_dir),
                line("连接命令", connect_command(info)),
            ];
            if info.version != build.version {
                lines.push(line(
                    "注意",
                    format!(
                        "守护进程版本 {} 与本命令 {} 不同，可能是升级后没有重启",
                        info.version, build.version
                    ),
                ));
            }
            lines
        }
        Err(ClientError::Connect(message)) => vec![line("状态", "未运行"), line("原因", message)],
        Err(ClientError::Api(body)) if body.code == "not_found" => {
            vec![line("状态", "守护进程版本过旧，不支持运行时信息接口")]
        }
        Err(other) => vec![line("状态", "取不到"), line("原因", other)],
    }
}

fn runtime_dir_line(info: &InstanceInfo) -> String {
    if info.runtime_dir_is_fallback {
        format!("{}（回退，$XDG_RUNTIME_DIR 没设）", info.runtime_dir)
    } else {
        info.runtime_dir.clone()
    }
}

fn config_line(info: &InstanceInfo) -> String {
    match &info.config_path {
        Some(path) => format!("{path}（{}）", info.config_source),
        None => "无（内置默认值）".to_owned(),
    }
}

fn http_line(http: &resguard_api::proto::HttpView) -> String {
    let mut text = if !http.enabled {
        "关闭".to_owned()
    } else if http.listening {
        format!("开（{}，监听中）", http.listen)
    } else {
        format!("开（{}，没在监听：端口被占用？）", http.listen)
    };
    if http.overridden {
        text.push_str("，修改未写回");
    }
    text
}

fn shell_quote(value: &str) -> String {
    if value
        .chars()
        .all(|char| char.is_ascii_alphanumeric() || "_./:@%+=,-".contains(char))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// 给用户的一句怎么进这个实例的 TUI：回退目录不用带环境变量前缀。
fn connect_command(info: &InstanceInfo) -> String {
    if info.runtime_dir_is_fallback {
        "resguard tui".to_owned()
    } else {
        format!(
            "XDG_RUNTIME_DIR={} resguard tui",
            shell_quote(&info.runtime_dir)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resguard_api::info::RuntimeInfo;
    use resguard_api::proto::{ErrorBody, HttpView};
    use resguard_core::collector::info::IpAddress;

    fn fixture_host() -> HostInfo {
        HostInfo {
            hostname: Some("mac-mini".into()),
            os_name: Some("macOS 15.3.1".into()),
            kernel: Some("Darwin 24.3.0".into()),
            arch: "aarch64".into(),
            cpu_model: Some("Apple M2 Pro".into()),
            cpu_logical: 10,
            cpu_physical: Some(10),
            mem_total: Some(32 << 30),
            ips: vec![IpAddress {
                interface: "en0".into(),
                address: "192.168.1.5".into(),
            }],
            ips_unavailable: None,
        }
    }

    fn fixture_instance() -> InstanceInfo {
        InstanceInfo {
            version: "0.3.0".into(),
            profile: "debug".into(),
            pid: 1234,
            started_at_ms: 1_766_000_000_000,
            cwd: Some("/repo".into()),
            runtime_dir: "/tmp/rg".into(),
            runtime_dir_is_fallback: false,
            socket_path: "/tmp/rg/resguard.sock".into(),
            config_path: Some("/repo/conf/resguard.runtime.toml".into()),
            config_source: "项目级运行时副本".into(),
            http: HttpView {
                enabled: true,
                listen: "127.0.0.1:7789".into(),
                listening: true,
                overridden: false,
            },
            data_dir: "/repo/var/data".into(),
        }
    }

    fn fixture_build() -> BuildInfo {
        BuildInfo {
            version: "0.3.0".into(),
            profile: "debug".into(),
            arch: "aarch64".into(),
            os: "macos".into(),
        }
    }

    #[test]
    fn a_live_daemon_prints_three_groups_with_every_key() {
        let text = info_text(&fixture_build(), &fixture_host(), &Ok(fixture_instance()));
        assert_eq!(
            text.lines().next(),
            Some(format!("resguard version: {}", env!("CARGO_PKG_VERSION")).as_str()),
            "首行是版本行"
        );
        assert!(text.contains("版本与构建\n  版本: 0.3.0"), "{text}");
        assert!(text.contains("主机\n  主机名: mac-mini"), "{text}");
        assert!(text.contains("实例（守护进程）\n  状态: 运行中"), "{text}");
        for fragment in [
            "构建类型: debug",
            "目标: aarch64（macOS）",
            "操作系统: macOS 15.3.1（内核 Darwin 24.3.0）",
            "架构: aarch64",
            "CPU 型号: Apple M2 Pro",
            "逻辑核数: 10",
            "物理核数: 10",
            "物理内存: 32.0 GiB",
            "IP 地址（en0）: 192.168.1.5",
            "PID: 1234",
            "启动时间: ",
            "工作目录: /repo",
            "运行时目录: /tmp/rg",
            "Socket: /tmp/rg/resguard.sock",
            "配置文件: /repo/conf/resguard.runtime.toml（项目级运行时副本）",
            "HTTP 面板: 开（127.0.0.1:7789，监听中）",
            "数据目录: /repo/var/data",
            "连接命令: XDG_RUNTIME_DIR=/tmp/rg resguard tui",
        ] {
            assert!(text.contains(fragment), "缺「{fragment}」：\n{text}");
        }
        assert!(!text.contains("注意:"), "版本一致时没有提示：{text}");
    }

    #[test]
    fn a_version_mismatch_adds_the_upgrade_hint() {
        let mut instance = fixture_instance();
        instance.version = "0.2.0".into();
        let text = info_text(&fixture_build(), &fixture_host(), &Ok(instance));
        assert!(
            text.contains("注意: 守护进程版本 0.2.0 与本命令 0.3.0 不同，可能是升级后没有重启"),
            "{text}"
        );
    }

    #[test]
    fn an_unreachable_daemon_says_not_running_with_the_tried_sockets() {
        let error = ClientError::Connect(
            "连不上守护进程（尝试过 /tmp/rg/resguard.sock、/run/resguard.sock）。守护进程没在运行？"
                .into(),
        );
        let text = info_text(&fixture_build(), &fixture_host(), &Err(error));
        assert!(
            text.contains(&format!(
                "resguard version: {}",
                env!("CARGO_PKG_VERSION")
            )),
            "①② 照常打印：{text}"
        );
        assert!(text.contains("状态: 未运行"), "{text}");
        assert!(
            text.contains(
                "原因: 连不上守护进程（尝试过 /tmp/rg/resguard.sock、/run/resguard.sock）"
            ),
            "{text}"
        );
    }

    #[test]
    fn an_old_daemon_gets_the_too_old_wording() {
        let error = ClientError::Api(ErrorBody {
            code: "not_found".into(),
            message: "没有这个路径".into(),
            field: String::new(),
        });
        let text = info_text(&fixture_build(), &fixture_host(), &Err(error));
        assert!(
            text.contains("状态: 守护进程版本过旧，不支持运行时信息接口"),
            "{text}"
        );
    }

    #[test]
    fn other_errors_are_reported_with_their_reason() {
        let error = ClientError::Protocol("HTTP 500：炸了".into());
        let text = info_text(&fixture_build(), &fixture_host(), &Err(error));
        assert!(text.contains("状态: 取不到"), "{text}");
        assert!(text.contains("原因: HTTP 500：炸了"), "{text}");
    }

    #[test]
    fn the_fallback_runtime_dir_is_marked_and_the_connect_command_stays_plain() {
        let mut instance = fixture_instance();
        instance.runtime_dir = "/run".into();
        instance.runtime_dir_is_fallback = true;
        instance.config_path = None;
        instance.config_source = "内置默认值".into();
        instance.http.enabled = false;
        let text = info_text(&fixture_build(), &fixture_host(), &Ok(instance));
        assert!(
            text.contains("运行时目录: /run（回退，$XDG_RUNTIME_DIR 没设）"),
            "{text}"
        );
        assert!(text.contains("配置文件: 无（内置默认值）"), "{text}");
        assert!(text.contains("HTTP 面板: 关闭"), "{text}");
        assert!(
            text.contains("连接命令: resguard tui") && !text.contains("XDG_RUNTIME_DIR="),
            "回退目录不带环境变量前缀：{text}"
        );
    }

    #[test]
    fn the_connect_command_quotes_a_runtime_dir_that_needs_shell_quoting() {
        let mut instance = fixture_instance();
        instance.runtime_dir = "/tmp/rare dir".into();
        let text = info_text(&fixture_build(), &fixture_host(), &Ok(instance));
        assert!(
            text.contains("连接命令: XDG_RUNTIME_DIR='/tmp/rare dir' resguard tui"),
            "{text}"
        );
    }

    #[test]
    fn unknown_fields_say_unknown_and_missing_ips_say_why() {
        let host = HostInfo::default();
        let text = info_text(&fixture_build(), &host, &Ok(fixture_instance()));
        for fragment in [
            "主机名: 未知",
            "操作系统: 未知",
            "CPU 型号: 未知",
            "物理核数: 未知",
            "物理内存: 未知",
        ] {
            assert!(text.contains(fragment), "缺「{fragment}」：\n{text}");
        }
        assert!(
            text.contains("IP 地址: 取不到（"),
            "默认的 HostInfo 没有地址也要说明：\n{text}"
        );
    }

    #[test]
    fn a_written_back_http_state_gets_the_unsaved_note() {
        let mut instance = fixture_instance();
        instance.http.overridden = true;
        let text = info_text(&fixture_build(), &fixture_host(), &Ok(instance));
        assert!(
            text.contains("HTTP 面板: 开（127.0.0.1:7789，监听中），修改未写回"),
            "{text}"
        );
    }

    #[test]
    fn the_version_line_matches_the_dash_v_output() {
        assert_eq!(
            version_line(),
            format!("resguard version: {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn the_runtime_info_dto_shape_round_trips() {
        // 端点应答与本地渲染共用一套字段：JSON 往返不丢
        let info = RuntimeInfo {
            build: fixture_build(),
            host: fixture_host(),
            instance: fixture_instance(),
        };
        let back: RuntimeInfo =
            serde_json::from_str(&serde_json::to_string(&info).unwrap()).unwrap();
        assert_eq!(back, info);
    }
}
