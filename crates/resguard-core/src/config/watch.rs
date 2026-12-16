//! 配置文件监听（L3 的后半）：目录里一旦有动静，等它静默一小段时间再回调一次。
//! 内容是否真的变了由 `reload::ReloadGate` 判断，这里不做。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::time::{Duration, Instant};

use notify::Watcher as _;

/// 去抖线程的轮询间隔：既要按时检查静默窗口，也要及时看到停止标志。
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// 去抖状态：每来一个事件，静默计时重新开始；静默满一个窗口才算一次变化。
#[derive(Debug)]
pub struct Debounce {
    quiet: Duration,
    deadline: Option<Instant>,
}

impl Debounce {
    pub fn new(quiet: Duration) -> Self {
        Self {
            quiet,
            deadline: None,
        }
    }

    /// 收到一个事件。
    pub fn event(&mut self, now: Instant) {
        self.deadline = Some(now + self.quiet);
    }

    /// 到点检查：静默满一个窗口则触发，并把状态清零。
    pub fn fire(&mut self, now: Instant) -> bool {
        let due = self.deadline.is_some_and(|deadline| now >= deadline);
        if due {
            self.deadline = None;
        }
        due
    }

    /// 距下一次该检查 `fire` 还有多久；没有待决事件时为 `None`。
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(now))
    }
}

/// 监听句柄。丢弃即停止监听。
pub struct Watcher {
    stop: Arc<AtomicBool>,
}

/// 监听 `config_path` 所在的目录，变化平息 `quiet` 之后调用一次 `on_change`。
///
/// 盯目录而不是文件本身：编辑器保存时常是「写临时文件再改名」，盯住原文件会跟丢。
/// 目录里的任何事件都会重启计时——多触发一次没关系，内容没变时 `ReloadGate` 会拦下。
pub fn spawn(
    config_path: PathBuf,
    quiet: Duration,
    on_change: impl Fn() + Send + 'static,
) -> notify::Result<Watcher> {
    let dir = config_path
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let mut watcher = notify::recommended_watcher(tx)?;
    watcher.watch(&dir, notify::RecursiveMode::NonRecursive)?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::Builder::new()
        .name("config-watch".into())
        .spawn(move || {
            let mut debounce = Debounce::new(quiet);
            // notify 的 watcher 留在这个线程里：线程结束时它一起被丢弃，监听随之解除
            let _watcher = watcher;
            while !flag.load(Ordering::Acquire) {
                let wake = debounce
                    .next_wake(Instant::now())
                    .unwrap_or(POLL_INTERVAL)
                    .min(POLL_INTERVAL);
                match rx.recv_timeout(wake) {
                    Ok(_) => debounce.event(Instant::now()),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if debounce.fire(Instant::now()) {
                    on_change();
                }
            }
        })?;
    Ok(Watcher { stop })
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn events_inside_the_quiet_window_collapse_into_one_change() {
        let start = Instant::now();
        let mut debounce = Debounce::new(Duration::from_millis(500));
        assert!(!debounce.fire(start), "还没有事件");
        debounce.event(start);
        debounce.event(after(start, 200));
        debounce.event(after(start, 450));
        assert!(
            !debounce.fire(after(start, 800)),
            "最后一个事件之后还没静默满 500 ms"
        );
        assert!(debounce.fire(after(start, 950)), "950 ≥ 450 + 500");
        assert!(!debounce.fire(after(start, 1000)), "只触发一次");
    }

    #[test]
    fn the_next_wake_is_the_end_of_the_quiet_window() {
        let start = Instant::now();
        let mut debounce = Debounce::new(Duration::from_millis(500));
        assert_eq!(debounce.next_wake(start), None, "没有待决事件就不用醒");
        debounce.event(start);
        assert_eq!(
            debounce.next_wake(after(start, 100)),
            Some(Duration::from_millis(400))
        );
    }

    /// 真实的 notify 与文件系统：连着存两次只回调一次。
    #[test]
    fn two_quick_saves_produce_a_single_callback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "a = 1").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = spawn(path.clone(), Duration::from_millis(500), move || {
            let _ = tx.send(());
        })
        .unwrap();
        std::fs::write(&path, "a = 2").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        // 编辑器常见的保存方式：写临时文件再改名
        let tmp = dir.path().join("config.toml.tmp");
        std::fs::write(&tmp, "a = 3").unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        rx.recv_timeout(Duration::from_secs(10))
            .expect("10 秒内应回调一次");
        assert!(
            rx.recv_timeout(Duration::from_millis(1500)).is_err(),
            "同一轮保存不应再回调"
        );
    }
}
