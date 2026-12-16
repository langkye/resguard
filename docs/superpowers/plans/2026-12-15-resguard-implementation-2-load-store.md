# ResGuard Phase 1 实现计划 · 子计划 2：负载执行与存储

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 实现占空比预算制的 CPU worker、内存 holder、进程管理与孤儿保护，以及带降采样、清理和降级的 SQLite 存储。

**Architecture:** 范围、提议与任务索引见[实现计划总览](2026-12-15-resguard-implementation.md)。前置：[子计划 1](2026-12-15-resguard-implementation-1-core.md) 已完成。`load` 与 `store` 都在 `resguard-core`；系统调用只出现在 `load` 与 `collector` 内，`store` 不感知平台。设计依据：[架构说明](../../architecture.md) §3、§4.2–§4.4、§5、§7，[设计规格](../specs/2026-12-14-resguard-design.md) §3.3、§4、§6、§7。

**Tech Stack:** Rust stable（edition 2021）、`libc`、`serde_json`、`rusqlite`（bundled）、`tempfile`（dev）。

---

## 执行约定

与子计划 1 相同：每个任务按五步一组推进（写失败测试 → 确认失败 → 最小实现 → 确认通过 → 提交）；Step 1 只写测试模块，Step 3 在测试模块上方写实现；代码未经编译验证，以测试为准，不改测试凑通过；类型与函数名是后续子计划的接口，不要改名。本子计划另有三点：

- **浮点断言**只比较二进制可精确表示的值（`0.5`、`29.5`、整数等）；其余一律用测试模块里的 `close(a, b)`。
- **真实进程的测试用假的负载程序**：`LoadManager` 拉起的二进制路径是构造参数，测试指向一个临时 `sh` 脚本。真正的 `resguard worker` 子命令在子计划 3 接上，并在那里做端到端测试。
- **这些测试只能在 Linux 与 macOS 上跑**，会 `mmap`、`fork`、`kill`，单个耗时毫秒到 3 秒。

## Task 13：占空比预算、时钟与行通道

**Files:**
- Create: `crates/resguard-core/src/load/mod.rs`、`crates/resguard-core/src/load/budget.rs`、`crates/resguard-core/src/load/clock.rs`、`crates/resguard-core/src/load/lines.rs`、`crates/resguard-core/src/time.rs`
- Modify: `crates/resguard-core/src/lib.rs`（加 `pub mod load;`、`pub mod time;`）

`load/mod.rs`（后续任务逐个追加 `pub mod` 行）：

```rust
//! 负载执行（架构说明 §2 `load`）：CPU worker 的占空比预算、内存 holder、进程管理、孤儿保护。
//! 系统相关代码只在本模块与 `collector` 内。

pub mod budget;
pub mod clock;
pub mod lines;
```

- [ ] **Step 1：写失败测试**

`load/budget.rs`：

```rust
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
        let credit = Budget { budget_us: 100_000, carry_us: 100_000 };
        assert_eq!(credit.settle(0).carry_us, MAX_CARRY_US);
    }

    #[test]
    fn debt_can_pause_a_whole_period() {
        let debt = Budget { budget_us: 30_000, carry_us: -40_000 };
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
```

`load/clock.rs`：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fake_clock_advances_by_one_quantum_per_read() {
        let clock = FakeClock::new(1_000);
        assert_eq!(clock.thread_cpu_us(), 1_000);
        assert_eq!(clock.thread_cpu_us(), 2_000);
        assert_eq!(clock.elapsed_us(), 2_000);
    }

    #[test]
    fn the_system_clock_advances() {
        let clock = SystemClock;
        let (mono, cpu) = (clock.monotonic_us(), clock.thread_cpu_us());
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(20) {
            std::hint::black_box(start.elapsed());
        }
        assert!(clock.monotonic_us() - mono >= 20_000);
        assert!(clock.thread_cpu_us() - cpu > 0);
    }
}
```

`load/lines.rs`：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn next(rx: &Receiver<Line>) -> Line {
        rx.recv_timeout(std::time::Duration::from_secs(2)).expect("2 秒内应读到一行")
    }

    #[test]
    fn lines_are_delivered_trimmed_and_eof_is_signalled() {
        let rx = spawn_line_reader(std::io::Cursor::new("a\nbb\n\nccc"));
        assert_eq!(next(&rx), Line::Data("a".into()));
        assert_eq!(next(&rx), Line::Data("bb".into()));
        assert_eq!(next(&rx), Line::Data(String::new()));
        assert_eq!(next(&rx), Line::Data("ccc".into()), "没有换行结尾的最后一行也要交出来");
        assert_eq!(next(&rx), Line::Eof);
    }

    struct Broken;

    impl std::io::Read for Broken {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("boom"))
        }
    }

    #[test]
    fn a_read_error_is_reported_as_eof() {
        let rx = spawn_line_reader(Broken);
        assert_eq!(next(&rx), Line::Eof);
    }
}
```

`time.rs`：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_is_unix_milliseconds_and_never_goes_backwards() {
        let first = now_ms();
        assert!(first > 1_577_836_800_000, "Unix 毫秒应已是 2020 年之后：{first}");
        assert!(now_ms() >= first);
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core load`
预期：构建失败，`cannot find type Budget`（`time` 的测试此刻已能通过——它只依赖标准库）。

- [ ] **Step 3：最小实现**

`load/budget.rs`（H1 留给计划的第一点：预算周期取 100 ms，见总览 D-1）：

```rust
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
        Self { budget_us: duty_us(duty), carry_us: 0 }
    }

    /// 本周期可用的 CPU 时间。不大于 0 表示本周期整体休息。
    pub fn grant_us(&self) -> i64 {
        self.budget_us + self.carry_us
    }

    /// 更换占空比：基础预算变化，结转保留。
    pub fn with_duty(self, duty: f32) -> Self {
        Self { budget_us: duty_us(duty), carry_us: self.carry_us }
    }

    /// 周期结束后结算：没用完的结转，超用的记为欠账。
    pub fn settle(self, used_us: i64) -> Self {
        Self { budget_us: self.budget_us, carry_us: (self.grant_us() - used_us).clamp(-MAX_CARRY_US, MAX_CARRY_US) }
    }
}

fn duty_us(duty: f32) -> i64 {
    (duty.clamp(0.0, 1.0) * BUDGET_PERIOD_US as f32) as i64
}
```

`load/clock.rs`：

```rust
//! 读时钟的抽象。真实实现走 libc，测试用 `FakeClock`。

use std::sync::atomic::{AtomicI64, Ordering};

pub trait CpuClock: Send + Sync {
    /// 本线程已经用掉的 CPU 时间（微秒）。
    fn thread_cpu_us(&self) -> i64;
    /// 单调时钟（微秒）。
    fn monotonic_us(&self) -> i64;
}

pub struct SystemClock;

impl CpuClock for SystemClock {
    fn thread_cpu_us(&self) -> i64 {
        cpu_us()
    }

    fn monotonic_us(&self) -> i64 {
        clock_us(libc::CLOCK_MONOTONIC)
    }
}

/// Linux：本线程的 CPU 时间。
#[cfg(target_os = "linux")]
fn cpu_us() -> i64 {
    clock_us(libc::CLOCK_THREAD_CPUTIME_ID)
}

/// macOS 的 `clock_gettime` 没有线程 CPU 时钟。worker 只有一个干活的线程（读控制帧的线程阻塞在读上），
/// 用进程 CPU 时间代替，与线程 CPU 时间只差每秒几微秒。macOS 只是开发环境。
#[cfg(target_os = "macos")]
fn cpu_us() -> i64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 rusage 的合法初值
    // SAFETY: 传入有效的 rusage 缓冲区。
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return 0;
    }
    let user = usage.ru_utime.tv_sec as i64 * 1_000_000 + usage.ru_utime.tv_usec as i64;
    let system = usage.ru_stime.tv_sec as i64 * 1_000_000 + usage.ru_stime.tv_usec as i64;
    user + system
}

fn clock_us(clock_id: libc::clockid_t) -> i64 {
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 timespec 的合法值
    // SAFETY: 传入有效的 timespec 缓冲区。
    if unsafe { libc::clock_gettime(clock_id, &mut ts) } != 0 {
        return 0;
    }
    ts.tv_sec as i64 * 1_000_000 + ts.tv_nsec as i64 / 1000
}

/// 测试用：每读一次前进一个固定步长，使"忙到预算用完"可以确定性地结束。
/// 线程 CPU 时间与单调时钟共用同一个计数。
pub struct FakeClock {
    ticks_us: AtomicI64,
    quantum_us: i64,
}

impl FakeClock {
    pub fn new(quantum_us: i64) -> Self {
        Self { ticks_us: AtomicI64::new(0), quantum_us }
    }

    /// 到目前为止走过的微秒数。
    pub fn elapsed_us(&self) -> i64 {
        self.ticks_us.load(Ordering::SeqCst)
    }

    fn tick(&self) -> i64 {
        self.ticks_us.fetch_add(self.quantum_us, Ordering::SeqCst) + self.quantum_us
    }
}

impl CpuClock for FakeClock {
    fn thread_cpu_us(&self) -> i64 {
        self.tick()
    }

    fn monotonic_us(&self) -> i64 {
        self.tick()
    }
}
```

`load/lines.rs`：

```rust
//! 把一个按行输出的输入端变成通道：读线程阻塞在读上，调用方用 `recv_timeout` / `try_recv` 取行。

use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::{Receiver, Sender};

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Data(String),
    /// 输入端关闭或读出错。对子进程的 stdin 来说就是"父进程不在了"。
    Eof,
}

pub fn spawn_line_reader(input: impl Read + Send + 'static) -> Receiver<Line> {
    let (tx, rx): (Sender<Line>, Receiver<Line>) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(input);
        let mut text = String::new();
        loop {
            text.clear();
            let line = match reader.read_line(&mut text) {
                Ok(0) | Err(_) => break,
                Ok(_) => Line::Data(text.trim_end().to_string()),
            };
            if tx.send(line).is_err() {
                // 接收端已经不在：没有可通知的对象
                return;
            }
        }
        // 读到末尾或读出错，对调用方是一回事：输入端不会再有行了
        drop(tx.send(Line::Eof));
    });
    rx
}
```

`time.rs`（采样、事件、历史查询的时间轴统一用它）：

```rust
//! 时间工具。

use std::time::{SystemTime, UNIX_EPOCH};

