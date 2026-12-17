//! `packaging/resguard.service`：规格 §6 定下的生命周期，与本计划有意挑选的加固选项。
//! 加固选项是挑过的——改它的人要同时改这里。
//!
//! 门控 unix：systemd 单元专项；Windows 的对应物在 daemon/service.rs 的单测与 Windows CI 作业（规格 §8 门控清单）。
#![cfg(unix)]

use std::path::PathBuf;

fn unit_text() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packaging/resguard.service");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读不到 {}：{e}", path.display()))
}

/// 单元文件里的设置项：`[小节]` 下的 `名字=值`。值两头的空白去掉，注释不算。
fn settings(text: &str) -> Vec<(String, String, String)> {
    let mut section = String::new();
    text.lines()
        .filter_map(|line| line.split('#').next())
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            match line
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
            {
                Some(name) => {
                    section = name.to_owned();
                    None
                }
                None => line.split_once('=').map(|(name, value)| {
                    (
                        section.clone(),
                        name.trim().to_owned(),
                        value.trim().to_owned(),
                    )
                }),
            }
        })
        .collect()
}

fn value_of(text: &str, section: &str, name: &str) -> Option<String> {
    settings(text)
        .into_iter()
        .find(|(s, n, _)| s == section && n == name)
        .map(|(_, _, value)| value)
}

fn service_names(text: &str) -> Vec<String> {
    settings(text)
        .into_iter()
        .filter(|(section, _, _)| section == "Service")
        .map(|(_, name, _)| name)
        .collect()
}

#[test]
fn the_lifecycle_is_what_the_spec_fixed() {
    let text = unit_text();
    assert_eq!(
        value_of(&text, "Service", "Type").as_deref(),
        Some("simple")
    );
    assert_eq!(
        value_of(&text, "Service", "Restart").as_deref(),
        Some("always")
    );
    assert_eq!(
        value_of(&text, "Service", "RestartSec").as_deref(),
        Some("2")
    );
    assert_eq!(
        value_of(&text, "Install", "WantedBy").as_deref(),
        Some("multi-user.target")
    );
}

#[test]
fn the_service_runs_the_daemon_subcommand_and_nothing_else() {
    let text = unit_text();
    assert_eq!(
        value_of(&text, "Service", "ExecStart").as_deref(),
        Some("/usr/local/bin/resguard daemon"),
        "L5：没有 --daemon 开关"
    );
}

#[test]
fn the_hardening_keeps_the_collector_and_the_workers_working() {
    let names = service_names(&unit_text());
    // 这四条会把 /proc 或 /run/user 藏起来，采集与双实例探测都会瞎
    for blind in ["ProtectHome", "PrivateUsers", "ProtectProc", "ProcSubset"] {
        assert!(
            !names.iter().any(|name| name == blind),
            "{blind} 会让采集器看不见它该看的东西"
        );
    }
    // 清空能力集会拿掉 CAP_SYS_NICE，worker 设不了 nice 10
    assert!(
        !names.iter().any(|name| name == "CapabilityBoundingSet"),
        "CapabilityBoundingSet 会让 worker 起不来"
    );
    // 以 root 运行是 D-19 的定案：不设 User
    assert!(
        !names.iter().any(|name| name == "User"),
        "系统实例的 socket 在 /run 下，只能由 root 建"
    );
    // RuntimeDirectory 会把 socket 挪到客户端不找的地方
    assert!(
        !names.iter().any(|name| name == "RuntimeDirectory"),
        "RuntimeDirectory 会挪走 socket"
    );
}

#[test]
fn the_hardening_that_costs_nothing_is_switched_on() {
    let text = unit_text();
    for name in [
        "NoNewPrivileges",
        "PrivateTmp",
        "PrivateDevices",
        "ProtectKernelTunables",
        "ProtectKernelModules",
        "ProtectControlGroups",
        "RestrictNamespaces",
        "LockPersonality",
        "MemoryDenyWriteExecute",
    ] {
        assert_eq!(
            value_of(&text, "Service", name).as_deref(),
            Some("yes"),
            "{name} 应为 yes"
        );
    }
    assert_eq!(
        value_of(&text, "Service", "ProtectSystem").as_deref(),
        Some("strict")
    );
    // 只用得到 Unix socket 与回环端口上的 TCP
    assert_eq!(
        value_of(&text, "Service", "RestrictAddressFamilies").as_deref(),
        Some("AF_UNIX AF_INET")
    );
}

#[test]
fn the_home_and_the_writable_paths_follow_from_the_defaults() {
    let text = unit_text();
    // 系统服务没有 HOME；库文件默认路径以 ~ 开头
    assert_eq!(
        value_of(&text, "Service", "Environment").as_deref(),
        Some("HOME=/var/lib/resguard")
    );
    assert_eq!(
        value_of(&text, "Service", "StateDirectory").as_deref(),
        Some("resguard")
    );
    // socket 与锁文件直接建在 /run 下
    assert_eq!(
        value_of(&text, "Service", "ReadWritePaths").as_deref(),
        Some("/run")
    );
    // 运行时修改写回 /etc/resguard/config.toml：目录要在启动时建出来，并且在 strict 下可写
    assert_eq!(
        value_of(&text, "Service", "ConfigurationDirectory").as_deref(),
        Some("resguard")
    );
}
