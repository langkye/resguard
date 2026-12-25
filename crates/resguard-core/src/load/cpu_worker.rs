//! CPU worker 的主循环：每个预算周期忙到预算用完，然后睡到周期结束（定案 H1 方案 A）。

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use serde::Deserialize;

use super::budget::{Budget, BUDGET_PERIOD_US};
use super::clock::CpuClock;
#[cfg(test)]
use super::clock::SystemClock;
use super::lines::Line;

/// worker 的 nice。Phase 1 不依赖特权，没有 cgroup 上限（定案 1b）。
#[cfg(unix)]
pub const WORKER_NICE: libc::c_int = 10;
/// 多久收不到父进程的控制帧就自退。孤儿保护的心跳兜底（架构说明 §5：10 秒）。
pub const HEARTBEAT_TIMEOUT_US: i64 = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReason {
    /// 父进程关闭了 stdin，或通道断开。
    ParentGone,
    HeartbeatLost,
}

#[derive(Deserialize)]
struct DutyFrame {
    duty: f32,
}

/// 控制帧 `{"duty":0.6}`。解析不了返回 `None`——帧本身仍然算心跳。
pub fn parse_duty(text: &str) -> Option<f32> {
    serde_json::from_str::<DutyFrame>(text)
        .ok()
        .map(|frame| frame.duty)
}

/// 一个周期的执行：忙到预算用完，返回 (CPU 使用量, 结算后的预算)。
/// 预算不为正（欠账超过本期）时整个周期休息，预算原样带过。
pub fn run_period(clock: &dyn CpuClock, budget: Budget) -> (i64, Budget) {
    let grant = budget.grant_us();
    if grant <= 0 {
        return (0, budget);
    }
    let cpu_start = clock.thread_cpu_us();
    let used = loop {
        let used = clock.thread_cpu_us() - cpu_start;
        if used >= grant {
            break used;
        }
        std::hint::spin_loop();
    };
    (used, budget.settle(used))
}

/// 主循环：固定 100 ms 网格，每个周期开头执行预算，其余时间休息。
pub fn run_loop(
    clock: &dyn CpuClock,
    control: &Receiver<Line>,
    heartbeat_timeout_us: i64,
) -> ExitReason {
    let mut budget = Budget::new(0.0);
    let mut last_frame_us = clock.monotonic_us();
    let mut period_start_us = last_frame_us;
    loop {
        let (_, settled) = run_period(clock, budget);
        budget = settled;
        let period_end_us = period_start_us + BUDGET_PERIOD_US;
        let exit = rest_until(
            clock,
            control,
            period_end_us,
            &mut budget,
            &mut last_frame_us,
            heartbeat_timeout_us,
        );
        if let Some(reason) = exit {
            return reason;
        }
        period_start_us = period_end_us;
    }
}

/// 休息到周期结束。期间收到的帧立即更新占空比，但不提前结束休息。
/// 返回 `Some` 表示应当退出。
fn rest_until(
    clock: &dyn CpuClock,
    control: &Receiver<Line>,
    period_end_us: i64,
    budget: &mut Budget,
    last_frame_us: &mut i64,
    heartbeat_timeout_us: i64,
) -> Option<ExitReason> {
    loop {
        let wait_us = (period_end_us - clock.monotonic_us()).max(0);
        if wait_us == 0 {
            return None;
        }
        match control.recv_timeout(Duration::from_micros(wait_us as u64)) {
            Ok(Line::Eof) | Err(RecvTimeoutError::Disconnected) => {
                return Some(ExitReason::ParentGone)
            }
            Ok(Line::Data(text)) => {
                if let Some(duty) = parse_duty(&text) {
                    *budget = budget.with_duty(duty);
                }
                *last_frame_us = clock.monotonic_us();
            }
            Err(RecvTimeoutError::Timeout) => {
                // 整个休息期没有收到任何帧：超过心跳时限就自退
                let silent_us = clock.monotonic_us() - *last_frame_us;
                return (silent_us > heartbeat_timeout_us).then_some(ExitReason::HeartbeatLost);
            }
        }
    }
}

