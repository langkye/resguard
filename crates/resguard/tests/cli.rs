use std::path::Path;
use std::process::Command;

fn run(args: &[&str], runtime_dir: Option<&Path>) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_resguard"));
    command.args(args);
    if let Some(dir) = runtime_dir {
        command.env("XDG_RUNTIME_DIR", dir);
    }
    let out = command.output().expect("启动 resguard");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn version_flags_print_the_version_line_and_exit_zero() {
    for flag in ["-v", "--version"] {
        let (code, stdout, stderr) = run(&[flag], None);
        assert_eq!(code, 0, "{flag}：{stderr}");
        assert_eq!(
            stdout.trim(),
            format!("resguard version: {}", env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
    }
}

/// 回退目录 `/run/resguard.sock` 上有实例在跑时，拿它做不了「连不上」的用例（TUI 测试同款守卫）。
fn fallback_socket_is_free() -> bool {
    std::os::unix::net::UnixStream::connect("/run/resguard.sock").is_err()
}

#[test]
fn full_info_prints_and_exits_zero_without_a_daemon() {
    if !fallback_socket_is_free() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (code, stdout, stderr) = run(&["-V"], Some(dir.path()));
    assert_eq!(code, 0, "守护进程不在也要退出 0：{stderr}");
    assert!(
        stdout.starts_with(&format!("resguard version: {}", env!("CARGO_PKG_VERSION"))),
        "{stdout}"
    );
    for fragment in [
        "版本与构建",
        "主机",
        "实例（守护进程）",
        "状态: 未运行",
        "尝试过",
    ] {
        assert!(stdout.contains(fragment), "缺「{fragment}」：\n{stdout}");
    }
}

#[test]
fn tui_info_matches_the_global_v_output() {
    if !fallback_socket_is_free() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (v_code, v_out, _v_err) = run(&["-V"], Some(dir.path()));
    let (t_code, t_out, t_err) = run(&["tui", "--info"], Some(dir.path()));
    assert_eq!(v_code, 0);
    assert_eq!(t_code, 0, "{t_err}");
    assert_eq!(
        v_out, t_out,
        "`resguard tui --info` 与 `resguard -V` 逐字相同"
    );
    // `tui -V` 是同一条路
    let (tv_code, tv_out, _) = run(&["tui", "-V"], Some(dir.path()));
    assert_eq!(tv_code, 0);
    assert_eq!(tv_out, v_out);
}

#[test]
fn giving_both_v_and_v_is_a_usage_error() {
    let (code, stdout, stderr) = run(&["-v", "-V"], None);
    assert_eq!(code, 2, "用法错误退出码 2");
    assert!(stdout.is_empty(), "错误走 stderr：{stdout}");
    assert!(!stderr.is_empty());
}

#[test]
fn no_args_prints_help_to_stderr_and_exits_two() {
    let (code, stdout, stderr) = run(&[], None);
    assert_eq!(code, 2, "与现状一致：退出码 2");
    assert!(stdout.is_empty(), "帮助走 stderr：{stdout}");
    assert!(stderr.contains("Usage:"), "{stderr}");
    assert!(stderr.contains("Commands:"), "{stderr}");
}

#[test]
fn help_lists_the_new_flags() {
    let (_, stdout, _) = run(&["--help"], None);
    assert!(stdout.contains("-v, --version"), "{stdout}");
    assert!(stdout.contains("-V, --info"), "{stdout}");
    let (_, tui_help, _) = run(&["tui", "--help"], None);
    assert!(tui_help.contains("-V, --info"), "{tui_help}");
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
