//! CPU 控制回路：死区 + 比例步进，步进对象是占空比总预算 D（架构说明 §4.2）。

use crate::model::Snapshot;

/// 处于 above 连续多少个 tick 才下调。
pub const ABOVE_TICKS_TO_ACT: u32 = 2;
const D_EPSILON: f32 = 1e-4;

/// EMA 半衰期（tick）。
pub const GAIN_HALF_LIFE_TICKS: f32 = 10.0;
/// D 低于此值时不更新增益：此时 `load_worker` 只有一两个时钟滴答（10 ms 一个），比值噪声过大。
/// 基线写的是「D > 0 时更新」，这里是计划加的鲁棒性下限（总览 D-8）。
pub const MIN_D_FOR_GAIN_UPDATE: f32 = 0.1;
pub const GAIN_MIN: f32 = 0.01;
pub const GAIN_MAX: f32 = 100.0;
/// 增益下限 = 理论值（`100 / ncpu`）的比例。观测被系统性低估时（如 macOS 把 rusage 的 Mach tick 当纳秒、低估 41.67 倍），
/// EMA 会把增益拖向「低估值 / D」的吸引子。下限把估计钉在半理论值，
/// 控制步长至多为采用理论增益时的两倍；误差较大或 max_workers 较小时仍可能触顶。
/// 该护栏在测量回归仿真中阻止自持硬切换；真实增益低于下限时会低估所需 D，收敛较慢。
pub const GAIN_FLOOR_RATIO: f32 = 0.5;

/// EMA 平滑系数：`half_life_ticks` 个 tick 后误差减半。
pub fn ema_alpha(half_life_ticks: f32) -> f32 {
    1.0 - 0.5f32.powf(1.0 / half_life_ticks)
}

