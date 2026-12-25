//! `resguard worker` 子命令的入口：守护进程把自己再拉起来一次，扮演 CPU worker 或内存 holder。
//! 这里是子进程一侧的最后一道安全闸（规格 §7）：设不了让步优先级 / oom_score_adj 就不干活。
//! Windows 与 unix 走同一组真实路径；孤儿保护由父进程侧提供（unix 的 pdeathsig/kqueue、
//! windows 的 Job Object），加上下面的心跳兜底。

use std::io;
use std::time::Duration;

#[cfg(target_os = "macos")]
use resguard_core::load;
use resguard_core::load::{clock::SystemClock, cpu_worker, lines, mem_holder, region::HoldRegion};

/// 正常退出。
pub const EXIT_OK: i32 = 0;
/// 申请或持有内存失败。守护进程按定案 M1 处理。
pub const EXIT_HOLD_FAILED: i32 = 1;
/// 准备工作失败（设不了让步优先级 / oom_score_adj、建不了持有区）：没干活就退出。
pub const EXIT_SETUP_FAILED: i32 = 2;

/// holder 每个 tick 读一次 RSS、回报一行，与守护进程的采样同节拍。
const HOLDER_TICK: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum WorkerRole {
    Cpu,
    Mem,
}

/// 子进程的 main：返回退出码。
pub fn run(role: WorkerRole, block_size: Option<usize>, parent: Option<u32>) -> i32 {
    watch_parent(parent);
    match (role, block_size) {
        (WorkerRole::Cpu, _) => run_cpu(),
        (WorkerRole::Mem, Some(block_size)) => run_mem(block_size),
        (WorkerRole::Mem, None) => {
            eprintln!("resguard worker: --role mem 需要 --block-size");
            EXIT_SETUP_FAILED
        }
    }
}

fn run_cpu() -> i32 {
    // 让步优先级是硬闸：设不了就不产生负载（规格 §7）。
    #[cfg(unix)]
    if let Err(e) = cpu_worker::apply_priority() {
        eprintln!(
            "resguard worker: 设不了 nice {}，不产生负载：{e}",
            cpu_worker::WORKER_NICE
        );
        return EXIT_SETUP_FAILED;
    }
    #[cfg(windows)]
    if let Err(e) = cpu_worker::apply_priority() {
        eprintln!("resguard worker: 设不了 BELOW_NORMAL 优先级，不产生负载：{e}");
        return EXIT_SETUP_FAILED;
    }
    // HighQoS 与计时精度是尽力而为：失败只影响调度姿态与校准粒度。
    #[cfg(windows)]
    cpu_worker::declare_high_qos();
    // 变量持有到函数结束：计时精度保持整个工作期，Drop 时配对 timeEndPeriod。
    #[cfg(windows)]
    let _timer_resolution = cpu_worker::TimerResolution::request();
    let control = lines::spawn_line_reader(io::stdin());
    // stdin 关闭与心跳超时都是正常退出
    match cpu_worker::run_loop(&SystemClock, &control, cpu_worker::HEARTBEAT_TIMEOUT_US) {
        cpu_worker::ExitReason::ParentGone | cpu_worker::ExitReason::HeartbeatLost => EXIT_OK,
    }
}

fn run_mem(block_size: usize) -> i32 {
    if let Err(e) = mem_holder::apply_oom_score_adj() {
        eprintln!("resguard worker: 设不了 oom_score_adj，不持有内存：{e}");
        return EXIT_SETUP_FAILED;
    }
    let mut region = match HoldRegion::new(block_size, 0) {
        Ok(region) => region,
        Err(e) => {
            eprintln!("resguard worker: 建不了持有区：{e}");
            return EXIT_SETUP_FAILED;
        }
    };
    let control = lines::spawn_line_reader(io::stdin());
    let mut output = io::stdout().lock();
    let heartbeat = Duration::from_micros(cpu_worker::HEARTBEAT_TIMEOUT_US as u64);
    match mem_holder::run_holder(&mut region, &control, &mut output, HOLDER_TICK, heartbeat) {
        mem_holder::HolderExit::TargetGone | mem_holder::HolderExit::HeartbeatLost => EXIT_OK,
        mem_holder::HolderExit::Failed => EXIT_HOLD_FAILED,
    }
}

/// macOS 没有 PDEATHSIG：父进程把自己的 pid 传下来，子进程用 kqueue 监听它。失败时只剩心跳兜底。
#[cfg(target_os = "macos")]
fn watch_parent(parent: Option<u32>) {
    match parent {
        Some(pid) => {
            if let Err(e) = load::orphan::watch_parent_exit(pid) {
                eprintln!("resguard worker: 监听不了父进程，只剩心跳兜底：{e}");
            }
        }
        None => eprintln!("resguard worker: 没有 --parent，只剩心跳兜底"),
    }
}

/// Linux 的 pdeathsig 已在 LoadManager 的 spawn 侧（pre_exec）；Windows 的 Job Object
/// 同样在父进程侧（LoadManager 持有）。子进程这边不需要额外监听。
#[cfg(not(target_os = "macos"))]
fn watch_parent(_parent: Option<u32>) {}
