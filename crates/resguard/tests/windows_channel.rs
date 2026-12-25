//! Windows 通道端到端（规格 §4/§5/§7）：daemon 起在命名管道上，客户端全程可用；
//! worker 走真实路径（stdin 关闭即正常退出）；CTRL_BREAK 停止（规格 §8/D11）。
#![cfg(windows)]

mod support;

use std::time::Duration;

#[test]
fn daemon_and_client_meet_on_the_named_pipe() {
    let mut daemon = support::Daemon::start(support::QUIET);
    let client = daemon.client().expect("客户端连上命名管道");
    let status = client.status().unwrap();
    assert_eq!(
        (
            status.platform.os.as_str(),
            status.platform.maintenance.as_str()
        ),
        ("windows", "supported"),
        "{status:?}"
    );
    let (code, elapsed) = daemon.stop();
    assert_eq!(code, Some(0), "stderr：\n{}", daemon.stderr_text());
    assert!(
        elapsed < Duration::from_secs(2),
        "从 CTRL_BREAK 到退出用了 {elapsed:?}。stderr：\n{}",
        daemon.stderr_text()
    );

    // worker 是真实路径：stdin 一关（`.output()` 即如此）就正常退出，不产生负载
    let (code, stderr) = support::run_worker_to_exit();
    assert_eq!(code, Some(0), "{stderr}");
}