/// 观测值 = 上一个采样区间的 load_worker / 那个区间生效的 D，再做 EMA。
fn update_gain(d: f32, gain: f32, load_worker: f32, gain_floor: f32) -> f32 {
    if d < MIN_D_FOR_GAIN_UPDATE || !load_worker.is_finite() {
        return gain;
    }
    let observed = load_worker / d;
    (gain + ema_alpha(GAIN_HALF_LIFE_TICKS) * (observed - gain))
        .clamp(gain_floor.max(GAIN_MIN), GAIN_MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Below,
    Inside,
    Above,
}

impl Zone {
    pub fn label(self) -> &'static str {
        match self {
            Zone::Below => "below",
            Zone::Inside => "inside",
            Zone::Above => "above",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuState {
    /// 占空比总预算 D，单位：满负荷 worker 当量。
    pub d: f32,
    /// 一个满负荷 worker 贡献的整机百分比（在线估计）。
    pub gain: f32,
    /// 增益估计的下限：`100 / ncpu × GAIN_FLOOR_RATIO`，随状态走。
    pub gain_floor: f32,
    /// 连续处于 above 的 tick 数。
    pub above_ticks: u32,
    /// 崩溃风暴暂停增减的截止时间（Unix 毫秒）。
    pub suspended_until: i64,
}

impl CpuState {
    /// 增益初值取理论值 `100 / ncpu`。
    pub fn new(ncpu: usize) -> Self {
        let theory = 100.0 / ncpu.max(1) as f32;
        Self {
            d: 0.0,
            gain: theory,
            gain_floor: theory * GAIN_FLOOR_RATIO,
            above_ticks: 0,
            suspended_until: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuConfig {
    pub enabled: bool,
    pub target: f32,
    pub deadband: f32,
    pub max_workers: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuAction {
    pub zone: Zone,
    pub d: f32,
    /// ceil(D)，只在 D 跨过整数时变化。
    pub desired_workers: u32,
    /// D 已到上限仍低于目标。
    pub saturated: bool,
}

pub fn classify(cpu_total: f32, cfg: &CpuConfig) -> Zone {
    if cpu_total < cfg.target - cfg.deadband {
        Zone::Below
    } else if cpu_total > cfg.target + cfg.deadband {
        Zone::Above
    } else {
        Zone::Inside
    }
}

/// `worker_count = ceil(D)`；与整数相差不到 1e-4 的 D 按该整数计，避免浮点噪声造成 spawn/kill 抖动。
pub fn desired_workers(d: f32) -> u32 {
    if d <= D_EPSILON {
        return 0;
    }
    let near = d.round();
    let d = if (near - d).abs() < D_EPSILON {
        near
    } else {
        d
    };
    d.ceil() as u32
}

/// 一个 tick 的控制律。`allow_change = false`（采样连续失败后的暂停期）时 D 不动。
pub fn step(
    state: CpuState,
    s: &Snapshot,
    cfg: &CpuConfig,
    now_ms: i64,
    allow_change: bool,
) -> (CpuState, CpuAction) {
    if !cfg.enabled {
        let reset = CpuState {
            d: 0.0,
            above_ticks: 0,
            ..state
        };
        return (
            reset,
            CpuAction {
                zone: Zone::Inside,
                d: 0.0,
                desired_workers: 0,
                saturated: false,
            },
        );
    }
    let gain = update_gain(state.d, state.gain, s.load_worker, state.gain_floor);
    let zone = classify(s.cpu_total, cfg);
    let above_ticks = if zone == Zone::Above {
        state.above_ticks.saturating_add(1)
    } else {
        0
    };
    // 上限可能被配置重载调小：先压到当前上限，D 不会越过它
    let mut d = state.d.min(cfg.max_workers as f32);
    if allow_change {
        let suspended = now_ms < state.suspended_until;
        d = match zone {
            Zone::Below if !suspended => {
                (d + (cfg.target - s.cpu_total) / state.gain).min(cfg.max_workers as f32)
            }
            Zone::Above if above_ticks >= ABOVE_TICKS_TO_ACT => {
                (d - (s.cpu_total - cfg.target) / state.gain).max(0.0)
            }
            _ => d,
        };
    }
    let next = CpuState {
        d,
        gain,
        gain_floor: state.gain_floor,
        above_ticks,
        suspended_until: state.suspended_until,
    };
    let saturated = zone == Zone::Below && (cfg.max_workers as f32 - d).abs() < D_EPSILON;
    (
        next,
        CpuAction {
            zone,
            d,
            desired_workers: desired_workers(d),
            saturated,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> CpuConfig {
        CpuConfig {
            enabled: true,
            target: 30.0,
            deadband: 5.0,
            max_workers: 4,
        }
    }

    fn snap(cpu: f32, load_worker: f32) -> Snapshot {
        Snapshot {
            ts: 0,
            cpu_total: cpu,
            cpu_iowait: 0.0,
            cpu_cores: vec![0.0; 4],
            mem_total: 8 << 30,
            mem_used: 0,
            mem_available: 8 << 30,
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker,
            load_holder: 0.0,
        }
    }

    fn state(d: f32, gain: f32) -> CpuState {
        CpuState {
            d,
            gain,
            gain_floor: 12.5,
            above_ticks: 0,
            suspended_until: 0,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn zone_boundaries_follow_target_and_deadband() {
        assert_eq!(classify(24.9, &cfg()), Zone::Below);
        assert_eq!(classify(25.0, &cfg()), Zone::Inside);
        assert_eq!(classify(35.0, &cfg()), Zone::Inside);
        assert_eq!(classify(35.1, &cfg()), Zone::Above);
    }

    #[test]
    fn below_adds_budget_proportional_to_the_gap() {
        let (_, action) = step(state(0.0, 25.0), &snap(20.0, 0.0), &cfg(), 0, true);
        assert!(close(action.d, 0.4), "{}", action.d); // (30 − 20) / 25
        assert_eq!(action.desired_workers, 1);
    }

    #[test]
    fn above_acts_only_after_two_consecutive_ticks() {
        let (next, action) = step(state(1.0, 25.0), &snap(40.0, 25.0), &cfg(), 0, true);
        assert_eq!(action.zone, Zone::Above);
        assert!(close(action.d, 1.0), "第一个 above tick 不动作");
        assert_eq!(next.above_ticks, 1);
        let (_, action) = step(next, &snap(40.0, 25.0), &cfg(), 1000, true);
        assert!(close(action.d, 0.6), "{}", action.d); // 1 − (40 − 30) / 25
    }

    #[test]
    fn leaving_above_resets_the_counter() {
        let (next, _) = step(state(1.0, 25.0), &snap(40.0, 25.0), &cfg(), 0, true);
        let (next, _) = step(next, &snap(30.0, 25.0), &cfg(), 1000, true);
        assert_eq!(next.above_ticks, 0);
    }

    #[test]
    fn inside_keeps_d() {
        let (next, action) = step(state(1.23, 25.0), &snap(31.0, 30.75), &cfg(), 0, true);
        assert!(close(next.d, 1.23));
        assert_eq!(action.desired_workers, 2);
    }

    #[test]
    fn d_never_goes_below_zero() {
        let (next, _) = step(state(1.0, 25.0), &snap(40.0, 25.0), &cfg(), 0, true);
        let (next, _) = step(next, &snap(90.0, 0.0), &cfg(), 1000, true);
        assert_eq!(next.d, 0.0);
    }

    #[test]
    fn disabled_means_no_budget_and_no_workers() {
        let (next, action) = step(
            state(2.5, 25.0),
            &snap(10.0, 60.0),
            &CpuConfig {
                enabled: false,
                ..cfg()
            },
            0,
            true,
        );
        assert_eq!(next.d, 0.0);
        assert_eq!(action.desired_workers, 0);
        assert!(!action.saturated);
    }

    #[test]
    fn budget_is_capped_at_max_workers_and_saturation_is_reported() {
        let (next, action) = step(state(3.9, 25.0), &snap(0.0, 0.0), &cfg(), 0, true);
        assert!(close(next.d, 4.0));
        assert!(action.saturated);
        assert_eq!(action.desired_workers, 4);
    }

    #[test]
    fn paused_sampling_leaves_d_untouched() {
        let (next, _) = step(state(1.0, 25.0), &snap(5.0, 0.0), &cfg(), 0, false);
        assert!(close(next.d, 1.0));
    }

    #[test]
    fn suspension_blocks_increase_but_still_allows_decrease() {
        let mut suspended = state(1.0, 25.0);
        suspended.suspended_until = 1000;
        let (next, _) = step(suspended, &snap(5.0, 0.0), &cfg(), 500, true);
        assert!(close(next.d, 1.0));
        let (next, _) = step(suspended, &snap(40.0, 25.0), &cfg(), 500, true);
        assert_eq!(next.above_ticks, 1);
    }

    #[test]
    fn desired_workers_is_ceiling_with_integer_tolerance() {
        assert_eq!(desired_workers(0.0), 0);
        assert_eq!(desired_workers(0.4), 1);
        assert_eq!(desired_workers(1.99995), 2);
        assert_eq!(desired_workers(2.00005), 2);
        assert_eq!(desired_workers(2.4), 3);
    }

    #[test]
    fn initial_gain_is_the_theoretical_value() {
        assert!(close(CpuState::new(4).gain, 25.0));
        assert!(close(CpuState::new(1).gain, 100.0));
    }

    #[test]
    fn a_smaller_cap_from_a_config_reload_pulls_d_down_at_once() {
        // 配置重载把 max_workers 从 4 调到 2，而 D 已经是 3：此刻即使在死区里，也要立刻收到新的上限
        let smaller = CpuConfig {
            max_workers: 2,
            ..cfg()
        };
        let (next, action) = step(state(3.0, 25.0), &snap(30.0, 75.0), &smaller, 0, true);
        assert_eq!(next.d, 2.0);
        assert_eq!(action.desired_workers, 2);
    }

    #[test]
    fn half_life_is_ten_ticks() {
        // 从 20 出发、恒定观测 40：10 个 tick 后应走到 30（误差减半）
        let alpha = ema_alpha(GAIN_HALF_LIFE_TICKS);
        let mut gain = 20.0;
        for _ in 0..10 {
            gain += alpha * (40.0 - gain);
        }
        assert!(close(gain, 30.0), "{gain}");
    }

    #[test]
    fn gain_is_measured_against_the_d_that_was_in_effect() {
        // 外部负载 0、真实增益 25、D = 2：cpu_total = 50、load_worker = 50 → 观测 25，估计不变
        let (next, _) = step(state(2.0, 25.0), &snap(50.0, 50.0), &cfg(), 0, true);
        assert!(close(next.gain, 25.0));
    }

    #[test]
    fn gain_moves_toward_a_changed_true_gain() {
        // 真实增益掉到 15（D = 2 只带来 30）：估计应朝 15 移动，但一个 tick 不会跳到位
        let (next, _) = step(state(2.0, 25.0), &snap(30.0, 30.0), &cfg(), 0, true);
        assert!(next.gain < 25.0 && next.gain > 15.0, "{}", next.gain);
    }

    #[test]
    fn gain_is_not_updated_while_d_is_too_small_to_measure() {
        let (next, _) = step(state(0.05, 25.0), &snap(60.0, 5.0), &cfg(), 0, true);
        assert!(close(next.gain, 25.0));
    }

    #[test]
    fn gain_is_capped_at_100() {
        let (next, _) = step(state(1.0, 99.0), &snap(50.0, 500.0), &cfg(), 0, true);
        assert!(close(next.gain, 100.0), "{}", next.gain);
    }

    #[test]
    fn gain_never_sinks_below_the_floor() {
        // 持续读不到自贡献（读数 0）时，估计落到下限（25 的 GAIN_FLOOR_RATIO 倍）就停，
        // 不再向 GAIN_MIN 滑：这是 {0, max} 硬切换极限环的护栏（macOS 单位缺陷曾把增益拖到 0.08 触发它）。
        let mut current = state(1.0, 25.0);
        for _ in 0..200 {
            current = step(current, &snap(30.0, 0.0), &cfg(), 0, true).0;
        }
        assert!(close(current.gain, current.gain_floor), "{}", current.gain);
        assert!(close(current.gain_floor, 12.5), "{}", current.gain_floor);
    }

    #[test]
    fn the_floor_tracks_the_core_count_from_construction() {
        assert!(close(
            CpuState::new(14).gain_floor,
            100.0 / 14.0 * GAIN_FLOOR_RATIO
        ));
        assert!(close(CpuState::new(1).gain_floor, 50.0));
    }

    #[test]
    fn a_non_finite_measurement_does_not_poison_the_estimate() {
        let (next, _) = step(state(1.0, 25.0), &snap(50.0, f32::NAN), &cfg(), 0, true);
        assert!(close(next.gain, 25.0));
    }
}
