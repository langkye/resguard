//! SQLite 存储：打开、写入、降采样、清理、查询路由、损坏恢复。

use std::fmt;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, ErrorCode};

use super::plan;
use super::schema;
use crate::model::Snapshot;

/// M2：events 表的行数上限。保留期之外的第二道闸，防止长期运行无限增长。
pub const EVENTS_MAX_ROWS: i64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// 库文件损坏：应当改名后重建。
    Corrupt(String),
    /// 读写失败：应当降级并稍后重试。
    Io(String),
    /// 当前处于降级状态，没有可用的库。
    Degraded,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Corrupt(message) => write!(f, "数据库损坏：{message}"),
            StoreError::Io(message) => write!(f, "数据库读写失败：{message}"),
            StoreError::Degraded => write!(f, "存储降级中"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        if is_corruption(&e) {
            StoreError::Corrupt(e.to_string())
        } else {
            StoreError::Io(e.to_string())
        }
    }
}

fn is_corruption(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(failure, _) if matches!(failure.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase))
}

/// 查询返回的历史点。原始点与聚合点是同一种形状：原始点的 min / max 就是它自己。
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryPoint {
    pub ts: i64,
    pub cpu_total: f32,
    pub cpu_min: f32,
    pub cpu_max: f32,
    pub mem_used: u64,
    pub load_worker: f32,
    pub load_holder: f32,
}

