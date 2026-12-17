//! 零配置直启（规格「开发环境零配置直启」）的集成用例：不传 `--config`、不手工建目录也能起，
//! 且启动信息说得出用了哪份配置。现有用例都显式传 `--config`，互不影响。

mod support;

use std::time::{Duration, Instant};

use support::QUIET;

/// 轮询 stderr 文件直到出现 `needle`；子进程退出即失败。返回整个 stderr 文本。
/// 后续任务（Task 3–5）新增的集成用例复用这个助手。
fn wait_for_stderr(
    stderr_path: &std::path::Path,
    needle: &str,
    child: &mut std::process::Child,
) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = std::fs::read_to_string(stderr_path).unwrap_or_default();
        if text.contains(needle) {
            return text;
        }
        if let Some(status) = child.try_wait().expect("查询子进程状态") {
            panic!("daemon 提前退出（{status}）。stderr：\n{text}");
        }
        assert!(
            Instant::now() < deadline,
            "10 秒内 stderr 没有出现「{needle}」。stderr：\n{text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn startup_says_which_config_file_it_uses() {
    // 显式 --config：打印的就是那个文件（现有脚手架总是显式传 --config）
    let daemon = support::Daemon::start(QUIET);
    let text = daemon.stderr_text();
    assert!(
        text.contains("使用配置文件"),
        "启动信息应说明用了哪份配置。stderr：\n{text}"
    );
    assert!(
        text.contains(daemon.config_path.display().to_string().as_str()),
        "打印的应是实际读取的文件。stderr：\n{text}"
    );
}
