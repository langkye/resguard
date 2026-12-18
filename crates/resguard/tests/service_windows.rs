//! Windows 服务化集成（规格 §5、计划 Task 10 收尾门）：install 真·注册进 SCM、
//! uninstall 真·删除。不启动服务——`service run` 之后的稳态行为（Event Log、写回、
//! 开机自启）属真机清单。SCM 是平台件，仅 Windows。

#![cfg(windows)]

use std::process::Command;

use windows_service::service::ServiceAccess;
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

const SERVICE_NAME: &str = "resguard";

/// 临时合法配置：预检要求解析 + 校验 + 平台规则全过——两个维持开关都得显式关
/// （只写 [control] 时 memory.enabled 走默认开启，Windows 的平台规则会拒）。
/// 内容与 fixture 测试钉住的空模板变换结果一致，每个平台都解析。
fn standalone_config(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        "[control]\nenabled = false\n\n[memory]\nenabled = false\n",
    )
    .unwrap();
    path
}

/// 起 CLI 子进程跑一条 `service` 子命令，成功回输出、失败回输出并带退出码。
fn run_service(arguments: &[&str]) -> Result<String, String> {
    let output = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .args(arguments)
        .output()
        .map_err(|e| format!("起不了 CLI：{e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if output.status.success() {
        Ok(text)
    } else {
        Err(format!("退出码 {:?}：{text}", output.status.code()))
    }
}

/// SCM 里此刻有没有这个服务。
fn service_exists(name: &str) -> bool {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .and_then(|manager| manager.open_service(name, ServiceAccess::QUERY_STATUS))
        .is_ok()
}

#[test]
fn install_registers_the_service_and_uninstall_removes_it() {
    let dir = tempfile::tempdir().unwrap();
    let config = standalone_config(dir.path());

    // 上轮残留先清掉（首跑没有这个服务，失败忽略）
    let _ = run_service(&["service", "uninstall"]);

    run_service(&[
        "service",
        "install",
        "--config",
        &config.display().to_string(),
    ])
    .unwrap_or_else(|error| panic!("install 应成功：{error}"));
    assert!(
        service_exists(SERVICE_NAME),
        "install 后 SCM 里应有 {SERVICE_NAME} 服务"
    );

    run_service(&["service", "uninstall"])
        .unwrap_or_else(|error| panic!("uninstall 应成功：{error}"));
    assert!(
        !service_exists(SERVICE_NAME),
        "uninstall 后 SCM 里不应再有 {SERVICE_NAME} 服务"
    );
}
