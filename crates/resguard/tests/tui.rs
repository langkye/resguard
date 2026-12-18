//! `resguard tui` 的入口：连不上守护进程、或 stdout 不是终端时，说清楚原因，退出码 1。
//! 面板画在真终端上的样子没法自动测（见子计划 4 的执行约定）；循环的逻辑在 `tui::run` 的单元测试里。

mod support;

use std::process::{Command, Output};

use support::{Daemon, RuntimeEnv, QUIET};

fn tui(runtime_env: &RuntimeEnv) -> Output {
    Command::new(env!("CARGO_BIN_EXE_resguard"))
        .arg("tui")
        .env(runtime_env.key, &runtime_env.value)
        .output()
        .expect("启动 resguard")
}

#[test]
fn without_a_daemon_tui_explains_and_exits() {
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
    let output = tui(&env);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("连不上守护进程"), "{stderr}");
    assert!(output.stdout.is_empty(), "没进面板，stdout 不该有输出");
}

#[test]
fn tui_refuses_to_draw_into_a_piped_stdout() {
    // 守护进程在跑，但 stdout 不是终端（测试里它是一根管道）
    let daemon = Daemon::start(QUIET);
    let output = tui(&daemon.runtime_env);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("stdout 不是终端"), "{stderr}");
    assert!(output.stdout.is_empty(), "{output:?}");
}
