//! 写失败降级（架构说明 §7）：退化成内存环形缓冲（最近 1 小时），每 60 秒重试落盘，恢复后补写。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use super::plan;
use super::sqlite::{CleanupReport, EventRow, HistoryPoint, Store, StoreError};
use crate::model::Snapshot;

/// 原始采样每 5 秒一个批量事务（规格 §3.3）。
pub const FLUSH_INTERVAL_MS: i64 = 5_000;
/// 降级后的重试间隔。
pub const RETRY_INTERVAL_MS: i64 = 60_000;
/// 降级期间内存里保留的采样数（最近 1 小时）。
pub const RING_CAPACITY: usize = 3600;
/// 维护任务（降采样、每日清理）的间隔。
pub const MAINTENANCE_INTERVAL_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * plan::MINUTE_MS;

/// 存储层的状态变化。守护进程把它记进 events。
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// 进入降级，附原因。
    Degraded(String),
    /// 从降级恢复，补写了缓冲里的采样。
    Recovered(String),
    /// 库损坏，已改名并新建空库。
    Rebuilt(String),
}

impl Notice {
    /// 记进 events 时用的级别（架构说明 §7：降级与损坏重建都记 error）。
    pub fn kind(&self) -> &'static str {
        match self {
            Notice::Recovered(_) => "info",
            Notice::Degraded(_) | Notice::Rebuilt(_) => "error",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Notice::Degraded(message) | Notice::Recovered(message) | Notice::Rebuilt(message) => {
                message
            }
        }
    }
}

pub struct StoreHandle {
    store: Option<Store>,
    path: PathBuf,
    retention_days: u32,
    auto_cleanup: bool,
    /// 等下一次批量提交的采样。
    pending: Vec<Snapshot>,
    /// 降级期间的环形缓冲。
    ring: VecDeque<Snapshot>,
    last_flush_ms: i64,
    last_retry_ms: i64,
    last_maintenance_ms: i64,
    last_cleanup_ms: i64,
}

impl StoreHandle {
    /// 打开（或新建）库。**这个函数不失败**：打不开就带着降级通知启动，之后每 60 秒重试。
    /// 数据库出问题不该让守护进程起不来——守护进程是一切的中心，存储只是附属。
    pub fn open(
        path: &Path,
        retention_days: u32,
        auto_cleanup: bool,
        now_ms: i64,
    ) -> (StoreHandle, Vec<Notice>) {
        let build = |store: Option<Store>, last_retry_ms: i64| StoreHandle {
            store,
            path: path.to_path_buf(),
            retention_days,
            auto_cleanup,
            pending: Vec::new(),
            ring: VecDeque::new(),
            last_flush_ms: 0,
            last_retry_ms,
            last_maintenance_ms: 0,
            last_cleanup_ms: 0,
        };
        match Store::open_recovering(path) {
            Ok((store, rebuilt)) => (
                build(Some(store), 0),
                rebuilt.map(Notice::Rebuilt).into_iter().collect(),
            ),
            Err(error) => (
                build(None, now_ms),
                vec![Notice::Degraded(format!(
                    "无法打开数据库，先以内存缓冲运行：{error}"
                ))],
            ),
        }
    }

    pub fn degraded(&self) -> bool {
        self.store.is_none()
    }

    /// 采样入库：先进缓冲，每 5 秒一个批量事务提交。
    pub fn push(&mut self, sample: Snapshot, now_ms: i64) -> Vec<Notice> {
        self.pending.push(sample);
        if now_ms - self.last_flush_ms < FLUSH_INTERVAL_MS {
            return Vec::new();
        }
        self.last_flush_ms = now_ms;
        self.write_pending(now_ms)
    }

    /// 退出前调用：不等 5 秒间隔，立即把缓冲里的采样落盘。
    /// 降级中则不等重试间隔再补写一次：环形缓冲会随进程消失，能写回多少是多少。
    pub fn flush(&mut self, now_ms: i64) -> Vec<Notice> {
        self.last_flush_ms = now_ms;
        if self.store.is_none() {
            self.last_retry_ms = now_ms - RETRY_INTERVAL_MS;
        }
        self.write_pending(now_ms)
    }

    /// 配置重载后更新保留期与自动清理开关（规格 §3.4：`retention_days`、`auto_cleanup` 改了立即生效）。
    pub fn set_retention_policy(&mut self, retention_days: u32, auto_cleanup: bool) {
        self.retention_days = retention_days;
        self.auto_cleanup = auto_cleanup;
    }