impl HistoryPoint {
    pub fn raw(s: &Snapshot) -> Self {
        Self {
            ts: s.ts,
            cpu_total: s.cpu_total,
            cpu_min: s.cpu_total,
            cpu_max: s.cpu_total,
            mem_used: s.mem_used,
            load_worker: s.load_worker,
            load_holder: s.load_holder,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRow {
    pub ts: i64,
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CleanupReport {
    pub samples_1m: i64,
    pub events: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AggReport {
    /// 本次聚合进去的分钟数。
    pub minutes: i64,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    /// 打开（或新建）库。父目录不存在时一并建出。库损坏时返回 `StoreError::Corrupt`。
    pub fn open(path: &Path) -> Result<Store, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| StoreError::Io(format!("创建数据目录失败：{e}")))?;
        }
        let conn = Connection::open(path)?;
        // auto_vacuum 只对空库或 VACUUM 之后生效，所以放在建表之前。
        // auto_vacuum 与 synchronous 只认数字：INCREMENTAL = 2，NORMAL = 1。
        conn.pragma_update(None, "auto_vacuum", 2)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", 1)?;
        conn.execute_batch(schema::SCHEMA_SQL)?;
        Ok(Self { conn })
    }

    /// 打开库；遇到损坏就把旧库改名为 `<原文件>.corrupt-<ts>`，新建空库。
    /// 返回提示文字（发生了重建时为 `Some`）。
    pub fn open_recovering(path: &Path) -> Result<(Store, Option<String>), StoreError> {
        match Store::open(path) {
            Ok(store) => Ok((store, None)),
            Err(StoreError::Corrupt(message)) => {
                quarantine(path, crate::time::now_ms())
                    .map_err(|e| StoreError::Io(format!("隔离损坏的数据库失败：{e}")))?;
                let store = Store::open(path)?;
                let name = path.file_name().map_or_else(
                    || String::from("history.db"),
                    |n| n.to_string_lossy().into_owned(),
                );
                Ok((
                    store,
                    Some(format!(
                        "数据库损坏（{message}），旧库已改名为 {name}.corrupt-*，已新建空库"
                    )),
                ))
            }
            Err(other) => Err(other),
        }
    }

    /// 一个事务写入一批采样。`ts` 重复的行被覆盖。
    pub fn append_batch(&mut self, samples: &[Snapshot]) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare("INSERT OR REPLACE INTO samples (ts, cpu_total, cpu_iowait, cpu_cores, mem_used, mem_total, swap_used, loadavg1, load_worker, load_holder) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)")?;
            for s in samples {
                let cores = serde_json::to_string(&s.cpu_cores)
                    .map_err(|e| StoreError::Io(e.to_string()))?;
                stmt.execute(params![
                    s.ts,
                    s.cpu_total,
                    s.cpu_iowait,
                    cores,
                    s.mem_used as i64,
                    s.mem_total as i64,
                    s.swap_used as i64,
                    s.loadavg1,
                    s.load_worker,
                    s.load_holder
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn add_event(&mut self, ts: i64, kind: &str, message: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO events (ts, kind, message) VALUES (?1, ?2, ?3)",
            params![ts, kind, message],
        )?;
        Ok(())
    }

    /// 最近的事件，新的在前。
    pub fn recent_events(&self, limit: u32) -> Result<Vec<EventRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT ts, kind, message FROM events ORDER BY ts DESC, rowid DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok(EventRow {
                ts: row.get(0)?,
                kind: row.get(1)?,
                message: row.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 已聚合到哪一刻（不含）：聚合表最后一个分钟起点 + 1 分钟。聚合表为空时为 0。
    fn aggregated_until(&self) -> Result<i64, StoreError> {
        let last: Option<i64> =
            self.conn
                .query_row("SELECT MAX(ts) FROM samples_1m", [], |row| row.get(0))?;
        Ok(last.map_or(0, |ts| ts + plan::MINUTE_MS))
    }

    /// 把已完成的分钟聚合进 `samples_1m`（min / avg / max），再删掉超过保留窗口的原始行。
    pub fn aggregate(&mut self, now_ms: i64) -> Result<AggReport, StoreError> {
        let (from, to) = plan::completed_minute_range(now_ms, self.aggregated_until()?);
        let mut minutes = 0;
        if to > from {
            // 按分钟起点分组：from 是分钟起点，所以 (ts / 60000) * 60000 就是所在分钟的起点
            minutes = self.conn.execute(
                "INSERT OR REPLACE INTO samples_1m (ts, cpu_min, cpu_avg, cpu_max, mem_min, mem_avg, mem_max, worker_avg, holder_avg)
                 SELECT (ts / ?1) * ?1, MIN(cpu_total), AVG(cpu_total), MAX(cpu_total), MIN(mem_used), CAST(AVG(mem_used) AS INTEGER), MAX(mem_used), AVG(load_worker), AVG(load_holder)
                 FROM samples WHERE ts >= ?2 AND ts < ?3 GROUP BY ts / ?1",
                params![plan::MINUTE_MS, from, to],
            )?;
        }
        self.conn.execute(
            "DELETE FROM samples WHERE ts < ?1",
            params![now_ms - plan::RAW_RETENTION_MS],
        )?;
        Ok(AggReport {
            minutes: minutes as i64,
        })
    }

    /// 历史点：按路由规则读原始表、聚合表，或两表拼接。结果按时间升序。
    pub fn history(
        &self,
        from_ms: i64,
        to_ms: i64,
        now_ms: i64,
    ) -> Result<Vec<HistoryPoint>, StoreError> {
        let plan = plan::history_plan(from_ms, to_ms, now_ms, self.aggregated_until()?);
        let mut points = Vec::new();
        if let Some((from, to)) = plan.aggregated {
            points.extend(self.query("SELECT ts, cpu_avg, cpu_min, cpu_max, mem_avg, worker_avg, holder_avg FROM samples_1m WHERE ts >= ?1 AND ts < ?2 ORDER BY ts", from, to)?);
        }
        if let Some((from, to)) = plan.raw {
            points.extend(self.query("SELECT ts, cpu_total, cpu_total, cpu_total, mem_used, load_worker, load_holder FROM samples WHERE ts >= ?1 AND ts < ?2 ORDER BY ts", from, to)?);
        }
        Ok(points)
    }

    /// 保留期清理：删掉超过 `retention_days` 的聚合点与事件，并把 events 压到行数上限以内（M2），
    /// 之后 `incremental_vacuum` 归还页面。
    pub fn cleanup(
        &mut self,
        retention_days: u32,
        now_ms: i64,
    ) -> Result<CleanupReport, StoreError> {
        let cutoff = now_ms - retention_days as i64 * 24 * 60 * plan::MINUTE_MS;
        let tx = self.conn.transaction()?;
        let samples_1m = tx.execute("DELETE FROM samples_1m WHERE ts < ?1", params![cutoff])?;
        let events = tx.execute(
            "DELETE FROM events WHERE ts < ?1 OR rowid NOT IN (SELECT rowid FROM events ORDER BY ts DESC, rowid DESC LIMIT ?2)",
            params![cutoff, EVENTS_MAX_ROWS],
        )?;
        tx.commit()?;
        self.conn.execute_batch("PRAGMA incremental_vacuum")?;
        Ok(CleanupReport {
            samples_1m: samples_1m as i64,
            events: events as i64,
        })
    }

    /// 七列固定顺序的查询：ts, cpu, cpu_min, cpu_max, mem, worker, holder。
    fn query(&self, sql: &str, from_ms: i64, to_ms: i64) -> Result<Vec<HistoryPoint>, StoreError> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![from_ms, to_ms], |row| {
            let cpu: f32 = row.get(1)?;
            Ok(HistoryPoint {
                ts: row.get(0)?,
                cpu_total: cpu,
                cpu_min: row.get(2)?,
                cpu_max: row.get(3)?,
                mem_used: row.get::<_, i64>(4)? as u64,
                load_worker: row.get(5)?,
                load_holder: row.get(6)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // —— 以下三个方法给测试与诊断用 ——

    pub fn count_samples(&self) -> i64 {
        self.conn
            .query_row("SELECT COUNT(*) FROM samples", [], |row| row.get(0))
            .unwrap_or(-1)
    }

    /// 测试用：samples_1m 里早于 cutoff 的聚合点数（保留期清理的作用对象）。
    #[cfg(test)]
    pub fn count_minutes_before(&self, cutoff_ms: i64) -> i64 {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM samples_1m WHERE ts < ?1",
                rusqlite::params![cutoff_ms],
                |row| row.get(0),
            )
            .unwrap_or(-1)
    }

    /// 读一个整数 PRAGMA（如 `page_count`）。
    pub fn pragma_i64(&self, name: &str) -> i64 {
        self.conn
            .pragma_query_value(None, name, |row| row.get(0))
            .unwrap_or(-1)
    }

    /// 给库设页数上限：到达上限后再写会报磁盘已满。测试用它模拟写失败。
    pub fn set_max_page_count(&self, pages: i64) {
        self.conn
            .pragma_update(None, "max_page_count", pages)
            .expect("设置 max_page_count");
    }
}

/// 把损坏的库连同它的 WAL / SHM 伴生文件挪到一边。
fn quarantine(path: &Path, stamp: i64) -> std::io::Result<()> {
    std::fs::rename(path, format!("{}.corrupt-{stamp}", path.display()))?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", path.display()));
        match std::fs::rename(
            &sidecar,
            format!("{}.corrupt-{stamp}{suffix}", path.display()),
        ) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(ts: i64, cpu: f32) -> Snapshot {
        Snapshot {
            ts,
            cpu_total: cpu,
            cpu_iowait: 0.0,
            cpu_cores: vec![cpu; 2],
            mem_total: 8 << 30,
            mem_used: 1 << 30,
            mem_available: 7 << 30,
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker: cpu / 2.0,
            load_holder: 0.0,
        }
    }

    /// 数据库放在一个不存在的子目录里：`open` 应当顺手建出来。
    fn open() -> (tempfile::TempDir, Store, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("history.db");
        let store = Store::open(&path).unwrap();
        (dir, store, path)
    }

    fn scalar(store: &Store, sql: &str) -> i64 {
        store.conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn opens_in_wal_mode_with_the_baseline_schema() {
        let (_dir, store, _path) = open();
        let mode: String = store
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        for object in ["samples", "samples_1m", "events", "idx_events_ts"] {
            assert_eq!(
                scalar(
                    &store,
                    &format!("SELECT COUNT(*) FROM sqlite_master WHERE name = '{object}'")
                ),
                1,
                "缺少 {object}"
            );
        }
    }

    #[test]
    fn appends_a_batch_and_overwrites_duplicate_timestamps() {
        let (_dir, mut store, _path) = open();
        store
            .append_batch(&[sample(1000, 10.0), sample(2000, 20.0)])
            .unwrap();
        assert_eq!(store.count_samples(), 2);
        store.append_batch(&[sample(1000, 9.0)]).unwrap();
        assert_eq!(store.count_samples(), 2);
        let cpu: f32 = store
            .conn
            .query_row("SELECT cpu_total FROM samples WHERE ts = 1000", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(cpu, 9.0);
    }

    #[test]
    fn stores_the_per_core_vector_as_json() {
        let (_dir, mut store, _path) = open();
        store.append_batch(&[sample(1000, 10.0)]).unwrap();
        let cores: String = store
            .conn
            .query_row("SELECT cpu_cores FROM samples", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cores, "[10.0,10.0]");
    }

    #[test]
    fn reads_the_newest_events_first() {
        let (_dir, mut store, _path) = open();
        for ts in [1000, 2000, 3000] {
            store.add_event(ts, "info", &format!("事件 {ts}")).unwrap();
        }
        let rows = store.recent_events(2).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.ts).collect::<Vec<_>>(),
            vec![3000, 2000]
        );
        assert_eq!(
            rows[0],
            EventRow {
                ts: 3000,
                kind: "info".into(),
                message: "事件 3000".into()
            }
        );
    }

    #[test]
    fn a_corrupt_database_is_quarantined_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        std::fs::write(&path, vec![b'x'; 4096]).unwrap();
        assert!(matches!(Store::open(&path), Err(StoreError::Corrupt(_))));
        let (mut store, notice) = Store::open_recovering(&path).unwrap();
        let notice = notice.expect("应报告重建");
        assert!(notice.contains(".corrupt-"), "{notice}");
        store.append_batch(&[sample(1000, 1.0)]).unwrap();
        let quarantined: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".corrupt-"))
            .collect();
        assert_eq!(quarantined.len(), 1, "{quarantined:?}");
    }

    #[test]
    fn an_unwritable_location_is_an_io_error_not_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        let path = file.join("sub").join("history.db");
        assert!(matches!(Store::open(&path), Err(StoreError::Io(_))));
    }

    const HOUR_MS: i64 = 60 * 60_000;
    const DAY_MS: i64 = 24 * HOUR_MS;

    /// 写入 `minutes` 个整分钟的采样：每秒一条，CPU = 秒数（0–59）。
    fn fill_minutes(store: &mut Store, minutes: i64) {
        let samples: Vec<Snapshot> = (0..minutes * 60)
            .map(|i| sample(i * 1000, (i % 60) as f32))
            .collect();
        store.append_batch(&samples).unwrap();
    }

    #[test]
    fn finished_minutes_are_aggregated_with_min_avg_max() {
        let (_dir, mut store, _path) = open();
        fill_minutes(&mut store, 5);
        // 当前时间在第 6 分钟的中途：前 5 个整分钟已经结束
        let report = store.aggregate(5 * 60_000 + 30_000).unwrap();
        assert_eq!(report.minutes, 5);
        let (ts, min, avg, max): (i64, f32, f32, f32) = store
            .conn
            .query_row(
                "SELECT ts, cpu_min, cpu_avg, cpu_max FROM samples_1m WHERE ts = 120000",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!((ts, min, avg, max), (120_000, 0.0, 29.5, 59.0));
        // 再跑一次不会重复聚合
        assert_eq!(store.aggregate(5 * 60_000 + 30_000).unwrap().minutes, 0);
    }

    #[test]
    fn raw_rows_expire_after_fifteen_minutes() {
        let (_dir, mut store, _path) = open();
        fill_minutes(&mut store, 1);
        store.aggregate(16 * 60_000).unwrap();
        assert_eq!(store.count_samples(), 0, "这一分钟的采样都在 16 分钟之前");
        fill_minutes(&mut store, 1);
        store.aggregate(5 * 60_000).unwrap();
        assert_eq!(store.count_samples(), 60, "15 分钟内的原始行保留");
    }

    #[test]
    fn history_reads_raw_or_aggregated_points_depending_on_the_range() {
        let (_dir, mut store, _path) = open();
        fill_minutes(&mut store, 5);
        store.aggregate(5 * 60_000).unwrap();
        let raw = store.history(0, 5 * 60_000, 5 * 60_000).unwrap();
        assert_eq!(raw.len(), 300);
        assert_eq!(raw[7].cpu_total, 7.0);
        // 一小时之后再看同一段：读聚合点
        let aggregated = store.history(0, 5 * 60_000, 65 * 60_000).unwrap();
        assert_eq!(aggregated.len(), 5);
        assert_eq!(
            (
                aggregated[2].ts,
                aggregated[2].cpu_total,
                aggregated[2].cpu_min,
                aggregated[2].cpu_max
            ),
            (120_000, 29.5, 0.0, 59.0)
        );
    }

    #[test]
    fn cleanup_drops_rows_past_the_retention_period_and_caps_the_event_table() {
        let (_dir, mut store, _path) = open();
        let now = 10 * DAY_MS;
        let mut sql = String::from("BEGIN;");
        for i in 0..EVENTS_MAX_ROWS + 5 {
            sql.push_str(&format!(
                "INSERT INTO events (ts, kind, message) VALUES ({}, 'info', 'e{i}');",
                now - HOUR_MS + i
            ));
        }
        sql.push_str(&format!(
            "INSERT INTO events (ts, kind, message) VALUES ({}, 'info', 'expired');",
            now - 8 * DAY_MS
        ));
        sql.push_str(&format!(
            "INSERT INTO samples_1m (ts) VALUES ({});",
            now - 8 * DAY_MS
        ));
        sql.push_str(&format!(
            "INSERT INTO samples_1m (ts) VALUES ({});",
            now - 6 * DAY_MS
        ));
        sql.push_str("COMMIT;");
        store.conn.execute_batch(&sql).unwrap();
        let report = store.cleanup(7, now).unwrap();
        // 超期的聚合点 1 条；事件：超期 1 条，加上超出 10,000 行上限的最旧 5 条
        assert_eq!(
            report,
            CleanupReport {
                samples_1m: 1,
                events: 6
            }
        );
        assert_eq!(
            scalar(&store, "SELECT COUNT(*) FROM events"),
            EVENTS_MAX_ROWS
        );
        assert_eq!(
            store.recent_events(1).unwrap()[0].message,
            format!("e{}", EVENTS_MAX_ROWS + 4),
            "最新的事件必须留下"
        );
    }
}
