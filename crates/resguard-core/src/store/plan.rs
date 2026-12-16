//! 降采样与查询路由的时间算术（架构说明 §3）。纯函数，不碰 SQLite。

pub const MINUTE_MS: i64 = 60_000;
/// 原始采样的保留窗口。
pub const RAW_RETENTION_MS: i64 = 15 * MINUTE_MS;
/// 不超过这个时长的区间读原始表。
pub const RAW_QUERY_MAX_MS: i64 = 10 * MINUTE_MS;

/// 所在分钟的起点。
pub fn minute_start(ts_ms: i64) -> i64 {
    ts_ms - ts_ms.rem_euclid(MINUTE_MS)
}

/// 尚未聚合、且已经整分钟结束的区间 `[from, to)`。不含当前分钟。
pub fn completed_minute_range(now_ms: i64, aggregated_until_ms: i64) -> (i64, i64) {
    let from = minute_start(aggregated_until_ms).max(aggregated_until_ms);
    let to = minute_start(now_ms);
    (from.min(to), to)
}

/// 一个查询要读的两段：`None` 表示这一段不需要读。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryPlan {
    pub aggregated: Option<(i64, i64)>,
    pub raw: Option<(i64, i64)>,
}

/// 查询路由：区间 ≤ 10 分钟且落在原始保留窗口内读原始表；已被聚合覆盖的读聚合表；跨边界的两表拼接。
pub fn history_plan(
    from_ms: i64,
    to_ms: i64,
    now_ms: i64,
    aggregated_until_ms: i64,
) -> HistoryPlan {
    let none = HistoryPlan {
        aggregated: None,
        raw: None,
    };
    if to_ms <= from_ms {
        return none;
    }
    let raw_window_start = now_ms - RAW_RETENTION_MS;
    if to_ms - from_ms <= RAW_QUERY_MAX_MS && from_ms >= raw_window_start {
        return HistoryPlan {
            aggregated: None,
            raw: Some((from_ms, to_ms)),
        };
    }
    if to_ms <= aggregated_until_ms {
        return HistoryPlan {
            aggregated: Some((from_ms, to_ms)),
            raw: None,
        };
    }
    // 跨边界：最近 10 分钟读原始表，更早的读聚合表
    let split = (to_ms - RAW_QUERY_MAX_MS)
        .max(from_ms)
        .max(raw_window_start);
    HistoryPlan {
        aggregated: Some((from_ms, split)),
        raw: Some((split, to_ms)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000_000;
    const HOUR: i64 = 60 * MINUTE_MS;

    #[test]
    fn a_timestamp_maps_to_its_minute_start() {
        assert_eq!(minute_start(61_999), 60_000);
        assert_eq!(minute_start(60_000), 60_000);
    }

    #[test]
    fn only_whole_finished_minutes_are_due_for_aggregation() {
        assert_eq!(
            completed_minute_range(10 * MINUTE_MS + 5_000, 0),
            (0, 10 * MINUTE_MS),
            "当前分钟不聚合"
        );
        assert_eq!(
            completed_minute_range(10 * MINUTE_MS + 5_000, 5 * MINUTE_MS),
            (5 * MINUTE_MS, 10 * MINUTE_MS)
        );
        assert_eq!(
            completed_minute_range(10 * MINUTE_MS, 24 * MINUTE_MS),
            (10 * MINUTE_MS, 10 * MINUTE_MS),
            "聚合进度超前时无事可做"
        );
    }

    #[test]
    fn recent_short_ranges_read_the_raw_table() {
        let plan = history_plan(NOW - 5 * MINUTE_MS, NOW, NOW, NOW - MINUTE_MS);
        assert_eq!(
            plan,
            HistoryPlan {
                aggregated: None,
                raw: Some((NOW - 5 * MINUTE_MS, NOW))
            }
        );
        // 整整 10 分钟、起点仍在 15 分钟窗口内：还是原始表
        let plan = history_plan(
            NOW - 12 * MINUTE_MS,
            NOW - 2 * MINUTE_MS,
            NOW,
            NOW - MINUTE_MS,
        );
        assert_eq!(
            plan,
            HistoryPlan {
                aggregated: None,
                raw: Some((NOW - 12 * MINUTE_MS, NOW - 2 * MINUTE_MS))
            }
        );
    }

    #[test]
    fn long_recent_ranges_are_stitched_from_both_tables() {
        let plan = history_plan(NOW - 12 * MINUTE_MS, NOW, NOW, NOW - MINUTE_MS);
        assert_eq!(
            plan.aggregated,
            Some((NOW - 12 * MINUTE_MS, NOW - 10 * MINUTE_MS))
        );
        assert_eq!(plan.raw, Some((NOW - 10 * MINUTE_MS, NOW)));
    }

    #[test]
    fn old_ranges_read_only_the_aggregated_table() {
        let plan = history_plan(NOW - 3 * HOUR, NOW - HOUR, NOW, NOW - MINUTE_MS);
        assert_eq!(
            plan,
            HistoryPlan {
                aggregated: Some((NOW - 3 * HOUR, NOW - HOUR)),
                raw: None
            }
        );
    }

    #[test]
    fn when_aggregation_lags_the_range_is_stitched_at_the_raw_window_edge() {
        // 聚合进度落后（例如刚启动、聚合表还是空的）：窗口外读聚合，窗口内读原始
        let plan = history_plan(
            NOW - 16 * MINUTE_MS,
            NOW - 8 * MINUTE_MS,
            NOW,
            NOW - 20 * MINUTE_MS,
        );
        assert_eq!(
            plan.aggregated,
            Some((NOW - 16 * MINUTE_MS, NOW - 15 * MINUTE_MS))
        );
        assert_eq!(plan.raw, Some((NOW - 15 * MINUTE_MS, NOW - 8 * MINUTE_MS)));
    }

    #[test]
    fn an_empty_range_queries_nothing() {
        assert_eq!(
            history_plan(NOW, NOW, NOW, 0),
            HistoryPlan {
                aggregated: None,
                raw: None
            }
        );
    }
}