    /// 记一条事件。降级期间事件不缓冲：面板上的"存储降级"状态本身就是提示。
    pub fn add_event(&mut self, ts: i64, kind: &str, message: &str) -> Vec<Notice> {
        self.attempt(|store| store.add_event(ts, kind, message), ts)
            .err()
            .map_or_else(Vec::new, |(_, notices)| notices)
    }

    /// 每个采样 tick 调用：每分钟做一次降采样；`auto_cleanup` 打开时每天做一次保留期清理。
    pub fn maintain(&mut self, now_ms: i64) -> Vec<Notice> {
        if now_ms - self.last_maintenance_ms < MAINTENANCE_INTERVAL_MS {
            return Vec::new();
        }
        self.last_maintenance_ms = now_ms;
        if self.auto_cleanup && now_ms - self.last_cleanup_ms >= DAY_MS {
            self.last_cleanup_ms = now_ms;
            if let Err((_, notices)) = self.cleanup(self.retention_days, now_ms) {
                return notices;
            }
        }
        self.attempt(|store| store.aggregate(now_ms), now_ms)
            .err()
            .map_or_else(Vec::new, |(_, notices)| notices)
    }

    /// 手动或定时的保留期清理（规格 §5.2 `POST /api/cleanup`）。
    /// 失败时返回 `(错误, 降级通知)`；降级中返回 `StoreError::Degraded`。
    pub fn cleanup(
        &mut self,
        retention_days: u32,
        now_ms: i64,
    ) -> Result<CleanupReport, (StoreError, Vec<Notice>)> {
        self.attempt(|store| store.cleanup(retention_days, now_ms), now_ms)
    }

    /// 历史查询。降级期间用环形缓冲里的原始点顶上。
    pub fn history(
        &self,
        from_ms: i64,
        to_ms: i64,
        now_ms: i64,
    ) -> Result<Vec<HistoryPoint>, StoreError> {
        match &self.store {
            Some(store) => store.history(from_ms, to_ms, now_ms),
            None => Ok(self
                .ring
                .iter()
                .filter(|s| s.ts >= from_ms && s.ts < to_ms)
                .map(HistoryPoint::raw)
                .collect()),
        }
    }

    pub fn recent_events(&self, limit: u32) -> Result<Vec<EventRow>, StoreError> {
        match &self.store {
            Some(store) => store.recent_events(limit),
            None => Err(StoreError::Degraded),
        }
    }

    /// 对库执行一次操作。失败时降级，把 `(错误, 降级通知)` 交给调用方。
    fn attempt<T>(
        &mut self,
        action: impl FnOnce(&mut Store) -> Result<T, StoreError>,
        now_ms: i64,
    ) -> Result<T, (StoreError, Vec<Notice>)> {
        let Some(store) = self.store.as_mut() else {
            return Err((StoreError::Degraded, Vec::new()));
        };
        match action(store) {
            Ok(value) => Ok(value),
            Err(error) => {
                let notices = self.degrade(error.to_string(), now_ms);
                Err((error, notices))
            }
        }
    }

    fn write_pending(&mut self, now_ms: i64) -> Vec<Notice> {
        let batch = std::mem::take(&mut self.pending);
        if self.store.is_none() {
            // 降级中：先进环形缓冲，到了重试点再尝试落盘
            self.buffer(batch);
            if now_ms - self.last_retry_ms < RETRY_INTERVAL_MS {
                return Vec::new();
            }
            self.last_retry_ms = now_ms;
            return self.recover();
        }
        if batch.is_empty() {
            return Vec::new();
        }
        match self.attempt(|store| store.append_batch(&batch), now_ms) {
            Ok(()) => Vec::new(),
            Err((_, notices)) => {
                self.buffer(batch);
                notices
            }
        }
    }

    fn buffer(&mut self, samples: Vec<Snapshot>) {
        for sample in samples {
            self.ring_push(sample);
        }
    }

    fn ring_push(&mut self, sample: Snapshot) {
        self.ring.push_back(sample);
        while self.ring.len() > RING_CAPACITY {
            self.ring.pop_front();
        }
    }

    /// 降级后的重试：重新打开库（损坏则重建），把环形缓冲补写进去。
    fn recover(&mut self) -> Vec<Notice> {
        let Ok((mut store, rebuilt)) = Store::open_recovering(&self.path) else {
            // 还是打不开：下一个重试点再来。进入降级时已经报过一次，这里不重复打扰
            return Vec::new();
        };
        let backlog: Vec<Snapshot> = self.ring.drain(..).collect();
        match store.append_batch(&backlog) {
            Ok(()) => {
                self.store = Some(store);
                let count = backlog.len();
                vec![Notice::Recovered(format!(
                    "存储恢复，补写 {count} 条采样{}",
                    rebuilt.map_or(String::new(), |text| format!("；{text}"))
                ))]
            }
            Err(error) => {
                self.buffer(backlog);
                vec![Notice::Degraded(error.to_string())]
            }
        }
    }