/// 当前 Unix 时间（毫秒）。
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core load time`
预期：`budget` 7 个、`clock` 2 个、`lines` 2 个、`time` 1 个，共 `12 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 占空比预算、时钟抽象与行通道"
```

## Task 14：CPU worker 主循环

**Files:**
- Create: `crates/resguard-core/src/load/cpu_worker.rs`
- Modify: `crates/resguard-core/src/load/mod.rs`（加 `pub mod cpu_worker;`）

- [ ] **Step 1：写失败测试**——`cpu_worker.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::clock::FakeClock;
    use std::sync::mpsc;

    /// 真实 CPU 测量的测试时钟（勘误 E-12）：macOS 的 SystemClock 用 RUSAGE_SELF 计全进程 CPU，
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
                    libc::thread_info(*port, libc::THREAD_BASIC_INFO as libc::thread_flavor_t, &mut info as *mut libc::thread_basic_info as libc::thread_info_t, &mut count)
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
            (reason, clock.thread_cpu_us() - cpu, wall.elapsed().as_micros() as i64)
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
        let credit = Budget { budget_us: 30_000, carry_us: 20_000 };
        let (used, _) = run_period(&clock, credit);
        assert_eq!(used, 50_000);
    }

    #[test]
    fn debt_pauses_the_period() {
        let clock = FakeClock::new(1_000);
        let debt = Budget { budget_us: 30_000, carry_us: -40_000 };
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
        assert_eq!(run_loop(&SystemClock, &rx, 150_000), ExitReason::HeartbeatLost);
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        drop(tx);
    }

    #[test]
    fn nice_can_be_raised_for_the_worker() {
        apply_nice(WORKER_NICE).unwrap();
        // SAFETY: getpriority 只读取本进程的 nice 值。
        let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        assert!(nice >= WORKER_NICE, "{nice}");
    }
}
```

> 勘误（总览 E-14）：非 macOS 平台原写 `type TestClock = SystemClock`，而测试把它当值用（`let clock = TestClock`）——类型别名不是值，Linux 的测试目标编译不过。改为按平台各一个 `test_clock()` 构造函数。断言未动。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core load::cpu_worker`
预期：构建失败，`cannot find function run_period`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! CPU worker 的主循环：每个预算周期忙到预算用完，然后睡到周期结束（定案 H1 方案 A）。

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use serde::Deserialize;

use super::budget::{Budget, BUDGET_PERIOD_US};
use super::clock::CpuClock;
use super::lines::Line;

/// worker 的 nice。Phase 1 不依赖特权，没有 cgroup 上限（定案 1b）。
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
    serde_json::from_str::<DutyFrame>(text).ok().map(|frame| frame.duty)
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
pub fn run_loop(clock: &dyn CpuClock, control: &Receiver<Line>, heartbeat_timeout_us: i64) -> ExitReason {
    let mut budget = Budget::new(0.0);
    let mut last_frame_us = clock.monotonic_us();
    let mut period_start_us = last_frame_us;
    loop {
        let (_, settled) = run_period(clock, budget);
        budget = settled;
        let period_end_us = period_start_us + BUDGET_PERIOD_US;
        let exit = rest_until(clock, control, period_end_us, &mut budget, &mut last_frame_us, heartbeat_timeout_us);
        if let Some(reason) = exit {
            return reason;
        }
        period_start_us = period_end_us;
    }
}