/// worker 启动即降低自身优先级（规格 §7）：unix 是 nice，windows 是 BELOW_NORMAL 进程优先级。
/// 这是硬闸：设不了让步优先级，调用方就不产生负载——宁可不出力，不抢业务的时间片。
pub fn apply_priority() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: setpriority 只作用于本进程，优先级由本模块的常量给出。
        let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, WORKER_NICE) };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
        };
        // SAFETY: 只作用于本进程伪句柄。
        let ok = unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) };
        if ok != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
}

/// 声明 HighQoS（windows 尽力而为）：控制掩码置 EXECUTION_SPEED、状态掩码 0，
/// 即请求「高性能」而不是缺省的 Utility——后台进程缺省会被 EcoQoS 挑到能效核（真机校准见验证 harness）。
/// 失败只影响调度姿态，不当硬闸。
#[cfg(windows)]
pub fn declare_high_qos() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE,
    };

    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: state 与长度匹配 ProcessPowerThrottling；作用于本进程伪句柄。
    let ok = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    if ok == 0 {
        eprintln!(
            "resguard worker: HighQoS 声明失败（不影响功能）：{}",
            std::io::Error::last_os_error()
        );
    }
}

/// windows：把等待与 CPU 记账粒度从缺省 ~15.6ms 请求到 ~1ms。预算结转本就能吸收粗粒度台阶，
/// 请求失败只是校准精度变粗，不当硬闸。Drop 时配对 `timeEndPeriod`。
#[cfg(windows)]
pub struct TimerResolution {
    active: bool,
}

#[cfg(windows)]
impl TimerResolution {
    pub fn request() -> Self {
        use windows_sys::Win32::Media::timeBeginPeriod;
        // SAFETY: 只请求本进程的计时精度；winmm 无参数陷阱。
        Self {
            active: unsafe { timeBeginPeriod(1) } == 0, // TIMERR_NOERROR == 0
        }
    }
}

