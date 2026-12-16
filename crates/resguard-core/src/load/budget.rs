//! 占空比预算（定案 H1 方案 A）：按线程 CPU 时间计预算，未用完结转。

/// 预算周期（微秒）。取 100 ms：审查实验用的就是这个值，占空比误差基本消除。
pub const BUDGET_PERIOD_US: i64 = 100_000;
/// 结转量的上限：最多一个周期的盈余或欠账，避免长时间停顿后的突发。
pub const MAX_CARRY_US: i64 = BUDGET_PERIOD_US;

/// 一个 worker 的预算状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// 本周期的基础预算（微秒）。
    pub budget_us: i64,
    /// 上一周期结转的 CPU 时间（微秒）。没用的为正，超用的为负（欠账）。
    pub carry_us: i64,
}

impl Budget {
    pub fn new(duty: f32) -> Self {
        Self {
            budget_us: duty_us(duty),
            carry_us: 0,
        }
    }

    /// 本周期可用的 CPU 时间。不大于 0 表示本周期整体休息。
    pub fn grant_us(&self) -> i64 {
        self.budget_us + self.carry_us
    }

    /// 更换占空比：基础预算变化，结转保留。
    pub fn with_duty(self, duty: f32) -> Self {
        Self {
            budget_us: duty_us(duty),
            carry_us: self.carry_us,
        }
    }

    /// 周期结束后结算：没用完的结转，超用的记为欠账。
    pub fn settle(self, used_us: i64) -> Self {
        Self {
            budget_us: self.budget_us,
            carry_us: (self.grant_us() - used_us).clamp(-MAX_CARRY_US, MAX_CARRY_US),
        }
    }
}

fn duty_us(duty: f32) -> i64 {
    (duty.clamp(0.0, 1.0) * BUDGET_PERIOD_US as f32) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duty_maps_to_a_share_of_the_period() {
        assert_eq!(Budget::new(0.3).budget_us, 30_000);
        assert_eq!(Budget::new(1.0).budget_us, 100_000);
        assert_eq!(Budget::new(1.7).budget_us, 100_000, "占空比不会超过 1");
    }

    #[test]
    fn unused_time_is_carried_over() {
        let next = Budget::new(0.3).settle(10_000);
        assert_eq!(next.carry_us, 20_000);
        assert_eq!(next.grant_us(), 50_000);
    }

    #[test]
    fn overshoot_becomes_debt() {
        let next = Budget::new(0.3).settle(35_000);
        assert_eq!(next.carry_us, -5_000);
        assert_eq!(next.grant_us(), 25_000);
    }

    #[test]
    fn carry_is_bounded_by_one_period() {
        assert_eq!(Budget::new(1.0).settle(0).carry_us, MAX_CARRY_US);
        let credit = Budget {
            budget_us: 100_000,
            carry_us: 100_000,
        };
        assert_eq!(credit.settle(0).carry_us, MAX_CARRY_US);
    }

    #[test]
    fn debt_can_pause_a_whole_period() {
        let debt = Budget {
            budget_us: 30_000,
            carry_us: -40_000,
        };
        assert!(debt.grant_us() <= 0);
    }

    #[test]
    fn a_duty_change_keeps_the_carry() {
        let next = Budget::new(0.3).settle(10_000).with_duty(0.5);
        assert_eq!((next.budget_us, next.carry_us), (50_000, 20_000));
    }

    #[test]
    fn the_average_duty_is_exact_despite_wake_up_lateness() {
        // 审查记录 §5.1：朴素做法（固定忙、固定睡）因为唤醒不准时，目标 30% 只做到 22.8%–24.8%。
        // 预算制把超用的时间记为欠账，从下一周期扣回，长期平均恰好等于占空比。
        let mut budget = Budget::new(0.3);
        let (mut burned_us, mut periods) = (0i64, 0i64);
        for _ in 0..1000 {
            let grant = budget.grant_us().max(0);
            let used = if grant > 0 { grant + 3_000 } else { 0 };
            burned_us += used;
            periods += 1;
            budget = budget.settle(used);
        }
        let duty = burned_us as f64 / (periods * BUDGET_PERIOD_US) as f64;
        assert!((duty - 0.3).abs() < 0.001, "{duty}");
    }
}