/// 休息到周期结束。期间收到的帧立即更新占空比，但不提前结束休息。
/// 返回 `Some` 表示应当退出。
fn rest_until(clock: &dyn CpuClock, control: &Receiver<Line>, period_end_us: i64, budget: &mut Budget, last_frame_us: &mut i64, heartbeat_timeout_us: i64) -> Option<ExitReason> {
    loop {
        let wait_us = (period_end_us - clock.monotonic_us()).max(0);
        if wait_us == 0 {
            return None;
        }
        match control.recv_timeout(Duration::from_micros(wait_us as u64)) {
            Ok(Line::Eof) | Err(RecvTimeoutError::Disconnected) => return Some(ExitReason::ParentGone),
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

/// worker 启动即降低自身优先级（规格 §7）。
pub fn apply_nice(nice: libc::c_int) -> std::io::Result<()> {
    // SAFETY: setpriority 只作用于本进程，参数由调用方给出。
    let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core load::cpu_worker`
预期：`8 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: CPU worker 的预算周期主循环"
```

## Task 15：持有区 `HoldRegion`

**Files:**
- Create: `crates/resguard-core/src/load/region.rs`
- Modify: `crates/resguard-core/src/load/mod.rs`（加 `pub mod region;`）

- [ ] **Step 1：写失败测试**——`region.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;

    const KIB: usize = 1024;

    #[test]
    fn holds_whole_blocks_and_reports_their_size() {
        let mut region = HoldRegion::new(64 * KIB, 3 * 64 * KIB).unwrap();
        assert_eq!(region.bytes(), 3 * 64 * KIB as u64);
        // 新申请的页 touch 过，所以已经驻留（容许内核计数的零头）
        assert!(region.resident_bytes() >= 2 * 64 * KIB as u64);
        assert_eq!(region.resize(5 * 64 * KIB as u64).unwrap(), 5 * 64 * KIB as u64);
        assert_eq!(region.resize(2 * 64 * KIB as u64).unwrap(), 2 * 64 * KIB as u64);
        assert_eq!(region.resize(0).unwrap(), 0);
    }

    #[test]
    fn a_partial_block_is_rounded_up() {
        let mut region = HoldRegion::new(64 * KIB, 0).unwrap();
        assert_eq!(region.resize(65 * KIB as u64).unwrap(), 2 * 64 * KIB as u64);
    }

    #[test]
    fn touching_walks_the_region_and_wraps_around() {
        let mut region = HoldRegion::new(64 * KIB, 2 * 64 * KIB).unwrap();
        assert_eq!(region.touch(96 * KIB as u64), 96 * KIB as u64);
        assert_eq!(region.cursor(), 96 * KIB as u64);
        assert_eq!(region.touch(64 * KIB as u64), 64 * KIB as u64);
        assert_eq!(region.cursor(), 32 * KIB as u64, "96 + 64 对 128 取余");
        let mut empty = HoldRegion::new(64 * KIB, 0).unwrap();
        assert_eq!(empty.touch(4096), 0);
    }

    #[test]
    fn memory_stays_writable_after_growing_and_shrinking() {
        let mut region = HoldRegion::new(64 * KIB, 64 * KIB).unwrap();
        region.resize(200 * KIB as u64).unwrap();
        region.resize(64 * KIB as u64).unwrap();
        assert_eq!(region.touch(64 * KIB as u64), 64 * KIB as u64);
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core load::region`
预期：构建失败，`cannot find type HoldRegion`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! holder 的匿名内存区：按块 mmap，新申请的页 touch 一次使其驻留（架构说明 §4.4）。
//! 不 mlock：避开 memlock ulimit。

use std::io;

#[cfg(target_os = "linux")]
const MAP_ANONYMOUS: libc::c_int = libc::MAP_ANONYMOUS;
#[cfg(target_os = "macos")]
const MAP_ANONYMOUS: libc::c_int = libc::MAP_ANON;

pub struct HoldRegion {
    blocks: Vec<(*mut u8, usize)>,
    block_size: usize,
    bytes: u64,
    page_size: usize,
    /// 补 touch 的游标（字节偏移）。
    cursor: u64,
}

impl HoldRegion {
    /// 块尺寸取 `controller::memory::block_size_for`（M5）。`initial_bytes` 向上取整到整块。
    pub fn new(block_size: usize, initial_bytes: u64) -> io::Result<Self> {
        let mut region = Self { blocks: Vec::new(), block_size: block_size.max(1), bytes: 0, page_size: page_size(), cursor: 0 };
        region.resize(initial_bytes)?;
        Ok(region)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// 下一次补 touch 的起点。
    pub fn cursor(&self) -> u64 {
        self.cursor
    }

    /// 调整持有量，向上取整到整块。返回实际持有的字节数。
    pub fn resize(&mut self, target_bytes: u64) -> io::Result<u64> {
        let wanted = target_bytes.div_ceil(self.block_size as u64);
        while self.blocks.len() as u64 > wanted {
            let (ptr, len) = self.blocks.pop().expect("循环条件保证还有块");
            // SAFETY: (ptr, len) 是本结构体之前 mmap 的结果，只释放这一次。
            let rc = unsafe { libc::munmap(ptr as *mut libc::c_void, len) };
            if rc != 0 {
                self.blocks.push((ptr, len));
                return Err(io::Error::last_os_error());
            }
            self.bytes -= len as u64;
        }
        while self.blocks.len() as u64 < wanted {
            let ptr = mmap_anonymous(self.block_size)?;
            self.blocks.push((ptr, self.block_size));
            self.bytes += self.block_size as u64;
            // 新申请的页 touch 一次才会驻留
            touch_every_page(ptr, self.block_size, self.page_size);
        }
        self.cursor %= self.bytes.max(1);
        Ok(self.bytes)
    }

    /// 从游标开始 touch `count` 字节（到末尾绕回），补上被回收或换出的页。返回实际 touch 的字节数。
    pub fn touch(&mut self, count: u64) -> u64 {
        if self.bytes == 0 {
            return 0;
        }
        let count = count.min(self.bytes);
        let mut done = 0;
        while done < count {
            let offset = (self.cursor + done) % self.bytes;
            let (index, in_block) = (offset / self.block_size as u64, offset % self.block_size as u64);
            let (base, _) = self.blocks[index as usize];
            // SAFETY: 地址落在本结构体持有的映射内。
            unsafe { std::ptr::write_volatile(base.add(in_block as usize), 1) };
            done += self.page_size as u64;
        }
        self.cursor = (self.cursor + count) % self.bytes;
        count
    }

    /// 本进程当前的驻留量（RSS）。
    pub fn resident_bytes(&self) -> u64 {
        resident_bytes()
    }
}

impl Drop for HoldRegion {
    fn drop(&mut self) {
        for (ptr, len) in &self.blocks {
            // SAFETY: (ptr, len) 来自本结构体的 mmap。释放失败没有补救手段，进程退出时内核会回收。
            unsafe { libc::munmap(*ptr as *mut libc::c_void, *len) };
        }
    }
}

fn mmap_anonymous(len: usize) -> io::Result<*mut u8> {
    // SAFETY: 以匿名方式申请可读写的私有映射；失败时返回 MAP_FAILED，不持有任何资源。
    let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) };
    if ptr == libc::MAP_FAILED {
        Err(io::Error::last_os_error())
    } else {
        Ok(ptr as *mut u8)
    }
}

fn touch_every_page(base: *mut u8, len: usize, page_size: usize) {
    let mut offset = 0;
    while offset < len {
        // SAFETY: 地址落在刚申请的映射内。
        unsafe { std::ptr::write_volatile(base.add(offset), 1) };
        offset += page_size;
    }
}

fn page_size() -> usize {
    // SAFETY: sysconf 只读取系统常量。
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as usize
}

#[cfg(target_os = "linux")]
fn resident_bytes() -> u64 {
    let Ok(text) = std::fs::read_to_string("/proc/self/statm") else { return 0 };
    let pages: u64 = text.split_ascii_whitespace().nth(1).and_then(|field| field.parse().ok()).unwrap_or(0);
    pages * page_size() as u64
}

#[cfg(target_os = "macos")]
fn resident_bytes() -> u64 {
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法的初值
    // SAFETY: 缓冲区长度与 flavor 匹配。
    let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V2, &mut info as *mut _ as *mut libc::rusage_info_t) };
    if rc == 0 { info.ri_resident_size } else { 0 }
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core load::region`
预期：`4 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: holder 的匿名内存持有区"
```

## Task 16：holder 进程

**Files:**
- Create: `crates/resguard-core/src/load/mem_holder.rs`
- Modify: `crates/resguard-core/src/load/mod.rs`（加 `pub mod mem_holder;`）

- [ ] **Step 1：写失败测试**——`mem_holder.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::lines::spawn_line_reader;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    const MIB: u64 = 1 << 20;

    /// 假的内存区：只记账，不真的申请内存。
    #[derive(Default)]
    struct FakeRegion {
        bytes: u64,
        resident: u64,
        touched: u64,
    }

    impl ResidentMemory for FakeRegion {
        fn bytes(&self) -> u64 {
            self.bytes
        }

        fn resize(&mut self, target_bytes: u64) -> std::io::Result<u64> {
            self.bytes = target_bytes;
            self.resident = self.resident.min(target_bytes);
            Ok(self.bytes)
        }

        fn touch(&mut self, count: u64) -> u64 {
            self.touched += count;
            self.resident = (self.resident + count).min(self.bytes);
            count
        }

        fn resident_bytes(&self) -> u64 {
            self.resident
        }
    }

    /// 什么都申请不到的内存区。
    struct FaultyRegion;

    impl ResidentMemory for FaultyRegion {
        fn bytes(&self) -> u64 {
            0
        }

        fn resize(&mut self, _target_bytes: u64) -> std::io::Result<u64> {
            Err(std::io::Error::other("mmap 失败"))
        }

        fn touch(&mut self, _count: u64) -> u64 {
            0
        }

        fn resident_bytes(&self) -> u64 {
            0
        }
    }

    #[test]
    fn refill_only_covers_the_missing_pages() {
        // 命令 1 GiB、驻留 600 MiB：容差约 20 MiB（持有量的 2%），缺口 424 MiB
        assert_eq!(refill_plan(600 * MIB, 1024 * MIB), 424 * MIB);
        assert_eq!(refill_plan(1010 * MIB, 1024 * MIB), 0, "容差之内不补");
        assert_eq!(refill_plan(0, 0), 0);
    }

    #[test]
    fn a_tick_resizes_then_fills_only_what_is_missing() {
        let mut region = FakeRegion::default();
        assert_eq!(tick(&mut region, 1024 * MIB).unwrap(), (1024 * MIB, 1024 * MIB));
        // 400 MiB 被换出
        region.resident = 600 * MIB;
        region.touched = 0;
        assert_eq!(tick(&mut region, 1024 * MIB).unwrap(), (1024 * MIB, 1024 * MIB));
        assert_eq!(region.touched, 424 * MIB, "只补缺的页（定案 H2）");
        region.touched = 0;
        assert_eq!(tick(&mut region, 256 * MIB).unwrap(), (256 * MIB, 256 * MIB));
        assert_eq!(region.touched, 0, "释放不需要 touch");
    }

    #[test]
    fn the_holder_follows_targets_from_stdin_and_reports_residency() {
        let (mut writer, reader) = UnixStream::pair().unwrap();
        writer.write_all(b"{\"target_bytes\":1048576}\n{\"target_bytes\":2097152}\n").unwrap();
        let closer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            drop(writer);
        });
        let control = spawn_line_reader(reader);
        let mut output = Vec::new();
        let exit = run_holder(&mut FakeRegion::default(), &control, &mut output, Duration::from_millis(5), Duration::from_secs(5));
        closer.join().unwrap();
        assert_eq!(exit, HolderExit::TargetGone);
        let reports: Vec<HolderReport> = String::from_utf8(output).unwrap().lines().map(|line| serde_json::from_str(line).expect("报告应是 JSON")).collect();
        assert!(!reports.is_empty(), "stdin 关闭之前应至少上报一次");
        assert!(reports.iter().all(|r| r.resident == 2 * 1024 * 1024), "{reports:?}");
    }

    #[test]
    fn the_holder_exits_when_heartbeats_stop() {
        let (writer, reader) = UnixStream::pair().unwrap();
        let control = spawn_line_reader(reader);
        let mut output = Vec::new();
        let exit = run_holder(&mut FakeRegion::default(), &control, &mut output, Duration::from_millis(10), Duration::from_millis(50));
        assert_eq!(exit, HolderExit::HeartbeatLost);
        drop(writer);
    }

    #[test]
    fn a_failed_memory_operation_ends_the_holder() {
        let (mut writer, reader) = UnixStream::pair().unwrap();
        writer.write_all(b"{\"target_bytes\":1048576}\n").unwrap();
        let control = spawn_line_reader(reader);
        let mut output = Vec::new();
        let exit = run_holder(&mut FaultyRegion, &control, &mut output, Duration::from_millis(5), Duration::from_secs(5));
        assert_eq!(exit, HolderExit::Failed);
        assert!(output.is_empty(), "出错时不回报驻留量");
        drop(writer);
    }

    #[test]
    fn a_real_region_grows_to_the_command_and_back_to_zero() {
        let mut region = HoldRegion::new(1024 * 1024, 0).unwrap();
        let (bytes, resident) = tick(&mut region, 3 * MIB).unwrap();
        assert_eq!(bytes, 3 * MIB);
        assert!(resident >= 3 * MIB, "新申请的页已 touch：{resident}");
        assert_eq!(tick(&mut region, 0).unwrap().0, 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_holder_is_first_in_line_for_the_oom_killer() {
        apply_oom_score_adj().unwrap();
        assert_eq!(std::fs::read_to_string("/proc/self/oom_score_adj").unwrap().trim(), "1000");
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core load::mem_holder`
预期：构建失败，`cannot find function refill_plan`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! 内存 holder：按命令持有匿名页；每 tick 读自身 RSS，缺多少补 touch 多少（定案 H2）。

use std::io::{self, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::lines::Line;
use super::region::HoldRegion;

/// Linux：内存紧张时第一个被 OOM 杀，不误伤业务（架构说明 §4.4）。
pub const OOM_SCORE_ADJ: i32 = 1000;
const MIB: u64 = 1 << 20;

/// holder 每个 tick 向 stdout 回报一行。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HolderReport {
    pub resident: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HolderExit {
    /// stdin 关闭：父进程不在了，或不再需要持有。
    TargetGone,
    HeartbeatLost,
    /// 申请不到内存。交给守护进程按定案 M1 处理。
    Failed,
}

#[derive(Deserialize)]
struct TargetFrame {
    target_bytes: u64,
}

/// 驻留量比持有量少多少才补 touch。RSS 的统计粒度与瞬时回收都会带来小幅波动，不为之补页。
pub fn refill_tolerance(held_bytes: u64) -> u64 {
    (held_bytes / 50).max(MIB)
}

/// 本 tick 需要补 touch 的字节数。
pub fn refill_plan(resident: u64, target: u64) -> u64 {
    if resident + refill_tolerance(target) < target { target - resident } else { 0 }
}

/// holder 用到的内存操作。`HoldRegion` 是真实实现，测试用假实现。
pub trait ResidentMemory {
    fn bytes(&self) -> u64;
    fn resize(&mut self, target_bytes: u64) -> io::Result<u64>;
    fn touch(&mut self, count: u64) -> u64;
    fn resident_bytes(&self) -> u64;
}

impl ResidentMemory for HoldRegion {
    fn bytes(&self) -> u64 {
        HoldRegion::bytes(self)
    }

    fn resize(&mut self, target_bytes: u64) -> io::Result<u64> {
        HoldRegion::resize(self, target_bytes)
    }

    fn touch(&mut self, count: u64) -> u64 {
        HoldRegion::touch(self, count)
    }

    fn resident_bytes(&self) -> u64 {
        HoldRegion::resident_bytes(self)
    }
}

/// 一个 tick：先把持有量调到命令值，再看实际驻留量缺多少、补 touch 多少。返回 (持有量, 驻留量)。
pub fn tick(region: &mut dyn ResidentMemory, target_bytes: u64) -> io::Result<(u64, u64)> {
    region.resize(target_bytes)?;
    let missing = refill_plan(region.resident_bytes(), region.bytes());
    region.touch(missing);
    Ok((region.bytes(), region.resident_bytes()))
}

/// 主循环。stdin 每行一个 `{"target_bytes": N}`，每 tick 向 stdout 回报一行 `{"resident": R}`。
/// 任何一行都算心跳；`heartbeat_timeout` 内没有任何帧就自退。
pub fn run_holder(region: &mut dyn ResidentMemory, control: &Receiver<Line>, output: &mut dyn Write, tick_every: Duration, heartbeat_timeout: Duration) -> HolderExit {
    let mut target_bytes = 0;
    let mut last_frame = Instant::now();
    let mut last_tick = Instant::now();
    loop {
        let wait = tick_every.saturating_sub(last_tick.elapsed());
        match control.recv_timeout(wait) {
            Ok(Line::Eof) | Err(RecvTimeoutError::Disconnected) => return HolderExit::TargetGone,
            Ok(Line::Data(text)) => {
                if let Ok(frame) = serde_json::from_str::<TargetFrame>(&text) {
                    target_bytes = frame.target_bytes;
                }
                last_frame = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if last_tick.elapsed() < tick_every {
            continue;
        }
        last_tick = Instant::now();
        if last_frame.elapsed() > heartbeat_timeout {
            return HolderExit::HeartbeatLost;
        }
        let (_, resident) = match tick(region, target_bytes) {
            Ok(report) => report,
            Err(e) => {
                eprintln!("resguard: 内存操作失败：{e}");
                return HolderExit::Failed;
            }
        };
        // stdout 写不出去说明父进程已经不在了
        if writeln!(output, "{}", HolderReport { resident }).is_err() {
            return HolderExit::TargetGone;
        }
    }
}

impl std::fmt::Display for HolderReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", serde_json::to_string(self).unwrap_or_else(|_| "{\"resident\":0}".into()))
    }
}

/// Linux：把本进程的 `oom_score_adj` 抬到 1000。其他平台没有这个机制，直接成功。
#[cfg(target_os = "linux")]
pub fn apply_oom_score_adj() -> io::Result<()> {
    std::fs::write("/proc/self/oom_score_adj", OOM_SCORE_ADJ.to_string())
}

#[cfg(not(target_os = "linux"))]
pub fn apply_oom_score_adj() -> io::Result<()> {
    Ok(())
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core load::mem_holder`
预期：Linux 上 `7 passed`，macOS 上 `6 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 内存 holder 进程"
```

## Task 17：孤儿保护

**Files:**
- Create: `crates/resguard-core/src/load/orphan.rs`
- Modify: `crates/resguard-core/src/load/mod.rs`（加 `pub mod orphan;`）

> 架构说明 §5：「worker 启动即 `prctl(PR_SET_PDEATHSIG, SIGKILL)`，父死子亡；另有心跳兜底，10 秒收不到父进程心跳自退。macOS 用 kqueue 监听父进程。」心跳兜底已在 Task 14、Task 16 实现；本任务是主保护。

- [ ] **Step 1：写失败测试**——`orphan.rs` 只写当前平台的测试模块

Linux：

```rust
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_death_signal_is_armed_for_sigkill() {
        set_pdeathsig().unwrap();
        let mut signal: libc::c_int = 0;
        // SAFETY: prctl(PR_GET_PDEATHSIG) 把结果写进传入的 int。
        let rc = unsafe { libc::prctl(libc::PR_GET_PDEATHSIG, &mut signal as *mut libc::c_int) };
        assert_eq!(rc, 0);
        assert_eq!(signal, libc::SIGKILL);
    }
}
```

macOS：

```rust
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn the_watcher_returns_when_the_watched_process_exits() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let watched_pid = child.id();
        let watcher = std::thread::spawn(move || wait_for_exit(watched_pid));
        std::thread::sleep(std::time::Duration::from_millis(100));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(watcher.join().unwrap().map(|()| ()), Ok(()));
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core load::orphan`
预期：构建失败，`cannot find function set_pdeathsig`（macOS 上是 `wait_for_exit`）。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! 孤儿保护（架构说明 §5）：Linux 用 PR_SET_PDEATHSIG，macOS 用 kqueue 监听父进程。两者都有心跳兜底。

/// Linux：在 fork 之后、exec 之前调用。拉起它的线程消失时，内核向本进程发 SIGKILL。
#[cfg(target_os = "linux")]
pub fn set_pdeathsig() -> std::io::Result<()> {
    // SAFETY: prctl(PR_SET_PDEATHSIG) 只作用于调用进程。
    let rc = unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Linux：交给 `Command::pre_exec` 的钩子。
#[cfg(target_os = "linux")]
pub fn pre_exec_pdeathsig() -> impl FnMut() -> std::io::Result<()> + Send + Sync + 'static {
    || set_pdeathsig()
}

/// macOS：阻塞到 `pid` 指向的进程退出。
#[cfg(target_os = "macos")]
pub fn wait_for_exit(pid: u32) -> std::io::Result<()> {
    // SAFETY: kqueue 失败时返回 -1，不持有资源。
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut event: libc::kevent = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法的初值
    event.ident = pid as libc::uintptr_t;
    event.filter = libc::EVFILT_PROC;
    event.flags = libc::EV_ADD | libc::EV_ENABLE;
    event.fflags = libc::NOTE_EXIT;
    let mut triggered: libc::kevent = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法的初值
    // SAFETY: queue 有效；event / triggered 的数量与调用参数一致；不设超时。
    let count = unsafe { libc::kevent(queue, &event, 1, &mut triggered, 1, std::ptr::null()) };
    // SAFETY: 关闭上面打开的 kqueue。
    unsafe { libc::close(queue) };
    if count == 1 {
        Ok(())
    } else {
        Err(std::io::Error::other("kqueue 没有等到被监听的进程退出"))
    }
}

/// macOS：在子进程内调用。起一个线程阻塞在 kqueue 上，父进程一退出就结束本进程。
#[cfg(target_os = "macos")]
pub fn watch_parent_exit(parent_pid: u32) -> std::io::Result<()> {
    // 先确认能建 kqueue：失败在这里报出来，而不是在后台线程里悄悄没了
    // SAFETY: 失败时返回 -1。
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: 关闭刚打开的 kqueue。
    unsafe { libc::close(queue) };
    std::thread::spawn(move || {
        if let Err(e) = wait_for_exit(parent_pid) {
            eprintln!("resguard: 监听父进程失败：{e}");
        }
        // 等待失败时同样退出：心跳兜底会得出同一个结论，这里只是不留下无人看管的 worker
        std::process::exit(0);
    });
    Ok(())
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core load::orphan`
预期：`1 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 孤儿保护（PDEATHSIG 与 kqueue 父进程监听）"
```

## Task 18：`LoadManager`

**Files:**
- Create: `crates/resguard-core/src/load/manager.rs`
- Modify: `crates/resguard-core/src/load/mod.rs`（加 `pub mod manager;`）

> `MemAction` 的 `holder_needed` 为 true 时内存维持开着，但命令量可能为 0（底线状态）。此时 holder 进程在就留着，不在就不重建——只有命令量大于 0 才需要进程（定案 M1）。

- [ ] **Step 1：写失败测试**——`manager.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::cpu::Zone;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// 假的负载子进程。$1 $2 $3 = worker --role cpu|mem。
    /// mem 角色：先报一行驻留量，然后空转。
    /// cpu 角色：把控制帧逐行抄到脚本旁边的 stdin-copy.txt，stdin 关闭后空转。
    fn fake_program(dir: &Path) -> PathBuf {
        let path = dir.join("fake-resguard");
        std::fs::write(&path, "#!/bin/sh\nif [ \"$3\" = \"mem\" ]; then echo '{\"resident\":111}'; exec sleep 300; fi\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/stdin-copy.txt\"; done\nexec sleep 300\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    struct Rig {
        dir: tempfile::TempDir,
        manager: LoadManager,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let manager = LoadManager::new(fake_program(dir.path()), 1024 * 1024);
        Rig { dir, manager }
    }

    fn command(workers: u32, d: f32, holder_target: Option<u64>) -> LoadCommand {
        LoadCommand { workers, d, holder_target }
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !condition() {
            assert!(std::time::Instant::now() < deadline, "3 秒内条件未满足");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn kill(pid: u32) {
        // SAFETY: 只向本测试拉起的子进程发信号。
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) }, 0);
    }

    #[test]
    fn a_decision_becomes_a_command() {
        let cpu = CpuAction { zone: Zone::Below, d: 1.2, desired_workers: 2, saturated: false };
        let holding = MemAction { target_bytes: 64 * 1024 * 1024, rebuild_holder: true, holder_needed: true };
        // holder 不在而命令量大于 0：重建
        assert_eq!(LoadCommand::from_decision(&cpu, &holding, false), command(2, 1.2, Some(64 * 1024 * 1024)));
        // 底线状态：命令量为 0。holder 还在就留着，不在就不重建（定案 M1）
        let floor = MemAction { target_bytes: 0, rebuild_holder: false, holder_needed: true };
        assert_eq!(LoadCommand::from_decision(&cpu, &floor, true), command(2, 1.2, Some(0)));
        assert_eq!(LoadCommand::from_decision(&cpu, &floor, false), command(2, 1.2, None));
        let off = MemAction { target_bytes: 0, rebuild_holder: false, holder_needed: false };
        assert_eq!(LoadCommand::from_decision(&cpu, &off, true), command(2, 1.2, None));
    }

    #[test]
    fn heartbeats_resend_the_last_frames_without_changing_the_process_layout() {
        let mut rig = rig();
        rig.manager.apply(&command(1, 1.0, Some(1024 * 1024))).unwrap();
        let before = rig.manager.proc_ids();
        kill(before.workers[0]);
        wait_until(|| !rig.manager.reap().is_empty());
        rig.manager.heartbeat();
        assert_eq!(rig.manager.proc_ids(), ProcIds { workers: vec![], holder: before.holder }, "心跳不补拉退出的 worker，holder 照旧");
    }

    #[test]
    fn workers_are_spawned_to_order_and_the_surplus_is_released_from_the_newest() {
        let mut rig = rig();
        let applied = rig.manager.apply(&command(2, 1.5, None)).unwrap();
        assert_eq!(applied, Applied { spawned_workers: 2, ..Applied::default() });
        let oldest = rig.manager.proc_ids().workers[0];
        let applied = rig.manager.apply(&command(1, 1.0, None)).unwrap();
        assert_eq!(applied.killed_workers, 1);
        assert_eq!(rig.manager.proc_ids().workers, vec![oldest], "留下的应是最早拉起的那个");
        assert!(rig.manager.reap().is_empty(), "主动结束的 worker 不算异常退出");
    }

    #[test]
    fn each_worker_receives_an_equal_share_of_the_budget() {
        let mut rig = rig();
        let copy_to = rig.dir.path().join("stdin-copy.txt");
        rig.manager.apply(&command(1, 0.5, None)).unwrap();
        wait_until(|| std::fs::read_to_string(&copy_to).map(|text| text.contains("{\"duty\":0.5}")).unwrap_or(false));
        rig.manager.apply(&command(2, 1.5, None)).unwrap();
        wait_until(|| std::fs::read_to_string(&copy_to).map(|text| text.contains("{\"duty\":0.75}")).unwrap_or(false));
    }

    #[test]
    fn a_crashed_worker_is_reported_by_reap_and_forgotten() {
        let mut rig = rig();
        rig.manager.apply(&command(1, 1.0, None)).unwrap();
        kill(rig.manager.proc_ids().workers[0]);
        wait_until(|| !rig.manager.reap().is_empty());
        assert!(rig.manager.proc_ids().workers.is_empty());
    }

    #[test]
    fn the_holder_is_stopped_once_it_is_no_longer_needed() {
        let mut rig = rig();
        rig.manager.apply(&command(0, 0.0, Some(64 * 1024 * 1024))).unwrap();
        assert!(rig.manager.proc_ids().holder.is_some());
        wait_until(|| {
            rig.manager.reap();
            rig.manager.worker_state().holder_resident == 111
        });
        assert!(rig.manager.worker_state().holder_alive);
        kill(rig.manager.proc_ids().holder.unwrap());
        wait_until(|| rig.manager.reap() == vec![LoadEvent::HolderExited]);
        assert_eq!(rig.manager.worker_state(), WorkerState::NONE, "holder 死后必须被报告为不在：定案 M1 依赖这一点");

        rig.manager.apply(&command(0, 0.0, Some(1024 * 1024))).unwrap();
        assert!(rig.manager.proc_ids().holder.is_some(), "命令量大于 0 时重建");
        let applied = rig.manager.apply(&command(0, 0.0, None)).unwrap();
        assert!(applied.killed_holder);
        assert!(rig.manager.proc_ids().holder.is_none());
    }

    #[test]
    fn shutdown_stops_every_child() {
        let mut rig = rig();
        rig.manager.apply(&command(2, 2.0, Some(1024 * 1024))).unwrap();
        let pids = rig.manager.proc_ids();
        rig.manager.shutdown();
        assert_eq!(rig.manager.proc_ids(), ProcIds::default());
        for pid in pids.workers.into_iter().chain(pids.holder) {
            // 信号 0 只做存在性检查；shutdown 里已经 wait 过，不会留僵尸
            assert_ne!(unsafe { libc::kill(pid as libc::pid_t, 0) }, 0, "pid {pid} 不应还活着");
        }
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core load::manager`
预期：构建失败，`cannot find type LoadManager`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! Load Manager：执行一个 tick 的控制输出——增减 CPU worker、下发占空比、管理 holder，并回收退出的子进程。

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Receiver;

use super::lines::{spawn_line_reader, Line};
use super::mem_holder::HolderReport;
use super::orphan;
use crate::collector::ProcIds;
use crate::controller::{cpu::CpuAction, memory::MemAction, WorkerState};

#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;

/// 回收时发现的异常退出。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadEvent {
    WorkerExited,
    /// 被 OOM 杀或异常退出。控制器的定案 M1 逻辑由此触发。
    HolderExited,
}

/// 一个 tick 的命令，取自 `ControlDecision`。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LoadCommand {
    /// 运行中的 worker 数 = ceil(D)。
    pub workers: u32,
    /// 占空比总预算 D，平摊给每个 worker。
    pub d: f32,
    /// holder 的目标持有量（字节）。`None` = 不需要 holder 进程。
    pub holder_target: Option<u64>,
}

impl LoadCommand {
    /// `holder_alive`：此刻是否有 holder 进程。
    pub fn from_decision(cpu: &CpuAction, mem: &MemAction, holder_alive: bool) -> Self {
        let holder_target = mem.holder_needed.then_some(mem.target_bytes).filter(|target| *target > 0 || holder_alive);
        Self { workers: cpu.desired_workers, d: cpu.d, holder_target }
    }
}

/// 一次 `apply` 实际发生的进程变化。调用方据此记事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Applied {
    pub spawned_workers: u32,
    pub killed_workers: u32,
    pub spawned_holder: bool,
    pub killed_holder: bool,
}

/// 一个受管的子进程：持有它的 stdin，以及（只有 holder 才有的）stdout 报告通道。
struct Supervised {
    child: Child,
    stdin: ChildStdin,
    reports: Option<Receiver<Line>>,
    /// holder 最近一次上报的驻留量。
    resident: u64,
}

impl Supervised {
    fn send(&mut self, text: &str) -> bool {
        writeln!(self.stdin, "{text}").is_ok()
    }

    fn has_exited(&mut self) -> bool {
        // try_wait 出错时无法再管理这个进程：按已退出处理
        !matches!(self.child.try_wait(), Ok(None))
    }

    fn kill(&mut self) {
        if let Err(e) = self.child.kill() {
            // 进程已经退出时 kill 会报 InvalidInput，属于正常情况
            if e.kind() != std::io::ErrorKind::InvalidInput {
                eprintln!("resguard: 结束子进程失败：{e}");
            }
        }
        if let Err(e) = self.child.wait() {
            eprintln!("resguard: 等待子进程退出失败：{e}");
        }
    }

    fn drain_reports(&mut self) {
        let Some(reports) = &self.reports else { return };
        while let Ok(Line::Data(text)) = reports.try_recv() {
            if let Ok(report) = serde_json::from_str::<HolderReport>(&text) {
                self.resident = report.resident;
            }
        }
    }
}

pub struct LoadManager {
    program: PathBuf,
    block_size: usize,
    workers: Vec<Supervised>,
    holder: Option<Supervised>,
    /// 最近一次 `apply` 的命令：`heartbeat` 按它补发控制帧。
    last: LoadCommand,
}

impl LoadManager {
    /// `program` 是本二进制的路径；`block_size` 是 holder 的块尺寸（`controller::memory::block_size_for`）。
    pub fn new(program: PathBuf, block_size: usize) -> Self {
        Self { program, block_size, workers: Vec::new(), holder: None, last: LoadCommand::default() }
    }

    fn spawn(&self, role: &str, block_size: Option<usize>) -> io::Result<Supervised> {
        let mut command = Command::new(&self.program);
        command.args(["worker", "--role", role]);
        if let Some(size) = block_size {
            command.arg("--block-size").arg(size.to_string());
        }
        command.stdin(Stdio::piped());
        // worker 不输出任何东西；holder 的 stdout 是驻留量报告
        if role == "mem" {
            command.stdout(Stdio::piped());
        } else {
            command.stdout(Stdio::null());
        }
        command.stderr(Stdio::inherit());
        // macOS 没有 PDEATHSIG：把父进程 pid 交给子进程，由它自己用 kqueue 监听
        #[cfg(target_os = "macos")]
        command.arg("--parent").arg(std::process::id().to_string());
        // Linux：拉起它的线程消失时内核直接发 SIGKILL
        #[cfg(target_os = "linux")]
        // SAFETY: pre_exec 只调用 async-signal-safe 的 prctl。
        unsafe {
            command.pre_exec(orphan::pre_exec_pdeathsig());
        }
        let mut child = command.spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| io::Error::other("子进程没有 stdin"))?;
        let reports = child.stdout.take().map(spawn_line_reader);
        Ok(Supervised { child, stdin, reports, resident: 0 })
    }

    /// 让进程布局与命令一致，然后给每个子进程发控制帧。
    pub fn apply(&mut self, command: &LoadCommand) -> io::Result<Applied> {
        let mut applied = Applied::default();
        if command.holder_target.is_some() && self.holder.is_none() {
            self.holder = Some(self.spawn("mem", Some(self.block_size))?);
            applied.spawned_holder = true;
        }
        if command.holder_target.is_none() {
            if let Some(mut holder) = self.holder.take() {
                holder.kill();
                applied.killed_holder = true;
            }
        }
        // worker 只在 ceil(D) 变化时增减；多出来的从最后拉起的开始结束
        while self.workers.len() > command.workers as usize {
            let mut worker = self.workers.pop().expect("循环条件保证还有 worker");
            worker.kill();
            applied.killed_workers += 1;
        }
        while self.workers.len() < command.workers as usize {
            self.workers.push(self.spawn("cpu", None)?);
            applied.spawned_workers += 1;
        }
        self.last = *command;
        self.send_frames();
        Ok(applied)
    }

    /// 采样失败、本 tick 没有新决策时调用：只补发控制帧（它们同时是心跳），不改变进程布局。
    pub fn heartbeat(&mut self) {
        self.send_frames();
    }

    /// 按最近一次的命令给每个子进程发控制帧。写不进去的进程交给 `reap` 回收。
    fn send_frames(&mut self) {
        if let (Some(target), Some(holder)) = (self.last.holder_target, self.holder.as_mut()) {
            holder.send(&format!("{{\"target_bytes\":{target}}}"));
        }
        let duty = if self.last.workers == 0 { 0.0 } else { self.last.d / self.last.workers as f32 };
        let frame = format!("{{\"duty\":{duty}}}");
        for worker in &mut self.workers {
            worker.send(&frame);
        }
    }

    /// 每个 tick 调用：回收已退出的子进程，读走 holder 的驻留量报告。返回本 tick 发现的异常退出。
    pub fn reap(&mut self) -> Vec<LoadEvent> {
        let mut events = Vec::new();
        let mut alive = Vec::with_capacity(self.workers.len());
        for mut worker in self.workers.drain(..) {
            if worker.has_exited() {
                events.push(LoadEvent::WorkerExited);
            } else {
                alive.push(worker);
            }
        }
        self.workers = alive;
        let holder_lost = match self.holder.as_mut() {
            Some(holder) => {
                holder.drain_reports();
                let lost = holder.has_exited();
                if lost {
                    events.push(LoadEvent::HolderExited);
                }
                lost
            }
            None => false,
        };
        if holder_lost {
            self.holder = None;
        }
        events
    }

    pub fn proc_ids(&self) -> ProcIds {
        ProcIds { workers: self.workers.iter().map(|w| w.child.id()).collect(), holder: self.holder.as_ref().map(|h| h.child.id()) }
    }

    pub fn worker_state(&self) -> WorkerState {
        self.holder.as_ref().map_or(WorkerState::NONE, |h| WorkerState { holder_resident: h.resident, holder_alive: true })
    }

    pub fn holder_alive(&self) -> bool {
        self.holder.is_some()
    }

    /// 总内存已知（或变化）时更新块尺寸（M5）。只影响之后拉起的 holder。
    pub fn set_block_size(&mut self, block_size: usize) {
        self.block_size = block_size;
    }

    /// SIGTERM / SIGINT：结束全部子进程并等待，不留下失控的 busy loop。
    pub fn shutdown(&mut self) {
        for worker in &mut self.workers {
            worker.kill();
        }
        self.workers.clear();
        if let Some(holder) = &mut self.holder {
            holder.kill();
        }
        self.holder = None;
    }
}

/// 没有显式 shutdown 就被丢弃时（例如出错提前返回），同样结束子进程。
impl Drop for LoadManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core load::manager`
预期：`7 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: LoadManager——worker 与 holder 的进程管理"
```

## Task 19：存储层：打开、写入与损坏恢复

**Files:**
- Create: `crates/resguard-core/src/store/mod.rs`、`crates/resguard-core/src/store/schema.rs`、`crates/resguard-core/src/store/sqlite.rs`
- Modify: `crates/resguard-core/src/lib.rs`（加 `pub mod store;`）

- [ ] **Step 1：写失败测试**

`store/sqlite.rs` 只写下面的测试模块（Task 20 的测试追加在同一个模块里）：

```rust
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
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core store`
预期：构建失败，`file not found for module 'store'`（`store/mod.rs` 在 Step 3 才创建）。

- [ ] **Step 3：最小实现**

`store/mod.rs`（Task 20、Task 21 各追加一行 `pub mod` 与 `pub use`）：

```rust
//! 存储（架构说明 §2 `store`）：写入、降采样、清理、查询路由、写失败降级。不感知平台。

pub mod schema;
mod sqlite;

pub use sqlite::{AggReport, CleanupReport, EventRow, HistoryPoint, Store, StoreError};
```

`store/schema.rs`：

```rust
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
```

`store/sqlite.rs` 在测试模块上方写入：

```rust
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
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core store`
预期：`6 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: SQLite 存储层——打开、写入与损坏恢复"
```

## Task 20：降采样、清理与查询路由

**Files:**
- Create: `crates/resguard-core/src/store/plan.rs`
- Modify: `crates/resguard-core/src/store/mod.rs`（加 `pub mod plan;`）、`crates/resguard-core/src/store/sqlite.rs`

- [ ] **Step 1：写失败测试**

`store/plan.rs`：

```rust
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
        assert_eq!(completed_minute_range(10 * MINUTE_MS + 5_000, 0), (0, 10 * MINUTE_MS), "当前分钟不聚合");
        assert_eq!(completed_minute_range(10 * MINUTE_MS + 5_000, 5 * MINUTE_MS), (5 * MINUTE_MS, 10 * MINUTE_MS));
        assert_eq!(completed_minute_range(10 * MINUTE_MS, 24 * MINUTE_MS), (10 * MINUTE_MS, 10 * MINUTE_MS), "聚合进度超前时无事可做");
    }

    #[test]
    fn recent_short_ranges_read_the_raw_table() {
        let plan = history_plan(NOW - 5 * MINUTE_MS, NOW, NOW, NOW - MINUTE_MS);
        assert_eq!(plan, HistoryPlan { aggregated: None, raw: Some((NOW - 5 * MINUTE_MS, NOW)) });
        // 整整 10 分钟、起点仍在 15 分钟窗口内：还是原始表
        let plan = history_plan(NOW - 12 * MINUTE_MS, NOW - 2 * MINUTE_MS, NOW, NOW - MINUTE_MS);
        assert_eq!(plan, HistoryPlan { aggregated: None, raw: Some((NOW - 12 * MINUTE_MS, NOW - 2 * MINUTE_MS)) });
    }

    #[test]
    fn long_recent_ranges_are_stitched_from_both_tables() {
        let plan = history_plan(NOW - 12 * MINUTE_MS, NOW, NOW, NOW - MINUTE_MS);
        assert_eq!(plan.aggregated, Some((NOW - 12 * MINUTE_MS, NOW - 10 * MINUTE_MS)));
        assert_eq!(plan.raw, Some((NOW - 10 * MINUTE_MS, NOW)));
    }

    #[test]
    fn old_ranges_read_only_the_aggregated_table() {
        let plan = history_plan(NOW - 3 * HOUR, NOW - HOUR, NOW, NOW - MINUTE_MS);
        assert_eq!(plan, HistoryPlan { aggregated: Some((NOW - 3 * HOUR, NOW - HOUR)), raw: None });
    }

    #[test]
    fn when_aggregation_lags_the_range_is_stitched_at_the_raw_window_edge() {
        // 聚合进度落后（例如刚启动、聚合表还是空的）：窗口外读聚合，窗口内读原始
        let plan = history_plan(NOW - 16 * MINUTE_MS, NOW - 8 * MINUTE_MS, NOW, NOW - 20 * MINUTE_MS);
        assert_eq!(plan.aggregated, Some((NOW - 16 * MINUTE_MS, NOW - 15 * MINUTE_MS)));
        assert_eq!(plan.raw, Some((NOW - 15 * MINUTE_MS, NOW - 8 * MINUTE_MS)));
    }

    #[test]
    fn an_empty_range_queries_nothing() {
        assert_eq!(history_plan(NOW, NOW, NOW, 0), HistoryPlan { aggregated: None, raw: None });
    }
}
```

`store/sqlite.rs` 的测试模块追加（`sample`、`open`、`scalar` 已在 Task 19 定义）：

```rust
    const HOUR_MS: i64 = 60 * 60_000;
    const DAY_MS: i64 = 24 * HOUR_MS;

    /// 写入 `minutes` 个整分钟的采样：每秒一条，CPU = 秒数（0–59）。
    fn fill_minutes(store: &mut Store, minutes: i64) {
        let samples: Vec<Snapshot> = (0..minutes * 60).map(|i| sample(i * 1000, (i % 60) as f32)).collect();
        store.append_batch(&samples).unwrap();
    }

    #[test]
    fn finished_minutes_are_aggregated_with_min_avg_max() {
        let (_dir, mut store, _path) = open();
        fill_minutes(&mut store, 5);
        // 当前时间在第 6 分钟的中途：前 5 个整分钟已经结束
        let report = store.aggregate(5 * 60_000 + 30_000).unwrap();
        assert_eq!(report.minutes, 5);
        let (ts, min, avg, max): (i64, f32, f32, f32) = store.conn.query_row("SELECT ts, cpu_min, cpu_avg, cpu_max FROM samples_1m WHERE ts = 120000", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).unwrap();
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
        assert_eq!((aggregated[2].ts, aggregated[2].cpu_total, aggregated[2].cpu_min, aggregated[2].cpu_max), (120_000, 29.5, 0.0, 59.0));
    }

    #[test]
    fn cleanup_drops_rows_past_the_retention_period_and_caps_the_event_table() {
        let (_dir, mut store, _path) = open();
        let now = 10 * DAY_MS;
        let mut sql = String::from("BEGIN;");
        for i in 0..EVENTS_MAX_ROWS + 5 {
            sql.push_str(&format!("INSERT INTO events (ts, kind, message) VALUES ({}, 'info', 'e{i}');", now - HOUR_MS + i));
        }
        sql.push_str(&format!("INSERT INTO events (ts, kind, message) VALUES ({}, 'info', 'expired');", now - 8 * DAY_MS));
        sql.push_str(&format!("INSERT INTO samples_1m (ts) VALUES ({});", now - 8 * DAY_MS));
        sql.push_str(&format!("INSERT INTO samples_1m (ts) VALUES ({});", now - 6 * DAY_MS));
        sql.push_str("COMMIT;");
        store.conn.execute_batch(&sql).unwrap();
        let report = store.cleanup(7, now).unwrap();
        // 超期的聚合点 1 条；事件：超期 1 条，加上超出 10,000 行上限的最旧 5 条
        assert_eq!(report, CleanupReport { samples_1m: 1, events: 6 });
        assert_eq!(scalar(&store, "SELECT COUNT(*) FROM events"), EVENTS_MAX_ROWS);
        assert_eq!(store.recent_events(1).unwrap()[0].message, format!("e{}", EVENTS_MAX_ROWS + 4), "最新的事件必须留下");
    }
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core store`
预期：`plan` 的测试构建失败（`plan.rs` 只有测试，没有实现）；加上 `mod.rs` 里的 `pub mod plan;` 之后，`sqlite` 报 `no method named aggregate`。

- [ ] **Step 3：最小实现**

`store/plan.rs`（纯逻辑，不碰 SQLite）：

```rust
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
pub fn history_plan(from_ms: i64, to_ms: i64, now_ms: i64, aggregated_until_ms: i64) -> HistoryPlan {
    let none = HistoryPlan { aggregated: None, raw: None };
    if to_ms <= from_ms {
        return none;
    }
    let raw_window_start = now_ms - RAW_RETENTION_MS;
    if to_ms - from_ms <= RAW_QUERY_MAX_MS && from_ms >= raw_window_start {
        return HistoryPlan { aggregated: None, raw: Some((from_ms, to_ms)) };
    }
    if to_ms <= aggregated_until_ms {
        return HistoryPlan { aggregated: Some((from_ms, to_ms)), raw: None };
    }
    // 跨边界：最近 10 分钟读原始表，更早的读聚合表
    let split = (to_ms - RAW_QUERY_MAX_MS).max(from_ms).max(raw_window_start);
    HistoryPlan { aggregated: Some((from_ms, split)), raw: Some((split, to_ms)) }
}
```

`store/sqlite.rs`：顶部加 `use super::plan;`；在 `recent_events` 之后、「以下三个方法给测试与诊断用」注释之前加入五个方法：

```rust
    /// 已聚合到哪一刻（不含）：聚合表最后一个分钟起点 + 1 分钟。聚合表为空时为 0。
    fn aggregated_until(&self) -> Result<i64, StoreError> {
        let last: Option<i64> = self.conn.query_row("SELECT MAX(ts) FROM samples_1m", [], |row| row.get(0))?;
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
        self.conn.execute("DELETE FROM samples WHERE ts < ?1", params![now_ms - plan::RAW_RETENTION_MS])?;
        Ok(AggReport { minutes })
    }

    /// 历史点：按路由规则读原始表、聚合表，或两表拼接。结果按时间升序。
    pub fn history(&self, from_ms: i64, to_ms: i64, now_ms: i64) -> Result<Vec<HistoryPoint>, StoreError> {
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
    pub fn cleanup(&mut self, retention_days: u32, now_ms: i64) -> Result<CleanupReport, StoreError> {
        let cutoff = now_ms - retention_days as i64 * 24 * 60 * plan::MINUTE_MS;
        let tx = self.conn.transaction()?;
        let samples_1m = tx.execute("DELETE FROM samples_1m WHERE ts < ?1", params![cutoff])?;
        let events = tx.execute(
            "DELETE FROM events WHERE ts < ?1 OR rowid NOT IN (SELECT rowid FROM events ORDER BY ts DESC, rowid DESC LIMIT ?2)",
            params![cutoff, EVENTS_MAX_ROWS],
        )?;
        tx.commit()?;
        self.conn.execute_batch("PRAGMA incremental_vacuum")?;
        Ok(CleanupReport { samples_1m, events })
    }

    /// 七列固定顺序的查询：ts, cpu, cpu_min, cpu_max, mem, worker, holder。
    fn query(&self, sql: &str, from_ms: i64, to_ms: i64) -> Result<Vec<HistoryPoint>, StoreError> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![from_ms, to_ms], |row| {
            let cpu: f32 = row.get(1)?;
            Ok(HistoryPoint { ts: row.get(0)?, cpu_total: cpu, cpu_min: row.get(2)?, cpu_max: row.get(3)?, mem_used: row.get::<_, i64>(4)? as u64, load_worker: row.get(5)?, load_holder: row.get(6)? })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core store`
预期：`plan` 7 个、`sqlite` 10 个，共 `17 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 1 分钟降采样、保留期清理与历史查询路由"
```

## Task 21：批量提交与写失败降级

**Files:**
- Create: `crates/resguard-core/src/store/resilient.rs`
- Modify: `crates/resguard-core/src/store/mod.rs`（加 `pub mod resilient;` 与 `pub use resilient::{Notice, StoreHandle};`）

> 架构说明 §7：「SQLite 写失败 → 退化成内存环形缓冲（最近 1h），每 60s 重试落盘，面板标"存储降级"」。守护进程只经由 `StoreHandle` 访问存储。

- [ ] **Step 1：写失败测试**——`store/resilient.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn sample(ts: i64) -> Snapshot {
        Snapshot {
            ts,
            cpu_total: 30.0,
            cpu_iowait: 0.0,
            cpu_cores: vec![30.0],
            mem_total: 8 << 30,
            mem_used: 1 << 30,
            mem_available: 7 << 30,
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker: 25.0,
            load_holder: 0.0,
        }
    }

    fn open() -> (tempfile::TempDir, StoreHandle) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, notices) = StoreHandle::open(&dir.path().join("history.db"), 7, true, 1_000);
        assert!(notices.is_empty(), "新建的库不应报告任何状态：{notices:?}");
        (dir, handle)
    }

    fn rows(handle: &StoreHandle) -> i64 {
        handle.store.as_ref().map_or(-1, |store| store.count_samples())
    }

    /// 把库限制成"不能再长"：下一次需要新页的写入会报磁盘已满。
    fn freeze_disk(handle: &StoreHandle) {
        let store = handle.store.as_ref().expect("此时应处于正常状态");
        store.set_max_page_count(store.pragma_i64("page_count"));
    }

    /// 一直写到库写满、进入降级为止。返回降级发生的时间点。
    fn degrade(handle: &mut StoreHandle) -> i64 {
        freeze_disk(handle);
        let mut now = 5_000;
        for _ in 0..5000 {
            if !handle.push(sample(now), now).is_empty() {
                assert!(handle.degraded());
                return now;
            }
            now += 5_000;
        }
        panic!("5000 条采样足以写满初始的几页");
    }

    #[test]
    fn samples_are_committed_every_five_seconds() {
        let (_dir, mut handle) = open();
        assert!(handle.push(sample(1_000), 1_000).is_empty());
        assert!(handle.push(sample(2_000), 2_000).is_empty());
        assert_eq!(rows(&handle), 0, "还没到 5 秒：只在缓冲里");
        assert!(handle.push(sample(6_000), 6_000).is_empty());
        assert_eq!(rows(&handle), 3);
    }

    #[test]
    fn a_failed_write_degrades_into_the_ring_and_comes_back_on_the_next_retry() {
        let (_dir, mut handle) = open();
        let broke_at = degrade(&mut handle);
        let written_before = broke_at / 5_000 - 1;
        assert_eq!(rows(&handle), -1, "降级后没有可用的库");
        // 之后 10 秒：不重试，只进环形缓冲
        for i in 1..=2 {
            assert!(handle.push(sample(broke_at + i * 5_000), broke_at + i * 5_000).is_empty());
        }
        assert!(handle.degraded());
        // 60 秒后重试：新连接没有页数限制，缓冲补写成功
        let now = broke_at + RETRY_INTERVAL_MS;
        let notices = handle.push(sample(now), now);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(matches!(&notices[0], Notice::Recovered(_)));
        assert!(!handle.degraded());
        assert_eq!(rows(&handle), written_before + 4, "降级前写入的 + 写失败的那一条 + 降级期间的 2 条 + 触发恢复的这一条");
    }

    #[test]
    fn the_ring_keeps_only_the_last_hour() {
        let (_dir, mut handle) = open();
        degrade(&mut handle);
        for i in 0..RING_CAPACITY as i64 + 5 {
            handle.ring_push(sample(1_000_000 + i));
        }
        assert_eq!(handle.ring.len(), RING_CAPACITY);
        assert_eq!(handle.ring.front().unwrap().ts, 1_000_000 + 5, "最旧的被挤掉");
    }

    #[test]
    fn history_is_served_from_the_ring_while_degraded() {
        let (_dir, mut handle) = open();
        let broke_at = degrade(&mut handle);
        handle.push(sample(broke_at + 10_000), broke_at + 10_000);
        handle.push(sample(broke_at + 15_000), broke_at + 15_000);
        let points = handle.history(broke_at + 10_000, broke_at + 20_000, broke_at + 20_000).unwrap();
        assert_eq!(points.iter().map(|p| p.ts).collect::<Vec<_>>(), vec![broke_at + 10_000, broke_at + 15_000]);
    }

    #[test]
    fn events_are_dropped_while_degraded_and_queries_say_so() {
        let (_dir, mut handle) = open();
        let broke_at = degrade(&mut handle);
        assert!(handle.add_event(broke_at, "info", "x").is_empty());
        assert_eq!(handle.recent_events(10), Err(StoreError::Degraded));
    }

    #[test]
    fn maintain_aggregates_finished_minutes() {
        let (_dir, mut handle) = open();
        for second in 0..120 {
            handle.push(sample(second * 1000), second * 1000);
        }
        assert!(handle.maintain(150_000).is_empty());
        let much_later = 150_000 + 16 * 60_000;
        let points = handle.history(0, 120_000, much_later).unwrap();
        assert_eq!(points.iter().map(|p| p.ts).collect::<Vec<_>>(), vec![0, 60_000]);
    }

    #[test]
    fn a_corrupt_database_is_rebuilt_when_the_store_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        std::fs::write(&path, vec![b'x'; 4096]).unwrap();
        let (handle, notices) = StoreHandle::open(&path, 7, true, 1_000);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(matches!(&notices[0], Notice::Rebuilt(text) if text.contains(".corrupt-")), "{notices:?}");
        assert_eq!(notices[0].kind(), "error", "架构说明 §7：损坏重建记 error");
        assert!(!handle.degraded());
    }

    #[test]
    fn an_unopenable_database_starts_degraded_and_recovers_on_retry() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let path = blocker.join("history.db");
        let (mut handle, notices) = StoreHandle::open(&path, 7, true, 1_000);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(matches!(&notices[0], Notice::Degraded(_)), "打不开库不能让守护进程起不来");
        assert!(handle.degraded());
        assert!(handle.push(sample(1_000), 1_000).is_empty(), "降级期间采样照收");
        // 障碍清除后，到了重试点自动恢复
        std::fs::remove_file(&blocker).unwrap();
        std::fs::create_dir(&blocker).unwrap();
        let now = 1_000 + RETRY_INTERVAL_MS;
        let notices = handle.push(sample(now), now);
        assert!(matches!(&notices[..], [Notice::Recovered(_)]), "{notices:?}");
        assert!(!handle.degraded());
        assert_eq!(rows(&handle), 2);
    }

    #[test]
    fn flush_writes_the_pending_batch_immediately() {
        let (_dir, mut handle) = open();
        handle.push(sample(1_000), 1_000);
        assert_eq!(rows(&handle), 0);
        assert!(handle.flush(2_000).is_empty());
        assert_eq!(rows(&handle), 1, "退出前不等 5 秒间隔");
        assert!(handle.flush(2_500).is_empty(), "缓冲已空时是空操作");
        assert_eq!(rows(&handle), 1);
    }

    /// samples_1m 里已过保留期的聚合点数。清理只作用于聚合表（spec §3.4），
    /// 所以不断言总数——maintain 还会把新完成的分钟聚合成新点。
    /// （勘误 E-10：辅助函数 `Store::count_minutes_before` 为 #[cfg(test)] 方法，加在 sqlite.rs）
    fn expired_minutes(handle: &StoreHandle, cutoff_ms: i64) -> i64 {
        handle.store.as_ref().map_or(-1, |store| store.count_minutes_before(cutoff_ms))
    }

    #[test]
    fn the_retention_policy_takes_effect_after_a_change() {
        let (_dir, mut handle) = open();
        let now = 10 * DAY_MS;
        handle.push(sample(now - 3 * DAY_MS), now);
        handle.push(sample(now), now);
        handle.flush(now);
        assert_eq!(rows(&handle), 2);
        let cutoff = now - 2 * DAY_MS;
        // 配置重载后的新策略：保留 2 天，自动清理先关后开
        handle.set_retention_policy(2, false);
        assert!(handle.maintain(now + MAINTENANCE_INTERVAL_MS).is_empty());
        assert_eq!(rows(&handle), 1, "spec §3.4：超过 15 分钟的原始行由聚合任务删除，与 auto_cleanup 无关");
        assert_eq!(expired_minutes(&handle, cutoff), 1, "自动清理关闭：过期聚合点原样保留");
        handle.set_retention_policy(2, true);
        assert!(handle.maintain(now + 2 * MAINTENANCE_INTERVAL_MS).is_empty());
        assert_eq!(expired_minutes(&handle, cutoff), 0, "自动清理打开：3 天前的聚合点超过了新的保留期");
        assert_eq!(rows(&handle), 1, "近期原始行不受影响");
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core store::resilient`
预期：构建失败，`could not find resilient in store`。

- [ ] **Step 3：最小实现**

`store/mod.rs` 追加：

```rust
pub mod resilient;

pub use resilient::{Notice, StoreHandle};
```

`store/resilient.rs` 在测试模块上方写入：

```rust
//! 写失败降级（架构说明 §7）：退化成内存环形缓冲（最近 1 小时），每 60 秒重试落盘，恢复后补写。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use super::plan;
use super::sqlite::{CleanupReport, EventRow, HistoryPoint, Store, StoreError};
use crate::model::Snapshot;

/// 原始采样每 5 秒一个批量事务（规格 §3.3）。
pub const FLUSH_INTERVAL_MS: i64 = 5_000;
/// 降级后的重试间隔。
pub const RETRY_INTERVAL_MS: i64 = 60_000;
/// 降级期间内存里保留的采样数（最近 1 小时）。
pub const RING_CAPACITY: usize = 3600;
/// 维护任务（降采样、每日清理）的间隔。
pub const MAINTENANCE_INTERVAL_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * plan::MINUTE_MS;

/// 存储层的状态变化。守护进程把它记进 events。
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// 进入降级，附原因。
    Degraded(String),
    /// 从降级恢复，补写了缓冲里的采样。
    Recovered(String),
    /// 库损坏，已改名并新建空库。
    Rebuilt(String),
}

