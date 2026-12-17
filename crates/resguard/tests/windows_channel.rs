//! Windows 通道端到端（规格 §4/§5/§7）：daemon 起在命名管道上，客户端全程可用；
//! 维持拒启与 worker 拒启都在本平台真实生效；CTRL_BREAK 停止（规格 §8/D11）。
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
        ("windows", "unsupported"),
        "{status:?}"
    );
    let (code, elapsed) = daemon.stop();
    assert_eq!(code, Some(0), "stderr：\n{}", daemon.stderr_text());
    assert!(
        elapsed < Duration::from_secs(2),
        "从 CTRL_BREAK 到退出用了 {elapsed:?}。stderr：\n{}",
        daemon.stderr_text()
    );

    // 拒启规则（Task 9）：control.enabled = true 的配置在本平台拒绝启动
    let refused = support::StandaloneConfig::with_control_enabled();
    let stderr = support::spawn_refused(refused.path());
    assert!(stderr.contains("不支持负载维持"), "{stderr}");

    // worker 拒启（Task 8）：负载维持子系统在本平台不运行
    let (code, stderr) = support::run_worker_to_exit();
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("不支持"), "{stderr}");
}