    /// 进入降级：丢掉库连接，没写进去的采样进环形缓冲。
    fn degrade(&mut self, reason: String, now_ms: i64) -> Vec<Notice> {
        self.store = None;
        let pending = std::mem::take(&mut self.pending);
        self.buffer(pending);
        self.last_retry_ms = now_ms;
        vec![Notice::Degraded(reason)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(ts: i64) -> Snapshot {
        Snapshot {
            ts,
            cpu_total: 30.0,
            cpu_iowait: 0.0,
            cpu_cores: vec![30.0],
            mem_total: 8 << 30,
            mem_used: 1 << 30,
            mem_available: 7 << 30,
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker: 25.0,
            load_holder: 0.0,
        }
    }

    fn open() -> (tempfile::TempDir, StoreHandle) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, notices) = StoreHandle::open(&dir.path().join("history.db"), 7, true, 1_000);
        assert!(notices.is_empty(), "新建的库不应报告任何状态：{notices:?}");
        (dir, handle)
    }

    fn rows(handle: &StoreHandle) -> i64 {
        handle
            .store
            .as_ref()
            .map_or(-1, |store| store.count_samples())
    }

    /// 把库限制成"不能再长"：下一次需要新页的写入会报磁盘已满。
    fn freeze_disk(handle: &StoreHandle) {
        let store = handle.store.as_ref().expect("此时应处于正常状态");
        store.set_max_page_count(store.pragma_i64("page_count"));
    }

    /// 一直写到库写满、进入降级为止。返回降级发生的时间点。
    fn degrade(handle: &mut StoreHandle) -> i64 {
        freeze_disk(handle);
        let mut now = 5_000;
        for _ in 0..5000 {
            if !handle.push(sample(now), now).is_empty() {
                assert!(handle.degraded());
                return now;
            }
            now += 5_000;
        }
        panic!("5000 条采样足以写满初始的几页");
    }

    #[test]
    fn samples_are_committed_every_five_seconds() {
        let (_dir, mut handle) = open();
        assert!(handle.push(sample(1_000), 1_000).is_empty());
        assert!(handle.push(sample(2_000), 2_000).is_empty());
        assert_eq!(rows(&handle), 0, "还没到 5 秒：只在缓冲里");
        assert!(handle.push(sample(6_000), 6_000).is_empty());
        assert_eq!(rows(&handle), 3);
    }

    #[test]
    fn a_failed_write_degrades_into_the_ring_and_comes_back_on_the_next_retry() {
        let (_dir, mut handle) = open();
        let broke_at = degrade(&mut handle);
        let written_before = broke_at / 5_000 - 1;
        assert_eq!(rows(&handle), -1, "降级后没有可用的库");
        // 之后 10 秒：不重试，只进环形缓冲
        for i in 1..=2 {
            assert!(handle
                .push(sample(broke_at + i * 5_000), broke_at + i * 5_000)
                .is_empty());
        }
        assert!(handle.degraded());
        // 60 秒后重试：新连接没有页数限制，缓冲补写成功
        let now = broke_at + RETRY_INTERVAL_MS;
        let notices = handle.push(sample(now), now);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(matches!(&notices[0], Notice::Recovered(_)));
        assert!(!handle.degraded());
        assert_eq!(
            rows(&handle),
            written_before + 4,
            "降级前写入的 + 写失败的那一条 + 降级期间的 2 条 + 触发恢复的这一条"
        );
    }

    #[test]
    fn the_ring_keeps_only_the_last_hour() {
        let (_dir, mut handle) = open();
        degrade(&mut handle);
        for i in 0..RING_CAPACITY as i64 + 5 {
            handle.ring_push(sample(1_000_000 + i));
        }
        assert_eq!(handle.ring.len(), RING_CAPACITY);
        assert_eq!(
            handle.ring.front().unwrap().ts,
            1_000_000 + 5,
            "最旧的被挤掉"
        );
    }

    #[test]
    fn history_is_served_from_the_ring_while_degraded() {
        let (_dir, mut handle) = open();
        let broke_at = degrade(&mut handle);
        handle.push(sample(broke_at + 10_000), broke_at + 10_000);
        handle.push(sample(broke_at + 15_000), broke_at + 15_000);
        let points = handle
            .history(broke_at + 10_000, broke_at + 20_000, broke_at + 20_000)
            .unwrap();
        assert_eq!(
            points.iter().map(|p| p.ts).collect::<Vec<_>>(),
            vec![broke_at + 10_000, broke_at + 15_000]
        );
    }