impl Notice {
    /// 记进 events 时用的级别（架构说明 §7：降级与损坏重建都记 error）。
    pub fn kind(&self) -> &'static str {
        match self {
            Notice::Recovered(_) => "info",
            Notice::Degraded(_) | Notice::Rebuilt(_) => "error",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Notice::Degraded(message) | Notice::Recovered(message) | Notice::Rebuilt(message) => message,
        }
    }
}

pub struct StoreHandle {
    store: Option<Store>,
    path: PathBuf,
    retention_days: u32,
    auto_cleanup: bool,
    /// 等下一次批量提交的采样。
    pending: Vec<Snapshot>,
    /// 降级期间的环形缓冲。
    ring: VecDeque<Snapshot>,
    last_flush_ms: i64,
    last_retry_ms: i64,
    last_maintenance_ms: i64,
    last_cleanup_ms: i64,
}

impl StoreHandle {
    /// 打开（或新建）库。**这个函数不失败**：打不开就带着降级通知启动，之后每 60 秒重试。
    /// 数据库出问题不该让守护进程起不来——守护进程是一切的中心，存储只是附属。
    pub fn open(path: &Path, retention_days: u32, auto_cleanup: bool, now_ms: i64) -> (StoreHandle, Vec<Notice>) {
        let build = |store: Option<Store>, last_retry_ms: i64| StoreHandle {
            store,
            path: path.to_path_buf(),
            retention_days,
            auto_cleanup,
            pending: Vec::new(),
            ring: VecDeque::new(),
            last_flush_ms: 0,
            last_retry_ms,
            last_maintenance_ms: 0,
            last_cleanup_ms: 0,
        };
        match Store::open_recovering(path) {
            Ok((store, rebuilt)) => (build(Some(store), 0), rebuilt.map(Notice::Rebuilt).into_iter().collect()),
            Err(error) => (build(None, now_ms), vec![Notice::Degraded(format!("无法打开数据库，先以内存缓冲运行：{error}"))]),
        }
    }

