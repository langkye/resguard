use std::process::Command;

#[test]
fn version_flag_prints_name_and_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .arg("--version")
        .output()
        .expect("启动 resguard");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("stdout 是 UTF-8");
    assert_eq!(
        stdout.trim(),
        format!("resguard {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn help_lists_the_daemon_and_hides_internal_switches() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .arg("--help")
        .output()
        .expect("启动 resguard");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("daemon"), "{text}");
    assert!(!text.contains("worker"), "内部子命令不在帮助里：{text}");
    assert!(
        !text.contains("--daemon"),
        "L5：守护进程是子命令，没有 --daemon 开关：{text}"
    );
}

#[test]
fn help_lists_the_client_commands() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .arg("--help")
        .output()
        .expect("启动 resguard");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    for name in ["daemon", "status", "http", "cleanup", "tui"] {
        assert!(text.contains(name), "{name} 应该出现在帮助里：{text}");
    }
}
