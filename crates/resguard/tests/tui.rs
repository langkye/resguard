//! `resguard tui` 的入口：连不上守护进程、或 stdout 不是终端时，说清楚原因，退出码 1。
//! 面板画在真终端上的样子没法自动测（见子计划 4 的执行约定）；循环的逻辑在 `tui::run` 的单元测试里。

mod support;

use std::path::Path;
use std::process::{Command, Output};

use support::{Daemon, QUIET};

fn tui(runtime_dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_resguard"))
        .arg("tui")
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .output()
        .expect("启动 resguard")
}

#[test]
fn without_a_daemon_tui_explains_and_exits() {
    // 客户端最后还会去试 /run/resguard.sock。那上面真有实例在跑时不能拿它做「连不上」的测试
    if std::os::unix::net::UnixStream::connect("/run/resguard.sock").is_ok() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let output = tui(dir.path());
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("连不上守护进程"), "{stderr}");
    assert!(output.stdout.is_empty(), "没进面板，stdout 不该有输出");
}

#[test]
fn tui_refuses_to_draw_into_a_piped_stdout() {
    // 守护进程在跑，但 stdout 不是终端（测试里它是一根管道）
    let daemon = Daemon::start(QUIET);
    let output = tui(&daemon.root);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("stdout 不是终端"), "{stderr}");
    assert!(output.stdout.is_empty(), "{output:?}");
}