    pub fn degraded(&self) -> bool {
        self.store.is_none()
    }

    /// 采样入库：先进缓冲，每 5 秒一个批量事务提交。
    pub fn push(&mut self, sample: Snapshot, now_ms: i64) -> Vec<Notice> {
        self.pending.push(sample);
        if now_ms - self.last_flush_ms < FLUSH_INTERVAL_MS {
            return Vec::new();
        }
        self.last_flush_ms = now_ms;
        self.write_pending(now_ms)
    }

    /// 退出前调用：不等 5 秒间隔，立即把缓冲里的采样落盘。
    /// 降级中则不等重试间隔再补写一次：环形缓冲会随进程消失，能写回多少是多少。
    pub fn flush(&mut self, now_ms: i64) -> Vec<Notice> {
        self.last_flush_ms = now_ms;
        if self.store.is_none() {
            self.last_retry_ms = now_ms - RETRY_INTERVAL_MS;
        }
        self.write_pending(now_ms)
    }

    /// 配置重载后更新保留期与自动清理开关（规格 §3.4：`retention_days`、`auto_cleanup` 改了立即生效）。
    pub fn set_retention_policy(&mut self, retention_days: u32, auto_cleanup: bool) {
        self.retention_days = retention_days;
        self.auto_cleanup = auto_cleanup;
    }

