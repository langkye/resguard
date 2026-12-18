//! API 与控制回路共享同一个 `DaemonCore`：API 跑在 tokio 线程上，控制回路的 `tick` 在主线程上，中间只有一把锁。
//!
//! `DaemonCore` 的每个方法都很短（最慢的是 `shutdown`，要等子进程退出；其次是写回配置文件的 `control` 与
//! `set_http`，读一次、写一次文件），锁不会被长时间占住，所以在单线程运行时上直接拿锁，不另开阻塞线程池。

use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::watch;

use resguard_api::info::{BuildInfo, RuntimeInfo};
use resguard_api::proto::{
    ApiError, Backend, CleanupBody, CleanupView, ControlPatch, ControlView, EventDto,
    HistoryPointDto, HttpPatch, HttpView, MemoryPatch, MemoryView, StatusResponse,
};
use resguard_api::router::EVENTS_DEFAULT;
use resguard_core::collector;
use resguard_core::time::now_ms;

use super::core::{DaemonCore, Event};
use super::instance::InstanceMeta;

pub struct DaemonShared {
    core: Mutex<DaemonCore>,
    /// HTTP 应有状态的广播。开关或配置改了它，serve 一侧立刻跟着启停，不用等下一拍（Task 32 订阅）。
    http_wanted: watch::Sender<bool>,
    /// `GET /api/info` ③ 组的装配事实：启动时定格，只读。
    instance: InstanceMeta,
}

impl DaemonShared {
    pub fn new(core: DaemonCore, instance: InstanceMeta) -> Self {
        let http_wanted = watch::channel(core.http_wanted()).0;
        Self {
            core: Mutex::new(core),
            http_wanted,
            instance,
        }
    }

    /// 包成 `Arc`：路由要的是 `Arc<dyn Backend>`，serve 一侧与主循环也各留一份。
    pub fn into_shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// HTTP 应有状态的订阅端，交给 `supervise_http`。
    pub fn http_wanted(&self) -> watch::Receiver<bool> {
        self.http_wanted.subscribe()
    }

    /// 拿锁。持锁的线程 panic 过也照常继续用：`DaemonCore` 里没有会被 panic 打断到一半的状态。
    pub fn lock(&self) -> MutexGuard<'_, DaemonCore> {
        self.core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 走一拍（主循环每秒一次）。
    pub fn tick(&self, now_ms: i64) -> Vec<Event> {
        self.lock().tick(now_ms)
    }

    pub fn reload_config(&self, bytes: &[u8], now_ms: i64) {
        self.lock().reload_config(bytes, now_ms);
        self.sync_http();
    }

    /// SIGTERM / SIGINT：结束全部子进程并落盘。
    pub fn shutdown(&self, now_ms: i64) -> Vec<Event> {
        self.lock().shutdown(now_ms)
    }

    /// 把 HTTP 的应有状态播出去。值没变就不播：serve 一侧被白白叫醒，会把正常的监听拆掉重来。
    fn sync_http(&self) {
        let wanted = self.lock().http_wanted();
        if *self.http_wanted.borrow() != wanted {
            // 没有订阅者时 send 失败，不算错误
            let _ = self.http_wanted.send(wanted);
        }
    }

    /// 事件打到 stderr，一行一条：`2026-12-15 10:00:00 [warn] 采样失败…`。
    /// 写不进 stderr 也没有别的去处，所以不看 `eprintln!` 的结果。
    pub fn print(events: &[Event]) {
        for event in events {
            // 控制台走 stderr（格式与历史版本逐字节一致）；服务模式下 log 内部改走 Event Log
            crate::daemon::log::emit(&format!(
                "{} [{}] {}",
                crate::timefmt::local(event.ts),
                event.kind,
                event.message
            ));
        }
    }
}

/// 路由背后的实现：每个端点拿一次锁，调 `DaemonCore` 的对应方法。`limit` 路由已经给过默认值，这里的只是兜底。
impl Backend for DaemonShared {
    fn status(&self) -> StatusResponse {
        self.lock().status()
    }

    fn info(&self) -> RuntimeInfo {
        // 只借一次锁取 HTTP 视图；主机信息与装配事实都在锁外取（它们不碰 DaemonCore）
        let http = self.lock().status().http;
        RuntimeInfo {
            build: BuildInfo::current(),
            host: collector::info::collect(),
            instance: self.instance.info(&http),
        }
    }

    fn history(
        &self,
        from_ms: Option<i64>,
        to_ms: Option<i64>,
    ) -> Result<Vec<HistoryPointDto>, ApiError> {
        self.lock().history(from_ms, to_ms, now_ms())
    }

    fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ApiError> {
        self.lock().events(limit.unwrap_or(EVENTS_DEFAULT))
    }

    fn control(&self, patch: &ControlPatch) -> Result<ControlView, ApiError> {
        let result = self.lock().control(patch, now_ms());
        // 写回之后走了一次配置重载：之前没写回去的 HTTP 开关可能跟着落盘，应有状态要重新播一遍
        self.sync_http();
        result
    }

    fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ApiError> {
        let result = self.lock().set_http(patch, now_ms());
        self.sync_http();
        result
    }

    fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ApiError> {
        // 内存开关不触碰监听器，不需要 sync_http
        self.lock().set_memory(patch, now_ms())
    }

    fn set_schedule(
        &self,
        patch: &resguard_api::proto::SchedulePatch,
    ) -> Result<resguard_api::proto::ScheduleView, ApiError> {
        let result = self.lock().set_schedule(patch, now_ms());
        self.sync_http();
        result
    }

    fn cleanup(&self, body: &CleanupBody) -> Result<CleanupView, ApiError> {
        self.lock().cleanup(body, now_ms())
    }
}

// 用例经由 testsupport 拉起假负载程序——unix 专属
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::daemon::testsupport::{idle, kinds, parts, FakeCollector};
    use resguard_api::proto::{HttpPatch, Patch};

    /// 测试用的装配事实：路径都是占位，数值由用例改。
    fn test_meta() -> InstanceMeta {
        InstanceMeta {
            started_at_ms: 0,
            cwd: None,
            runtime_dir: PathBuf::from("/run"),
            runtime_dir_is_fallback: true,
            socket: PathBuf::from("/run/resguard.sock"),
            config_path: None,
            config_source: "内置默认值",
            data_dir: PathBuf::from("/tmp"),
        }
    }

    #[test]
    fn the_info_endpoint_reports_the_instance_facts() {
        let collector = FakeCollector::steady(idle());
        let dir = tempfile::tempdir().unwrap();
        let (core, _) = DaemonCore::new(parts(&collector, dir.path()));
        let mut meta = test_meta();
        meta.started_at_ms = 5_000;
        meta.data_dir = dir.path().to_path_buf();
        let shared = DaemonShared::new(core, meta).into_shared();
        let info = shared.info();
        assert_eq!(info.build.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.instance.version, env!("CARGO_PKG_VERSION"));
        assert!(info.instance.pid > 0);
        assert_eq!(info.instance.started_at_ms, 5_000);
        assert_eq!(info.instance.data_dir, dir.path().to_string_lossy());
        assert!(info.host.cpu_logical >= 1, "主机信息是采集出来的");
    }

    #[test]
    fn the_serve_side_hears_http_switch_changes_at_once() {
        let collector = FakeCollector::steady(idle());
        let dir = tempfile::tempdir().unwrap();
        let (core, _) = DaemonCore::new(parts(&collector, dir.path()));
        let shared = DaemonShared::new(core, test_meta()).into_shared();
        let mut wanted = shared.http_wanted();
        assert!(
            !*wanted.borrow_and_update(),
            "启动时按配置：CONFIG 里 HTTP 是关的"
        );
        // 开：马上通知 serve 一侧，不用等下一拍
        shared
            .set_http(&HttpPatch {
                enabled: Patch::Set(Some(true)),
            })
            .unwrap();
        assert!(wanted.has_changed().unwrap(), "开了开关要有通知");
        assert!(*wanted.borrow_and_update());
        // 还是开：不算变化。serve 一侧若被白白叫醒，会把好好的监听拆掉重来
        shared
            .set_http(&HttpPatch {
                enabled: Patch::Set(Some(true)),
            })
            .unwrap();
        assert!(!wanted.has_changed().unwrap(), "值没变不重复通知");
        // 配置重载把开关改回去：同样马上通知
        shared.reload_config(b"[api]\nhttp_enabled = false\n", 3_000);
        assert!(wanted.has_changed().unwrap(), "重载改了开关");
        assert!(!*wanted.borrow_and_update());
    }

    #[test]
    fn the_api_and_the_loop_share_one_core() {
        let collector = FakeCollector::steady(idle());
        let dir = tempfile::tempdir().unwrap();
        let (core, _) = DaemonCore::new(parts(&collector, dir.path()));
        let shared = DaemonShared::new(core, test_meta()).into_shared();
        // 控制回路走拍：拉起 worker 与 holder
        assert_eq!(kinds(&shared.tick(1_000)), ["control", "control"]);
        let status = shared.status();
        assert_eq!(status.control.workers, 1);
        assert!(status.memory.holder_alive);
        assert_eq!(status.uptime_ms, 1_000);
        // API 在另一个线程上（tokio 运行时）：经同一把锁改目标
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(60.0)),
        };
        let api = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || shared.control(&patch).unwrap().target_cpu)
        };
        assert_eq!(api.join().unwrap(), 60.0);
        assert_eq!(
            kinds(&shared.tick(2_000)),
            ["info", "control", "control"],
            "写回之后的重载是一条 info"
        );
        assert_eq!(shared.status().control.workers, 3, "新目标在下一拍生效");
        // 事件真的写进了库：API 读得到
        let events = shared.events(Some(100)).unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.message.contains("target_cpu = 60.0")),
            "{events:?}"
        );
        // 退出路径：shutdown 的事件照样拿得到
        assert_eq!(kinds(&shared.shutdown(3_000)), ["info"]);
        assert!(!shared.status().memory.holder_alive);
    }
}
