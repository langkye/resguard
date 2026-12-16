//! 内存控制：单 holder + 安全底线（架构说明 §4.4）。状态机是纯函数，状态按值进、按值出。

use crate::model::Snapshot;

pub const MIB: u64 = 1 << 20;
/// 单 tick 最多申请 / 释放的字节数（释放比申请快）。
pub const STEP_UP_BYTES: u64 = 64 * MIB;
pub const STEP_DOWN_BYTES: u64 = 128 * MIB;
/// 回到 `safety_floor + 3%` 才重新填充。
pub const FLOOR_RESUME_MARGIN_PERCENT: f32 = 3.0;
/// 重填前指数退避：首次 5 秒，连续触底每次翻倍，上限 2 分钟。
pub const BACKOFF_INITIAL_MS: i64 = 5_000;
pub const BACKOFF_MAX_MS: i64 = 120_000;
/// Normal 状态连续满这么多 tick 后，退避指数复位。
pub const BACKOFF_RESET_NORMAL_TICKS: u32 = 60;

/// 第 `trips` 次连续触底后的等待时长。
pub fn backoff_ms(trips: u32) -> i64 {
    (BACKOFF_INITIAL_MS << trips.saturating_sub(1).min(10)).min(BACKOFF_MAX_MS)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemPhase {
    /// 跟踪目标。
    Normal,
    /// MemAvailable 低于底线，已全释放。
    FloorTripped,
    /// 回到恢复线后按减半速率重填，直到利用率进入目标带。
    Recovering,
    /// 已回到恢复线，等待退避结束再重填。
    Backoff,
}

impl MemPhase {
    pub fn label(self) -> &'static str {
        match self {
            MemPhase::Normal => "normal",
            MemPhase::FloorTripped => "floor-tripped",
            MemPhase::Recovering => "recovering",
            MemPhase::Backoff => "backoff",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemState {
    /// 命令持有量（字节）。实际驻留量由 holder 每秒上报，控制一律以实际驻留量为准（M4）。
    pub held_cmd: u64,
    pub phase: MemPhase,
    /// 上一个采样点的 MemAvailable：判断 holder 是不是在内存紧张时死掉的。
    pub last_available: u64,
    /// 是否要求过持有 holder（用来区分"holder 丢失"与"从未需要"）。
    pub holder_expected: bool,
    /// 连续触底次数（退避指数）。
    pub trips: u32,
    /// 退避截止时间（Unix 毫秒）。
    pub backoff_until: i64,
    /// Normal 状态连续 tick 数（退避复位用）。
    pub normal_ticks: u32,
    /// holder 崩溃风暴暂停的截止时间（Unix 毫秒）。期间不重建、持有量不动；底线迟滞照常（子计划 3 Task 25）。
    pub suspended_until: i64,
}

impl MemState {
    pub fn new() -> Self {
        Self {
            held_cmd: 0,
            phase: MemPhase::Normal,
            last_available: u64::MAX,
            holder_expected: false,
            trips: 0,
            backoff_until: 0,
            normal_ticks: 0,
            suspended_until: 0,
        }
    }
}

impl Default for MemState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemConfig {
    pub enabled: bool,
    pub target_percent: f32,
    pub deadband_percent: f32,
    pub safety_floor_percent: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemAction {
    pub target_bytes: u64,
    /// holder 不在而需要持有时为 true：下一 tick 重建。
    pub rebuild_holder: bool,
    /// false 表示内存维持已关闭，holder 应当结束。
    pub holder_needed: bool,
}

pub fn pct_bytes(total: u64, percent: f32) -> u64 {
    (total as f64 * percent as f64 / 100.0) as u64
}

/// holder 的块尺寸（M5）：总内存的 1%，限制在 1–64 MiB。
pub fn block_size_for(mem_total: u64) -> usize {
    (mem_total / 100).clamp(1024 * 1024, 64 * 1024 * 1024) as usize
}

/// 一个 tick。`held_res` 是 holder 上报的实际驻留量；`holder_alive` 为 false 表示 holder 进程不在。
pub fn step(
    state: MemState,
    s: &Snapshot,
    held_res: u64,
    holder_alive: bool,
    cfg: &MemConfig,
    now_ms: i64,
    allow_change: bool,
) -> (MemState, MemAction) {
    if !cfg.enabled {
        let off = MemState {
            held_cmd: 0,
            phase: MemPhase::Normal,
            holder_expected: false,
            ..state
        };
        return (
            off,
            MemAction {
                target_bytes: 0,
                rebuild_holder: false,
                holder_needed: false,
            },
        );
    }
    let total = s.mem_total;
    let floor = pct_bytes(total, cfg.safety_floor_percent);
    let resume = pct_bytes(
        total,
        cfg.safety_floor_percent + FLOOR_RESUME_MARGIN_PERCENT,
    );
    let suspended = now_ms < state.suspended_until;

    // 定案 M1：holder 被 OOM 杀或异常退出后 held 立即清零——旧进程的内存已不存在。
    if state.holder_expected && !holder_alive {
        // 退出时处于底线状态，或上一个采样点尚未回到恢复线：转入"底线触发"，等恢复线；否则下一 tick 直接重建。
        let to_floor = matches!(state.phase, MemPhase::FloorTripped | MemPhase::Backoff)
            || state.last_available < resume;
        let entered_floor = to_floor && state.phase != MemPhase::FloorTripped;
        let next = MemState {
            held_cmd: 0,
            phase: if to_floor {
                MemPhase::FloorTripped
            } else {
                state.phase
            },
            trips: state.trips.saturating_add(u32::from(entered_floor)),
            normal_ticks: 0,
            last_available: s.mem_available,
            holder_expected: false,
            ..state
        };
        return (
            next,
            MemAction {
                target_bytes: 0,
                rebuild_holder: false,
                holder_needed: true,
            },
        );
    }

    // 安全底线优先于目标；回到恢复线之后先退避一段，等待结束才按减半速率重填。
    let (phase, backoff_until) = match state.phase {
        MemPhase::Normal | MemPhase::Recovering if s.mem_available < floor => {
            (MemPhase::FloorTripped, state.backoff_until)
        }
        MemPhase::FloorTripped if s.mem_available >= resume => {
            (MemPhase::Backoff, now_ms + backoff_ms(state.trips))
        }
        // 等待期内内存又吃紧：回到触发态，重新等恢复线
        MemPhase::Backoff if s.mem_available < resume => {
            (MemPhase::FloorTripped, state.backoff_until)
        }
        MemPhase::Backoff if now_ms >= state.backoff_until => {
            (MemPhase::Recovering, state.backoff_until)
        }
        other => (other, state.backoff_until),
    };
    let entered_floor = phase == MemPhase::FloorTripped && state.phase != MemPhase::FloorTripped;
    let trips = if entered_floor {
        state.trips.saturating_add(1)
    } else {
        state.trips
    };
    if matches!(phase, MemPhase::FloorTripped | MemPhase::Backoff) {
        let next = MemState {
            held_cmd: 0,
            phase,
            trips,
            backoff_until,
            normal_ticks: 0,
            last_available: s.mem_available,
            holder_expected: state.holder_expected,
            ..state
        };
        return (
            next,
            MemAction {
                target_bytes: 0,
                rebuild_holder: false,
                holder_needed: true,
            },
        );
    }

    // S1：死区以实测利用率为准。误差 = 目标 − mem_used。
    let err = pct_bytes(total, cfg.target_percent) as i64 - s.mem_used as i64;
    let inside = err.unsigned_abs() <= pct_bytes(total, cfg.deadband_percent);
    let held_cmd = if allow_change && !suspended && !inside {
        // 速率限幅：恢复期减半
        let (up, down) = if phase == MemPhase::Recovering {
            (STEP_UP_BYTES / 2, STEP_DOWN_BYTES / 2)
        } else {
            (STEP_UP_BYTES, STEP_DOWN_BYTES)
        };
        // M4：需要的驻留量 = 实际驻留 + 误差。命令量向它逼近，单 tick 不超过限幅。
        (err + held_res as i64)
            .clamp(
                state.held_cmd as i64 - down as i64,
                state.held_cmd as i64 + up as i64,
            )
            .max(0) as u64
    } else {
        state.held_cmd
    };
    let phase = if phase == MemPhase::Recovering && inside {
        MemPhase::Normal
    } else {
        phase
    };
    // 退避复位：Normal 连续满 60 tick
    let normal_ticks = if phase == MemPhase::Normal {
        state.normal_ticks.saturating_add(1)
    } else {
        0
    };
    let trips = if normal_ticks >= BACKOFF_RESET_NORMAL_TICKS {
        0
    } else {
        state.trips
    };
    let rebuild_holder = !holder_alive && held_cmd > 0 && !suspended;
    let holder_expected = state.holder_expected || rebuild_holder;
    let next = MemState {
        held_cmd,
        phase,
        trips,
        backoff_until,
        normal_ticks,
        last_available: s.mem_available,
        holder_expected,
        ..state
    };
    (
        next,
        MemAction {
            target_bytes: held_cmd,
            rebuild_holder,
            holder_needed: true,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Snapshot;

    const GIB: u64 = 1024 * MIB;
    /// 与 `pct_bytes(8 GiB, 40%)` 是同一个整数（目标字节数）。
    const TARGET: u64 = 32 * GIB / 10;

    fn cfg() -> MemConfig {
        MemConfig {
            enabled: true,
            target_percent: 40.0,
            deadband_percent: 3.0,
            safety_floor_percent: 12.0,
        }
    }

    /// 8 GiB 机器：目标 3277 MiB，死区 246 MiB，底线 983 MiB，恢复线 1229 MiB。
    /// `used` 含 holder 的驻留量；MemAvailable 简化为 total − used。
    fn snap(used: u64) -> Snapshot {
        Snapshot {
            ts: 0,
            cpu_total: 0.0,
            cpu_iowait: 0.0,
            cpu_cores: vec![],
            mem_total: 8 * GIB,
            mem_used: used,
            mem_available: 8 * GIB - used,
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker: 0.0,
            load_holder: 0.0,
        }
    }

    /// 持有 `held` 字节、holder 在位的常规状态。
    fn filled(held: u64) -> MemState {
        MemState {
            held_cmd: held,
            holder_expected: true,
            ..MemState::new()
        }
    }

    #[test]
    fn filling_is_limited_to_64_mib_per_tick() {
        let (next, action) = step(MemState::new(), &snap(GIB), 0, true, &cfg(), 0, true);
        assert_eq!(next.held_cmd, 64 * MIB);
        assert_eq!(action.target_bytes, 64 * MIB);
        assert!(!action.rebuild_holder);
    }

    #[test]
    fn releasing_is_limited_to_128_mib_per_tick() {
        let held = 300 * MIB;
        let (next, _) = step(
            filled(held),
            &snap(TARGET + held),
            held,
            true,
            &cfg(),
            0,
            true,
        );
        assert_eq!(next.held_cmd, held - 128 * MIB);
    }

    #[test]
    fn inside_the_memory_deadband_the_hold_does_not_change() {
        // S1：deadband_percent = 3 → 8 GiB 的 3% = 246 MiB
        let held = GIB;
        let (next, _) = step(
            filled(held),
            &snap(TARGET + 200 * MIB),
            held,
            true,
            &cfg(),
            0,
            true,
        );
        assert_eq!(next.held_cmd, held);
        let (next, _) = step(
            filled(held),
            &snap(TARGET - 200 * MIB),
            held,
            true,
            &cfg(),
            0,
            true,
        );
        assert_eq!(next.held_cmd, held);
    }

    #[test]
    fn the_command_is_rebased_on_actual_residency() {
        // M4：命令 1024 MiB，但只有 600 MiB 真正驻留（其余被换出），利用率比目标低 300 MiB。
        // 需要的驻留量 = 实际驻留 + 误差 = 900 MiB，命令量应精确落到 900 MiB（映射 1024 MiB 已够用，
        // holder 把缺的页 touch 回来即可）。若按命令量计算，会误以为还差 300 + 424 MiB 而继续加码。
        let (next, _) = step(
            filled(1024 * MIB),
            &snap(TARGET - 300 * MIB),
            600 * MIB,
            true,
            &cfg(),
            0,
            true,
        );
        assert_eq!(next.held_cmd, 900 * MIB);
    }

    #[test]
    fn dropping_below_the_safety_floor_releases_everything_at_once() {
        let (next, action) = step(
            filled(GIB),
            &snap(8 * GIB - 900 * MIB),
            GIB,
            true,
            &cfg(),
            0,
            true,
        );
        assert_eq!(next.phase, MemPhase::FloorTripped);
        assert_eq!(next.held_cmd, 0);
        assert_eq!(action.target_bytes, 0);
    }

    #[test]
    fn the_floor_beats_the_deadband() {
        let held = GIB;
        let (next, _) = step(
            filled(held),
            &snap(TARGET + held),
            held,
            true,
            &cfg(),
            0,
            true,
        );
        assert_eq!(next.phase, MemPhase::Normal);
        let (next, _) = step(
            filled(held),
            &snap(8 * GIB - 900 * MIB),
            held,
            true,
            &cfg(),
            0,
            true,
        );
        assert_eq!(next.held_cmd, 0);
    }

    #[test]
    fn nothing_is_refilled_until_mem_available_recovers_past_the_resume_line() {
        let tripped = MemState {
            phase: MemPhase::FloorTripped,
            ..MemState::new()
        };
        // 高于底线（983 MiB）但还没到恢复线（1229 MiB）
        let (next, action) = step(
            tripped,
            &snap(8 * GIB - 1100 * MIB),
            0,
            true,
            &cfg(),
            0,
            true,
        );
        assert_eq!(next.phase, MemPhase::FloorTripped);
        assert_eq!(next.held_cmd, 0);
        assert!(!action.rebuild_holder);
    }

    #[test]
    fn after_the_backoff_the_refill_runs_at_half_rate() {
        let waiting = MemState {
            phase: MemPhase::Backoff,
            trips: 1,
            backoff_until: 5_000,
            ..MemState::new()
        };
        let (still, _) = step(waiting, &snap(GIB), 0, false, &cfg(), 4_999, true);
        assert_eq!(still.phase, MemPhase::Backoff);
        assert_eq!(still.held_cmd, 0);
        let (refilling, action) = step(waiting, &snap(GIB), 0, false, &cfg(), 5_000, true);
        assert_eq!(refilling.phase, MemPhase::Recovering);
        assert_eq!(refilling.held_cmd, 32 * MIB, "重填速率减半");
        assert!(action.rebuild_holder);
    }

    #[test]
    fn recovery_ends_once_utilization_is_back_inside_the_target_band() {
        let recovering = MemState {
            held_cmd: 32 * MIB,
            phase: MemPhase::Recovering,
            holder_expected: true,
            ..MemState::new()
        };
        let (next, _) = step(recovering, &snap(TARGET), 32 * MIB, true, &cfg(), 0, true);
        assert_eq!(next.phase, MemPhase::Normal);
    }

    #[test]
    fn holder_lost_outside_floor_state_is_rebuilt_next_tick_at_normal_rate() {
        let held = GIB;
        let (next, action) = step(filled(held), &snap(GIB), 0, false, &cfg(), 0, true);
        assert_eq!(next.held_cmd, 0, "定案 M1：held 立即清零");
        assert!(!action.rebuild_holder);
        let (next, action) = step(next, &snap(GIB), 0, false, &cfg(), 1000, true);
        assert_eq!(next.held_cmd, 64 * MIB);
        assert!(action.rebuild_holder);
    }

    #[test]
    fn holder_lost_while_in_floor_state_waits_for_the_resume_line() {
        let tripped = MemState {
            phase: MemPhase::FloorTripped,
            holder_expected: true,
            ..MemState::new()
        };
        // holder 被 OOM 杀，内存随之释放：下一个采样点已经在恢复线之上
        let (next, action) = step(tripped, &snap(GIB), 0, false, &cfg(), 0, true);
        assert_eq!(next.phase, MemPhase::FloorTripped);
        assert!(!action.rebuild_holder, "清账的这一个 tick 不重建");
        // 回到恢复线：先退避一段，等够了才按减半速率重填
        let (waiting, action) = step(next, &snap(GIB), 0, false, &cfg(), 1_000, true);
        assert_eq!(waiting.phase, MemPhase::Backoff);
        assert_eq!(waiting.backoff_until, 6_000, "1 秒时进入退避，等 5 秒");
        assert!(!action.rebuild_holder);
        let (next, action) = step(waiting, &snap(GIB), 0, false, &cfg(), 6_000, true);
        assert!(action.rebuild_holder);
        assert_eq!(next.held_cmd, 32 * MIB, "重填速率减半");
    }

    #[test]
    fn holder_killed_under_pressure_before_the_floor_was_seen_is_treated_as_a_floor_trip() {
        // 上一个采样点尚未回到恢复线（内存紧张），holder 随后被 OOM 杀：不能按"不在底线状态"立即重建
        let pressured = MemState {
            held_cmd: GIB,
            holder_expected: true,
            last_available: 1100 * MIB,
            ..MemState::new()
        };
        let (next, action) = step(pressured, &snap(GIB), 0, false, &cfg(), 0, true);
        assert_eq!(next.held_cmd, 0);
        assert_eq!(next.phase, MemPhase::FloorTripped);
        assert!(!action.rebuild_holder);
    }

    #[test]
    fn a_disabled_memory_section_releases_and_retires_the_holder() {
        let (next, action) = step(
            filled(GIB),
            &snap(2 * GIB),
            GIB,
            true,
            &MemConfig {
                enabled: false,
                ..cfg()
            },
            0,
            true,
        );
        assert_eq!(next.held_cmd, 0);
        assert_eq!(
            action,
            MemAction {
                target_bytes: 0,
                rebuild_holder: false,
                holder_needed: false
            }
        );
    }

    #[test]
    fn while_sampling_is_paused_the_hold_is_frozen_but_the_floor_still_releases() {
        let held = GIB;
        let (next, _) = step(filled(held), &snap(GIB), held, true, &cfg(), 0, false);
        assert_eq!(next.held_cmd, held);
        let (next, _) = step(
            filled(held),
            &snap(8 * GIB - 100 * MIB),
            held,
            true,
            &cfg(),
            0,
            false,
        );
        assert_eq!(next.held_cmd, 0);
    }

    #[test]
    fn block_size_is_one_percent_of_total_memory_clamped_to_1_to_64_mib() {
        // M5：小内存机器上 64 MB 的块比内存死区还大，会造成量化振荡
        assert_eq!(block_size_for(512 * MIB), (512 * MIB / 100) as usize);
        assert_eq!(block_size_for(64 * MIB), 1024 * 1024); // 下限 1 MiB
        assert_eq!(block_size_for(8 * GIB), 64 * 1024 * 1024); // 上限 64 MiB
    }

    #[test]
    fn backoff_doubles_per_consecutive_trip_up_to_two_minutes() {
        assert_eq!(backoff_ms(1), 5_000);
        assert_eq!(backoff_ms(2), 10_000);
        assert_eq!(backoff_ms(3), 20_000);
        assert_eq!(backoff_ms(4), 40_000);
        assert_eq!(backoff_ms(5), 80_000);
        assert_eq!(backoff_ms(6), 120_000);
        assert_eq!(backoff_ms(20), 120_000);
    }

    #[test]
    fn refill_waits_out_the_backoff_after_the_resume_line() {
        let tripped = MemState {
            phase: MemPhase::FloorTripped,
            trips: 1,
            ..MemState::new()
        };
        let (waiting, action) = step(tripped, &snap(GIB), 0, false, &cfg(), 10_000, true);
        assert_eq!(waiting.phase, MemPhase::Backoff);
        assert_eq!(waiting.held_cmd, 0);
        assert!(!action.rebuild_holder);
        let (still, _) = step(waiting, &snap(GIB), 0, false, &cfg(), 14_999, true);
        assert_eq!(still.phase, MemPhase::Backoff);
        let (refilling, action) = step(waiting, &snap(GIB), 0, false, &cfg(), 15_000, true);
        assert_eq!(refilling.phase, MemPhase::Recovering);
        assert!(action.rebuild_holder);
    }

    #[test]
    fn a_second_trip_waits_longer_than_the_first() {
        let (first, _) = step(
            MemState::new(),
            &snap(8 * GIB - 100 * MIB),
            0,
            true,
            &cfg(),
            0,
            true,
        );
        assert_eq!(first.trips, 1);
        let (waiting, _) = step(first, &snap(GIB), 0, true, &cfg(), 1_000, true);
        assert_eq!(waiting.backoff_until, 6_000);
        let (tripped_again, _) = step(
            waiting,
            &snap(8 * GIB - 100 * MIB),
            0,
            true,
            &cfg(),
            2_000,
            true,
        );
        assert_eq!(tripped_again.trips, 2);
        let (waiting, _) = step(tripped_again, &snap(GIB), 0, true, &cfg(), 3_000, true);
        assert_eq!(waiting.backoff_until, 13_000);
    }

    #[test]
    fn trips_reset_after_a_minute_of_normal_operation() {
        let mut state = MemState {
            trips: 4,
            ..MemState::new()
        };
        for tick in 0..59 {
            state = step(
                state,
                &snap(TARGET + state.held_cmd),
                state.held_cmd,
                true,
                &cfg(),
                tick * 1000,
                true,
            )
            .0;
        }
        assert_eq!(state.trips, 4);
        state = step(
            state,
            &snap(TARGET + state.held_cmd),
            state.held_cmd,
            true,
            &cfg(),
            59_000,
            true,
        )
        .0;
        assert_eq!(state.trips, 0);
    }

    #[test]
    fn while_suspended_the_holder_is_not_rebuilt_and_the_hold_does_not_move() {
        // holder 在常规状态下退出并清账之后，进入崩溃风暴暂停（子计划 3 Task 25）：不重建、持有量不动
        let suspended = MemState {
            suspended_until: 60_000,
            ..MemState::new()
        };
        let (next, action) = step(suspended, &snap(GIB), 0, false, &cfg(), 5_000, true);
        assert!(!action.rebuild_holder);
        assert_eq!(next.held_cmd, 0);
        // 暂停结束：按常规控制律重填
        let (next, action) = step(suspended, &snap(GIB), 0, false, &cfg(), 60_000, true);
        assert!(action.rebuild_holder);
        assert_eq!(next.held_cmd, 64 * MIB);
    }

    #[test]
    fn suspension_keeps_the_floor_logic_and_the_half_rate_refill() {
        // 恢复期内进入暂停：底线迟滞照常，减半速率不丢
        let suspended = MemState {
            phase: MemPhase::Recovering,
            suspended_until: 60_000,
            ..MemState::new()
        };
        let (next, action) = step(suspended, &snap(GIB), 0, false, &cfg(), 5_000, true);
        assert_eq!(next.phase, MemPhase::Recovering);
        assert_eq!(next.held_cmd, 0);
        assert!(!action.rebuild_holder);
        let (next, action) = step(suspended, &snap(GIB), 0, false, &cfg(), 60_000, true);
        assert!(action.rebuild_holder);
        assert_eq!(next.held_cmd, 32 * MIB, "重填速率仍减半");
        let (next, _) = step(
            suspended,
            &snap(8 * GIB - 900 * MIB),
            0,
            false,
            &cfg(),
            5_000,
            true,
        );
        assert_eq!(
            next.phase,
            MemPhase::FloorTripped,
            "暂停期内跌破底线照常处理"
        );
    }
}