    /// 记一条事件。降级期间事件不缓冲：面板上的"存储降级"状态本身就是提示。
    pub fn add_event(&mut self, ts: i64, kind: &str, message: &str) -> Vec<Notice> {
        self.attempt(|store| store.add_event(ts, kind, message), ts).err().map_or_else(Vec::new, |(_, notices)| notices)
    }

    /// 每个采样 tick 调用：每分钟做一次降采样；`auto_cleanup` 打开时每天做一次保留期清理。
    pub fn maintain(&mut self, now_ms: i64) -> Vec<Notice> {
        if now_ms - self.last_maintenance_ms < MAINTENANCE_INTERVAL_MS {
            return Vec::new();
        }
        self.last_maintenance_ms = now_ms;
        if self.auto_cleanup && now_ms - self.last_cleanup_ms >= DAY_MS {
            self.last_cleanup_ms = now_ms;
            if let Err((_, notices)) = self.cleanup(self.retention_days, now_ms) {
                return notices;
            }
        }
        self.attempt(|store| store.aggregate(now_ms), now_ms).err().map_or_else(Vec::new, |(_, notices)| notices)
    }

    /// 手动或定时的保留期清理（规格 §5.2 `POST /api/cleanup`）。
    /// 失败时返回 `(错误, 降级通知)`；降级中返回 `StoreError::Degraded`。
    pub fn cleanup(&mut self, retention_days: u32, now_ms: i64) -> Result<CleanupReport, (StoreError, Vec<Notice>)> {
        self.attempt(|store| store.cleanup(retention_days, now_ms), now_ms)
    }

