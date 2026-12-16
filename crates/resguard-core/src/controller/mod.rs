pub mod cpu;
pub mod memory;

use crate::model::Snapshot;

/// 连续采样失败多少次后暂停控制回路增减（规格 §3.2、架构说明 §7）。
pub const MAX_CONSECUTIVE_FAILURES: u32 = 10;
/// 暂停后连续成功多少次才恢复。基线没有规定，计划取 3（总览 D-9）。
pub const RESUME_AFTER_OK_SAMPLES: u32 = 3;

/// 采样失败的暂停状态。纯函数：`self` 按值进，新状态按值出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PauseState {
    pub fail_streak: u32,
    pub ok_streak: u32,
    pub paused: bool,
}

impl PauseState {
    /// 采样成功。第二个返回值：本 tick 是否刚从暂停恢复。
    pub fn on_success(self) -> (PauseState, bool) {
        if !self.paused {
            return (PauseState::default(), false);
        }
        let ok_streak = self.ok_streak + 1;
        let resumed = ok_streak >= RESUME_AFTER_OK_SAMPLES;
        let next = PauseState {
            fail_streak: 0,
            ok_streak: if resumed { 0 } else { ok_streak },
            paused: !resumed,
        };
        (next, resumed)
    }

    /// 采样失败。第二个返回值：本 tick 是否刚进入暂停（调用方据此记 error 事件）。
    pub fn on_failure(self) -> (PauseState, bool) {
        let fail_streak = self.fail_streak.saturating_add(1);
        let paused = self.paused || fail_streak >= MAX_CONSECUTIVE_FAILURES;
        let next = PauseState {
            fail_streak,
            ok_streak: 0,
            paused,
        };
        (next, paused && !self.paused)
    }
}

/// load 模块回传给 controller 的执行状态（架构说明 §1 的 `WorkerState`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerState {
    /// holder 上报的实际驻留量（字节）。
    pub holder_resident: u64,
    pub holder_alive: bool,
}

impl WorkerState {
    /// 没有 holder 也没有驻留量。
    pub const NONE: WorkerState = WorkerState {
        holder_resident: 0,
        holder_alive: false,
    };
}

/// 一个 tick 的控制输出（架构说明 §1 的 `ControlDecision`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlDecision {
    pub cpu: cpu::CpuAction,
    pub mem: memory::MemAction,
    pub paused: bool,
    /// 本 tick 刚从暂停恢复。
    pub resumed: bool,
}

/// CPU 与内存两个状态机的持有者。控制律本身是 `cpu::step` 与 `memory::step` 两个纯函数。
#[derive(Debug, Clone)]
pub struct Controller {
    pub cpu: cpu::CpuState,
    pub mem: memory::MemState,
    pub pause: PauseState,
}

impl Controller {
    pub fn new(ncpu: usize) -> Self {
        Self {
            cpu: cpu::CpuState::new(ncpu),
            mem: memory::MemState::new(),
            pause: PauseState::default(),
        }
    }

    /// 采样成功：先推进暂停状态，再各走一步控制律。
    pub fn on_sample(
        &mut self,
        s: &Snapshot,
        load: &WorkerState,
        cpu_cfg: &cpu::CpuConfig,
        mem_cfg: &memory::MemConfig,
        now_ms: i64,
    ) -> ControlDecision {
        let (pause, resumed) = self.pause.on_success();
        self.pause = pause;
        // 暂停期只允许"立即让位"类动作（内存触底全释放）；D 与持有量不动
        let allow_change = !pause.paused;
        let (cpu_state, cpu_action) = cpu::step(self.cpu, s, cpu_cfg, now_ms, allow_change);
        let (mem_state, mem_action) = memory::step(
            self.mem,
            s,
            load.holder_resident,
            load.holder_alive,
            mem_cfg,
            now_ms,
            allow_change,
        );
        self.cpu = cpu_state;
        self.mem = mem_state;
        ControlDecision {
            cpu: cpu_action,
            mem: mem_action,
            paused: pause.paused,
            resumed,
        }
    }

    /// 采样失败。返回 true 表示本 tick 刚进入暂停。
    pub fn on_failure(&mut self) -> bool {
        let (pause, just_paused) = self.pause.on_failure();
        self.pause = pause;
        just_paused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_failures_do_not_pause_and_the_tenth_does() {
        let mut pause = PauseState::default();
        for _ in 0..9 {
            let (next, just_paused) = pause.on_failure();
            assert!(!just_paused);
            pause = next;
        }
        assert!(!pause.paused);
        let (next, just_paused) = pause.on_failure();
        assert!(just_paused && next.paused);
    }

    #[test]
    fn a_good_sample_resets_the_failure_count() {
        let pause = PauseState {
            fail_streak: 9,
            ..PauseState::default()
        };
        assert_eq!(pause.on_success().0, PauseState::default());
    }

    #[test]
    fn pausing_again_while_paused_is_not_a_new_event() {
        let pause = PauseState {
            fail_streak: 10,
            paused: true,
            ..PauseState::default()
        };
        assert!(!pause.on_failure().1);
    }
}