    #[test]
    fn events_are_dropped_while_degraded_and_queries_say_so() {
        let (_dir, mut handle) = open();
        let broke_at = degrade(&mut handle);
        assert!(handle.add_event(broke_at, "info", "x").is_empty());
        assert_eq!(handle.recent_events(10), Err(StoreError::Degraded));
    }

    #[test]
    fn maintain_aggregates_finished_minutes() {
        let (_dir, mut handle) = open();
        for second in 0..120 {
            handle.push(sample(second * 1000), second * 1000);
        }
        assert!(handle.maintain(150_000).is_empty());
        let much_later = 150_000 + 16 * 60_000;
        let points = handle.history(0, 120_000, much_later).unwrap();
        assert_eq!(
            points.iter().map(|p| p.ts).collect::<Vec<_>>(),
            vec![0, 60_000]
        );
    }

    #[test]
    fn a_corrupt_database_is_rebuilt_when_the_store_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        std::fs::write(&path, vec![b'x'; 4096]).unwrap();
        let (handle, notices) = StoreHandle::open(&path, 7, true, 1_000);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(
            matches!(&notices[0], Notice::Rebuilt(text) if text.contains(".corrupt-")),
            "{notices:?}"
        );
        assert_eq!(notices[0].kind(), "error", "架构说明 §7：损坏重建记 error");
        assert!(!handle.degraded());
    }

    #[test]
    fn an_unopenable_database_starts_degraded_and_recovers_on_retry() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let path = blocker.join("history.db");
        let (mut handle, notices) = StoreHandle::open(&path, 7, true, 1_000);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(
            matches!(&notices[0], Notice::Degraded(_)),
            "打不开库不能让守护进程起不来"
        );
        assert!(handle.degraded());
        assert!(
            handle.push(sample(1_000), 1_000).is_empty(),
            "降级期间采样照收"
        );
        // 障碍清除后，到了重试点自动恢复
        std::fs::remove_file(&blocker).unwrap();
        std::fs::create_dir(&blocker).unwrap();
        let now = 1_000 + RETRY_INTERVAL_MS;
        let notices = handle.push(sample(now), now);
        assert!(
            matches!(&notices[..], [Notice::Recovered(_)]),
            "{notices:?}"
        );
        assert!(!handle.degraded());
        assert_eq!(rows(&handle), 2);
    }

    #[test]
    fn flush_writes_the_pending_batch_immediately() {
        let (_dir, mut handle) = open();
        handle.push(sample(1_000), 1_000);
        assert_eq!(rows(&handle), 0);
        assert!(handle.flush(2_000).is_empty());
        assert_eq!(rows(&handle), 1, "退出前不等 5 秒间隔");
        assert!(handle.flush(2_500).is_empty(), "缓冲已空时是空操作");
        assert_eq!(rows(&handle), 1);
    }

    /// samples_1m 里已过保留期的聚合点数。清理只作用于聚合表（spec §3.4），
    /// 所以不断言总数——maintain 还会把新完成的分钟聚合成新点。
    fn expired_minutes(handle: &StoreHandle, cutoff_ms: i64) -> i64 {
        handle
            .store
            .as_ref()
            .map_or(-1, |store| store.count_minutes_before(cutoff_ms))
    }

    #[test]
    fn the_retention_policy_takes_effect_after_a_change() {
        let (_dir, mut handle) = open();
        let now = 10 * DAY_MS;
        handle.push(sample(now - 3 * DAY_MS), now);
        handle.push(sample(now), now);
        handle.flush(now);
        assert_eq!(rows(&handle), 2);
        let cutoff = now - 2 * DAY_MS;
        // 配置重载后的新策略：保留 2 天，自动清理先关后开
        handle.set_retention_policy(2, false);
        assert!(handle.maintain(now + MAINTENANCE_INTERVAL_MS).is_empty());
        assert_eq!(
            rows(&handle),
            1,
            "spec §3.4：超过 15 分钟的原始行由聚合任务删除，与 auto_cleanup 无关"
        );
        assert_eq!(
            expired_minutes(&handle, cutoff),
            1,
            "自动清理关闭：过期聚合点原样保留"
        );
        handle.set_retention_policy(2, true);
        assert!(handle
            .maintain(now + 2 * MAINTENANCE_INTERVAL_MS)
            .is_empty());
        assert_eq!(
            expired_minutes(&handle, cutoff),
            0,
            "自动清理打开：3 天前的聚合点超过了新的保留期"
        );
        assert_eq!(rows(&handle), 1, "近期原始行不受影响");
    }
}