    /// 历史查询。降级期间用环形缓冲里的原始点顶上。
    pub fn history(&self, from_ms: i64, to_ms: i64, now_ms: i64) -> Result<Vec<HistoryPoint>, StoreError> {
        match &self.store {
            Some(store) => store.history(from_ms, to_ms, now_ms),
            None => Ok(self.ring.iter().filter(|s| s.ts >= from_ms && s.ts < to_ms).map(HistoryPoint::raw).collect()),
        }
    }

    pub fn recent_events(&self, limit: u32) -> Result<Vec<EventRow>, StoreError> {
        match &self.store {
            Some(store) => store.recent_events(limit),
            None => Err(StoreError::Degraded),
        }
    }

    /// 对库执行一次操作。失败时降级，把 `(错误, 降级通知)` 交给调用方。
    fn attempt<T>(&mut self, action: impl FnOnce(&mut Store) -> Result<T, StoreError>, now_ms: i64) -> Result<T, (StoreError, Vec<Notice>)> {
        let Some(store) = self.store.as_mut() else {
            return Err((StoreError::Degraded, Vec::new()));
        };
        match action(store) {
            Ok(value) => Ok(value),
            Err(error) => {
                let notices = self.degrade(error.to_string(), now_ms);
                Err((error, notices))
            }
        }
    }

