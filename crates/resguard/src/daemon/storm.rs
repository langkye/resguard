//! 崩溃风暴（架构说明 §7）：同一类子进程一分钟内退出超过 3 次 → 暂停 60 秒，并报一次 error。
//! worker 的暂停落在 `CpuState::suspended_until`（D 只降不升），holder 的暂停落在 `MemState::suspended_until`
//! （不重建、持有量不动）。状态按值进、按值出，不读真实时间。

use std::collections::VecDeque;

/// 滚动窗口内退出超过这个数就算风暴。
pub const STORM_EXITS: u32 = 3;
pub const STORM_WINDOW_MS: i64 = 60_000;
/// 风暴暂停的时长。
pub const STORM_HOLD_MS: i64 = 60_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Storm {
    /// 窗口内各次退出的时间（Unix 毫秒）。
    exits: VecDeque<i64>,
    hold_until: i64,
}

impl Storm {
    /// 记一次退出。第二个返回值：是否刚刚进入一次新的暂停（调用方据此记 error）。
    pub fn record(self, now_ms: i64) -> (Storm, bool) {
        let mut exits: VecDeque<i64> = self
            .exits
            .iter()
            .copied()
            .filter(|ts| now_ms - ts < STORM_WINDOW_MS)
            .collect();
        exits.push_back(now_ms);
        if exits.len() as u32 > STORM_EXITS {
            let just_started = !self.holding(now_ms);
            return (
                Storm {
                    exits: VecDeque::new(),
                    hold_until: now_ms + STORM_HOLD_MS,
                },
                just_started,
            );
        }
        (
            Storm {
                exits,
                hold_until: self.hold_until,
            },
            false,
        )
    }

    pub fn holding(&self, now_ms: i64) -> bool {
        now_ms < self.hold_until
    }

    /// 当前暂停的截止时间（Unix 毫秒）；没有暂停时是 0 或过去的某一刻。
    pub fn deadline(&self) -> i64 {
        self.hold_until
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_exits_in_a_minute_are_not_a_storm() {
        let mut storm = Storm::default();
        for tick in 0..3 {
            let (next, triggered) = storm.record(tick * 1_000);
            assert!(!triggered);
            assert!(!next.holding(tick * 1_000));
            storm = next;
        }
    }

    #[test]
    fn the_fourth_exit_within_a_minute_starts_a_hold() {
        let mut storm = Storm::default();
        for tick in 0..3 {
            storm = storm.record(tick * 1_000).0;
        }
        let (storm, triggered) = storm.record(3_000);
        assert!(triggered);
        assert!(storm.holding(62_999));
        assert!(!storm.holding(63_000), "60 秒后结束");
        assert_eq!(
            storm.deadline(),
            63_000,
            "控制律里的 suspended_until 直接取它"
        );
    }

    #[test]
    fn exits_older_than_the_window_are_forgotten() {
        let mut storm = Storm::default();
        for tick in [0, 10, 20] {
            storm = storm.record(tick * 1_000).0;
        }
        // 第 4 次退出离第 1 次已超过一分钟：窗口里只剩 3 次，不算风暴
        let (storm, triggered) = storm.record(61_000);
        assert!(!triggered);
        assert!(!storm.holding(61_000));
    }

    #[test]
    fn a_storm_during_a_hold_extends_it_without_reporting_a_new_one() {
        let mut storm = Storm::default();
        for tick in 0..4 {
            storm = storm.record(tick * 1_000).0;
        }
        for tick in 10..14 {
            let (next, triggered) = storm.record(tick * 1_000);
            assert!(!triggered, "暂停期内再次触发的只是延长，不重复报事件");
            storm = next;
        }
        assert!(storm.holding(72_999));
        assert!(!storm.holding(73_000));
    }
}