#[cfg(windows)]
impl Drop for TimerResolution {
    fn drop(&mut self) {
        use windows_sys::Win32::Media::timeEndPeriod;
        if self.active {
            // SAFETY: 与 request 里的 timeBeginPeriod(1) 一一配对。
            unsafe { timeEndPeriod(1) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::clock::FakeClock;
    use std::sync::mpsc;

    /// 真实 CPU 测量的测试时钟：macOS 的 SystemClock 用 RUSAGE_SELF 计全进程 CPU，
    /// 并行测试时兄弟测试的忙循环会污染测量；这里改用 thread_info 测本线程 CPU，
    /// 与 Linux 的 CLOCK_THREAD_CPUTIME_ID 同语义，从测量上隔离并行干扰。仅测试使用。
    #[cfg(target_os = "macos")]
    struct TestClock;

    #[cfg(target_os = "macos")]
    impl CpuClock for TestClock {
        fn thread_cpu_us(&self) -> i64 {
            // mach_thread_self 每次调用都会加一个 send right 引用，按线程缓存避免在忙循环里泄漏 port。
            thread_local! {
                static THREAD_PORT: libc::mach_port_t = unsafe { mach2::mach_init::mach_thread_self() }; // SAFETY: 无参数，返回当前线程 port。
            }
            THREAD_PORT.with(|port| {
                let mut info: libc::thread_basic_info = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 thread_basic_info 的合法初值。
                let mut count = libc::THREAD_BASIC_INFO_COUNT;
                // SAFETY: port 是当前线程的有效 port；info 与 count 指向有效缓冲区，count 初值为缓冲区容量。
                let kr = unsafe {
                    libc::thread_info(
                        *port,
                        libc::THREAD_BASIC_INFO as libc::thread_flavor_t,
                        &mut info as *mut libc::thread_basic_info as libc::thread_info_t,
                        &mut count,
                    )
                };
                if kr != libc::KERN_SUCCESS {
                    return 0;
                }
                (info.user_time.seconds as i64 + info.system_time.seconds as i64) * 1_000_000
                    + (info.user_time.microseconds + info.system_time.microseconds) as i64
            })
        }

        fn monotonic_us(&self) -> i64 {
            SystemClock.monotonic_us()
        }
    }

    /// 真实 CPU 测量用的时钟：macOS 用上面按线程计的 TestClock，其他平台直接用 SystemClock
    /// （Linux 上它本来就是按线程计的 CLOCK_THREAD_CPUTIME_ID）。
    #[cfg(target_os = "macos")]
    fn test_clock() -> impl CpuClock {
        TestClock
    }

    #[cfg(not(target_os = "macos"))]
    fn test_clock() -> impl CpuClock {
        SystemClock
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn spawn_loop(rx: mpsc::Receiver<Line>) -> std::thread::JoinHandle<(ExitReason, i64, i64)> {
        std::thread::spawn(move || {
            let clock = test_clock();
            let wall = std::time::Instant::now();
            let cpu = clock.thread_cpu_us();
            let reason = run_loop(&clock, &rx, HEARTBEAT_TIMEOUT_US);
            (
                reason,
                clock.thread_cpu_us() - cpu,
                wall.elapsed().as_micros() as i64,
            )
        })
    }

    #[test]
    fn a_period_burns_exactly_the_granted_budget() {
        let clock = FakeClock::new(1_000);
        let (used, next) = run_period(&clock, Budget::new(0.3));
        assert_eq!(used, 30_000);
        assert_eq!(next.carry_us, 0);
    }

    #[test]
    fn credit_from_the_previous_period_is_spent_too() {
        let clock = FakeClock::new(1_000);
        let credit = Budget {
            budget_us: 30_000,
            carry_us: 20_000,
        };
        let (used, _) = run_period(&clock, credit);
        assert_eq!(used, 50_000);
    }

    #[test]
    fn debt_pauses_the_period() {
        let clock = FakeClock::new(1_000);
        let debt = Budget {
            budget_us: 30_000,
            carry_us: -40_000,
        };
        assert_eq!(run_period(&clock, debt), (0, debt));
    }

    #[test]
    fn a_control_frame_sets_the_duty_and_garbage_is_only_a_heartbeat() {
        assert!(parse_duty(r#"{"duty":0.6}"#).is_some_and(|duty| close(duty, 0.6)));
        assert_eq!(parse_duty("not json"), None);
    }

    #[test]
    fn the_loop_burns_roughly_the_granted_share_and_stops_when_the_parent_closes() {
        let (tx, rx) = mpsc::channel();
        tx.send(Line::Data(r#"{"duty":0.3}"#.into())).unwrap();
        let worker = spawn_loop(rx);
        std::thread::sleep(std::time::Duration::from_millis(1000));
        tx.send(Line::Eof).unwrap();
        let (reason, cpu_us, wall_us) = worker.join().unwrap();
        assert_eq!(reason, ExitReason::ParentGone);
        let share = cpu_us as f64 / wall_us as f64;
        assert!((0.2..=0.4).contains(&share), "占空比 0.3，实测 {share}");
    }

    #[test]
    fn zero_duty_burns_almost_nothing() {
        let (tx, rx) = mpsc::channel();
        let worker = spawn_loop(rx);
        std::thread::sleep(std::time::Duration::from_millis(300));
        tx.send(Line::Eof).unwrap();
        let (reason, cpu_us, _) = worker.join().unwrap();
        assert_eq!(reason, ExitReason::ParentGone);
        assert!(cpu_us < 30_000, "300 ms 空转用了 {cpu_us} 微秒 CPU");
    }

    #[test]
    fn the_loop_exits_when_heartbeats_stop() {
        let (tx, rx) = mpsc::channel();
        let start = std::time::Instant::now();
        assert_eq!(
            run_loop(&SystemClock, &rx, 150_000),
            ExitReason::HeartbeatLost
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        drop(tx);
    }

    #[cfg(unix)]
    #[test]
    fn priority_is_lowered_for_the_worker() {
        apply_priority().unwrap();
        // SAFETY: getpriority 只读取本进程的 nice 值。
        let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        assert!(nice >= WORKER_NICE, "{nice}");
    }
}