    fn write_pending(&mut self, now_ms: i64) -> Vec<Notice> {
        let batch = std::mem::take(&mut self.pending);
        if self.store.is_none() {
            // 降级中：先进环形缓冲，到了重试点再尝试落盘
            self.buffer(batch);
            if now_ms - self.last_retry_ms < RETRY_INTERVAL_MS {
                return Vec::new();
            }
            self.last_retry_ms = now_ms;
            return self.recover();
        }
        if batch.is_empty() {
            return Vec::new();
        }
        match self.attempt(|store| store.append_batch(&batch), now_ms) {
            Ok(()) => Vec::new(),
            Err((_, notices)) => {
                self.buffer(batch);
                notices
            }
        }
    }

    fn buffer(&mut self, samples: Vec<Snapshot>) {
        for sample in samples {
            self.ring_push(sample);
        }
    }

    fn ring_push(&mut self, sample: Snapshot) {
        self.ring.push_back(sample);
        while self.ring.len() > RING_CAPACITY {
            self.ring.pop_front();
        }
    }

    /// 降级后的重试：重新打开库（损坏则重建），把环形缓冲补写进去。
    fn recover(&mut self) -> Vec<Notice> {
        let Ok((mut store, rebuilt)) = Store::open_recovering(&self.path) else {
            // 还是打不开：下一个重试点再来。进入降级时已经报过一次，这里不重复打扰
            return Vec::new();
        };
        let backlog: Vec<Snapshot> = self.ring.drain(..).collect();
        match store.append_batch(&backlog) {
            Ok(()) => {
                self.store = Some(store);
                let count = backlog.len();
                vec![Notice::Recovered(format!("存储恢复，补写 {count} 条采样{}", rebuilt.map_or(String::new(), |text| format!("；{text}"))))]
            }
            Err(error) => {
                self.buffer(backlog);
                vec![Notice::Degraded(error.to_string())]
            }
        }
    }

    /// 进入降级：丢掉库连接，没写进去的采样进环形缓冲。
    fn degrade(&mut self, reason: String, now_ms: i64) -> Vec<Notice> {
        self.store = None;
        // 勘误 E-11：原计划 self.buffer(std::mem::take(&mut self.pending)) 双重可变借用无法编译
        let pending = std::mem::take(&mut self.pending);
        self.buffer(pending);
        self.last_retry_ms = now_ms;
        vec![Notice::Degraded(reason)]
    }
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core store::resilient`
预期：`10 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 5 秒批量提交与写失败降级"
```

## 子计划 2 完成标准

- [ ] `cargo test -p resguard-core` 全绿；`cargo clippy -p resguard-core --all-targets -- -D warnings` 无输出。
- [ ] 预算制的两个前提有测试背书：`the_average_duty_is_exact_despite_wake_up_lateness`（纯逻辑）与 `the_loop_burns_roughly_the_granted_share_and_stops_when_the_parent_closes`（真实线程）。
- [ ] 降级路径闭环有测试：写失败 → 环形缓冲 → 60 秒后重试恢复 → 补写计数正确。
- [ ] `git log --oneline` 能看到 Task 13–21 各自的提交。
