//! SQLite 表结构（架构说明 §3）。只增不改；以后变更时在这里追加 `ALTER TABLE`。

pub const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS samples (
    ts          INTEGER PRIMARY KEY,      -- Unix 毫秒
    cpu_total   REAL NOT NULL,
    cpu_iowait  REAL NOT NULL DEFAULT 0,
    cpu_cores   TEXT NOT NULL,            -- JSON 数组
    mem_used    INTEGER NOT NULL,
    mem_total   INTEGER NOT NULL,
    swap_used   INTEGER NOT NULL DEFAULT 0,
    loadavg1    REAL NOT NULL DEFAULT 0,
    load_worker REAL NOT NULL DEFAULT 0,
    load_holder REAL NOT NULL DEFAULT 0
);

-- 1 分钟降采样（趋势图的数据源）
CREATE TABLE IF NOT EXISTS samples_1m (
    ts          INTEGER PRIMARY KEY,      -- 分钟起始毫秒
    cpu_min     REAL, cpu_avg REAL, cpu_max REAL,
    mem_min     INTEGER, mem_avg INTEGER, mem_max INTEGER,
    worker_avg  REAL,
    holder_avg  REAL
);

-- 事件（启停、worker 增减、错误、配置变更）
CREATE TABLE IF NOT EXISTS events (
    ts      INTEGER,
    kind    TEXT NOT NULL,                -- info | warn | error | control
    message TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_ts ON events(ts);
";
