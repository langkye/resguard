//! SQLite 存储：打开、写入、降采样、清理、查询路由、损坏恢复。

use std::fmt;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, ErrorCode};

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
        if is_corruption(&e) { StoreError::Corrupt(e.to_string()) } else { StoreError::Io(e.to_string()) }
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
    path: PathBuf,
}

impl Store {
    /// 打开（或新建）库。父目录不存在时一并建出。库损坏时返回 `StoreError::Corrupt`。
    pub fn open(path: &Path) -> Result<Store, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| StoreError::Io(format!("创建数据目录失败：{e}")))?;
        }
        let conn = Connection::open(path)?;
        // auto_vacuum 只对空库或 VACUUM 之后生效，所以放在建表之前。
        // auto_vacuum 与 synchronous 只认数字：INCREMENTAL = 2，NORMAL = 1。
        conn.pragma_update(None, "auto_vacuum", 2)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", 1)?;
        conn.execute_batch(schema::SCHEMA_SQL)?;
        Ok(Self { conn, path: path.to_path_buf() })
    }

    /// 打开库；遇到损坏就把旧库改名为 `<原文件>.corrupt-<ts>`，新建空库。
    /// 返回提示文字（发生了重建时为 `Some`）。
    pub fn open_recovering(path: &Path) -> Result<(Store, Option<String>), StoreError> {
        match Store::open(path) {
            Ok(store) => Ok((store, None)),
            Err(StoreError::Corrupt(message)) => {
                quarantine(path, crate::time::now_ms()).map_err(|e| StoreError::Io(format!("隔离损坏的数据库失败：{e}")))?;
                let store = Store::open(path)?;
                let name = path.file_name().map_or_else(|| String::from("history.db"), |n| n.to_string_lossy().into_owned());
                Ok((store, Some(format!("数据库损坏（{message}），旧库已改名为 {name}.corrupt-*，已新建空库"))))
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
                let cores = serde_json::to_string(&s.cpu_cores).map_err(|e| StoreError::Io(e.to_string()))?;
                stmt.execute(params![s.ts, s.cpu_total, s.cpu_iowait, cores, s.mem_used as i64, s.mem_total as i64, s.swap_used as i64, s.loadavg1, s.load_worker, s.load_holder])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn add_event(&mut self, ts: i64, kind: &str, message: &str) -> Result<(), StoreError> {
        self.conn.execute("INSERT INTO events (ts, kind, message) VALUES (?1, ?2, ?3)", params![ts, kind, message])?;
        Ok(())
    }

    /// 最近的事件，新的在前。
    pub fn recent_events(&self, limit: u32) -> Result<Vec<EventRow>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT ts, kind, message FROM events ORDER BY ts DESC, rowid DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit], |row| Ok(EventRow { ts: row.get(0)?, kind: row.get(1)?, message: row.get(2)? }))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // —— 以下三个方法给测试与诊断用 ——

    pub fn count_samples(&self) -> i64 {
        self.conn.query_row("SELECT COUNT(*) FROM samples", [], |row| row.get(0)).unwrap_or(-1)
    }

    /// 读一个整数 PRAGMA（如 `page_count`）。
    pub fn pragma_i64(&self, name: &str) -> i64 {
        self.conn.pragma_query_value(None, name, |row| row.get(0)).unwrap_or(-1)
    }

    /// 给库设页数上限：到达上限后再写会报磁盘已满。测试用它模拟写失败。
    pub fn set_max_page_count(&self, pages: i64) {
        self.conn.pragma_update(None, "max_page_count", pages).expect("设置 max_page_count");
    }
}

/// 把损坏的库连同它的 WAL / SHM 伴生文件挪到一边。
fn quarantine(path: &Path, stamp: i64) -> std::io::Result<()> {
    std::fs::rename(path, format!("{}.corrupt-{stamp}", path.display()))?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", path.display()));
        match std::fs::rename(&sidecar, format!("{}.corrupt-{stamp}{suffix}", path.display())) {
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
        let mode: String = store.conn.query_row("PRAGMA journal_mode", [], |row| row.get(0)).unwrap();
        assert_eq!(mode, "wal");
        for object in ["samples", "samples_1m", "events", "idx_events_ts"] {
            assert_eq!(scalar(&store, &format!("SELECT COUNT(*) FROM sqlite_master WHERE name = '{object}'")), 1, "缺少 {object}");
        }
    }

    #[test]
    fn appends_a_batch_and_overwrites_duplicate_timestamps() {
        let (_dir, mut store, _path) = open();
        store.append_batch(&[sample(1000, 10.0), sample(2000, 20.0)]).unwrap();
        assert_eq!(store.count_samples(), 2);
        store.append_batch(&[sample(1000, 9.0)]).unwrap();
        assert_eq!(store.count_samples(), 2);
        let cpu: f32 = store.conn.query_row("SELECT cpu_total FROM samples WHERE ts = 1000", [], |row| row.get(0)).unwrap();
        assert_eq!(cpu, 9.0);
    }

    #[test]
    fn stores_the_per_core_vector_as_json() {
        let (_dir, mut store, _path) = open();
        store.append_batch(&[sample(1000, 10.0)]).unwrap();
        let cores: String = store.conn.query_row("SELECT cpu_cores FROM samples", [], |row| row.get(0)).unwrap();
        assert_eq!(cores, "[10.0,10.0]");
    }

    #[test]
    fn reads_the_newest_events_first() {
        let (_dir, mut store, _path) = open();
        for ts in [1000, 2000, 3000] {
            store.add_event(ts, "info", &format!("事件 {ts}")).unwrap();
        }
        let rows = store.recent_events(2).unwrap();
        assert_eq!(rows.iter().map(|r| r.ts).collect::<Vec<_>>(), vec![3000, 2000]);
        assert_eq!(rows[0], EventRow { ts: 3000, kind: "info".into(), message: "事件 3000".into() });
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
        let quarantined: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.contains(".corrupt-")).collect();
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
}
