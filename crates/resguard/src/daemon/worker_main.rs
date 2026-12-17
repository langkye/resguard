//! `resguard worker` 子命令的入口：守护进程把自己再拉起来一次，扮演 CPU worker 或内存 holder。
//! 这里是子进程一侧的最后一道安全闸（规格 §7）：设不了 nice / oom_score_adj 就不干活。
//! Windows 第一步不支持负载维持（规格 §10-2）：worker 在本平台拒绝启动。

#[cfg(not(windows))]
use std::io;
#[cfg(not(windows))]
use std::time::Duration;

#[cfg(target_os = "macos")]
use resguard_core::load;
#[cfg(not(windows))]
use resguard_core::load::{clock::SystemClock, cpu_worker, lines, mem_holder, region::HoldRegion};

/// 正常退出。
#[cfg(not(windows))]
pub const EXIT_OK: i32 = 0;
/// 申请或持有内存失败。守护进程按定案 M1 处理。
#[cfg(not(windows))]
pub const EXIT_HOLD_FAILED: i32 = 1;
/// 准备工作失败（设不了 nice / oom_score_adj、建不了持有区）：没干活就退出。
pub const EXIT_SETUP_FAILED: i32 = 2;

/// holder 每个 tick 读一次 RSS、回报一行，与守护进程的采样同节拍。
#[cfg(not(windows))]
const HOLDER_TICK: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum WorkerRole {
    Cpu,
    Mem,
}

/// 子进程的 main：返回退出码。
pub fn run(role: WorkerRole, block_size: Option<usize>, parent: Option<u32>) -> i32 {
    // Windows 第一步不支持负载维持（规格 §10-2）：worker 拒绝启动，任何人都不能在本平台拉起 worker
    #[cfg(windows)]
    {
        let _ = (role, block_size, parent);
        eprintln!("resguard worker: Windows 第一步不支持负载维持（worker 不能在本平台运行）");
        return EXIT_SETUP_FAILED;
    }
    #[cfg(not(windows))]
    {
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
}

#[cfg(not(windows))]
fn run_cpu() -> i32 {
    if let Err(e) = cpu_worker::apply_nice(cpu_worker::WORKER_NICE) {
        eprintln!(
            "resguard worker: 设不了 nice {}，不产生负载：{e}",
            cpu_worker::WORKER_NICE
        );
        return EXIT_SETUP_FAILED;
    }
    let control = lines::spawn_line_reader(io::stdin());
    // stdin 关闭与心跳超时都是正常退出
    match cpu_worker::run_loop(&SystemClock, &control, cpu_worker::HEARTBEAT_TIMEOUT_US) {
        cpu_worker::ExitReason::ParentGone | cpu_worker::ExitReason::HeartbeatLost => EXIT_OK,
    }
}

#[cfg(not(windows))]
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

#[cfg(all(not(target_os = "macos"), not(windows)))]
fn watch_parent(_parent: Option<u32>) {}
