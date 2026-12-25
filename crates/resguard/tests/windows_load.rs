//! 负载维持的 Windows 端到端（规格 §2/§4/§7）：用真二进制拉起 worker/holder 子进程，
//! 覆盖 spawn、控制帧、驻留上报、回收与孤儿清理。unix 侧的等价覆盖在 `tests/worker.rs`。
#![cfg(windows)]

use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use resguard_core::collector::ProcIds;
use resguard_core::load::{LoadCommand, LoadManager};

const MIB: usize = 1024 * 1024;

fn exe() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_resguard"))
}

fn command(workers: u32, d: f32, holder_target: Option<u64>) -> LoadCommand {
    LoadCommand {
        workers,
        d,
        holder_target,
    }
}

fn wait_until(mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cond() {
        assert!(Instant::now() < deadline, "10 秒内条件未满足");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn cpu_workers_persist_until_the_command_releases_them() {
    let mut manager = LoadManager::new(exe(), MIB);
    let applied = manager.apply(&command(1, 1.0, None)).unwrap();
    assert_eq!(applied.spawned_workers, 1);
    let pid = manager.proc_ids().workers[0];
    // 控制帧随 apply 已送达；worker 应持续活着（帧即心跳）
    std::thread::sleep(Duration::from_millis(500));
    assert!(manager.reap().is_empty(), "worker 不应在这段时间退出");
    assert_eq!(manager.proc_ids().workers, vec![pid], "worker 仍是同一个");

    // 释放：命令量归零，worker 被主动结束
    let applied = manager.apply(&command(0, 0.0, None)).unwrap();
    assert_eq!(applied.killed_workers, 1);
    assert_eq!(manager.proc_ids(), ProcIds::default());
    assert!(manager.reap().is_empty(), "主动结束不算异常退出");
}

#[test]
fn the_holder_grows_to_the_target_and_reports_residency() {
    let mut manager = LoadManager::new(exe(), MIB);
    let target = 64 * MIB as u64;
    let applied = manager.apply(&command(0, 0.0, Some(target))).unwrap();
    assert!(applied.spawned_holder);
    // holder 每 tick 上报一次驻留量；读到 ≥ 目标说明 VirtualAlloc + touch 链路真实工作
    wait_until(|| {
        manager.reap();
        manager.worker_state().holder_alive && manager.worker_state().holder_resident >= target
    });
    let applied = manager.apply(&command(0, 0.0, None)).unwrap();
    assert!(applied.killed_holder);
    assert!(manager.proc_ids().holder.is_none());
}

#[test]
fn workers_and_holder_run_together_and_shutdown_clears_everything() {
    let mut manager = LoadManager::new(exe(), MIB);
    manager
        .apply(&command(2, 2.0, Some(8 * MIB as u64)))
        .unwrap();
    wait_until(|| {
        manager.reap();
        manager.proc_ids().workers.len() == 2 && manager.worker_state().holder_alive
    });
    manager.shutdown();
    assert_eq!(manager.proc_ids(), ProcIds::default());
    assert!(manager.reap().is_empty());
}

/// 孤儿清理（Job Object 的 kill-on-close）：拉起子进程的进程被强杀（不给任何清理机会），
/// 它的 worker/holder 必须跟着死。helper 用 `#[ignore]` 测试单独跑，pid 写进临时文件供核对。
#[test]
fn children_die_with_their_spawning_process() {
    let dir = tempfile::tempdir().unwrap();
    let pids_path = dir.path().join("pids.txt");
    let mut helper = Command::new(std::env::current_exe().unwrap())
        .args([
            "helper_spawns_children_then_waits_to_be_killed",
            "--exact",
            "--ignored",
        ])
        .env("RESGUARD_W2_TEST_PIDS", &pids_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("拉起 helper 测试进程");
    // 等 helper 把子进程拉起来并写下 pid
    let deadline = Instant::now() + Duration::from_secs(15);
    let pids = loop {
        if let Ok(text) = std::fs::read_to_string(&pids_path) {
            let numbers: Vec<u32> = text
                .split_whitespace()
                .filter_map(|n| n.parse().ok())
                .collect();
            if numbers.len() == 2 {
                break numbers;
            }
        }
        if let Some(status) = helper.try_wait().unwrap() {
            panic!("helper 提前退出（{status}）：没等到 pid 文件");
        }
        assert!(Instant::now() < deadline, "15 秒内没等到 pid 文件");
        std::thread::sleep(Duration::from_millis(50));
    };
    let children_alive = |pids: &[u32]| pids.iter().all(|pid| tasklist_has_pid(*pid));
    assert!(children_alive(&pids), "helper 活着时子进程应都活着");

    // 模拟崩溃：TerminateProcess 绕过一切清理（shutdown、Drop 都不会跑）
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Threading::TerminateProcess;
        // SAFETY: 句柄是本测试持有的 helper 进程；强杀正是要绕过一切清理。
        let ok = unsafe { TerminateProcess(helper.as_raw_handle(), 1) };
        assert_ne!(ok, 0, "强杀 helper 失败");
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while helper.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "helper 10 秒内应被强杀");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Job Object 随 helper 的最后一个句柄关闭而触发 kill-on-close：子进程必须消失
    wait_until(|| !children_alive(&pids));
}

/// helper 测试：独立进程里建 LoadManager 拉起真实 worker/holder，写下 pid 后等待被强杀。
#[test]
#[ignore = "由 children_die_with_their_spawning_process 以 --ignored --exact 单独拉起"]
fn helper_spawns_children_then_waits_to_be_killed() {
    let mut manager = LoadManager::new(exe(), MIB);
    manager
        .apply(&command(1, 0.5, Some(4 * MIB as u64)))
        .unwrap();
    let pids = manager.proc_ids();
    let path = std::env::var("RESGUARD_W2_TEST_PIDS").expect("外层测试会注入 pid 文件路径");
    std::fs::write(
        path,
        format!(
            "{} {}\n",
            pids.workers[0],
            pids.holder.expect("holder 已拉起")
        ),
    )
    .unwrap();
    // 正常情况下外层几秒内就会强杀本进程；走到这里说明没人来杀，自己收尾让测试结束。
    std::thread::sleep(Duration::from_secs(30));
    manager.shutdown();
}

/// `tasklist /FI "PID eq <pid>"`：进程活着为真。给孤儿测试用的存在性探针。
fn tasklist_has_pid(pid: u32) -> bool {
    let output = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .expect("跑 tasklist");
    let text = String::from_utf8_lossy(&output.stdout);
    text.contains(&format!("\"{pid}\""))
}

/// 独立 worker 进程：stdin 开着就活着，stdin 关闭就正常退出（退出码 0）。
#[test]
fn a_standalone_worker_exits_when_stdin_closes() {
    let mut child = Command::new(exe())
        .args(["worker", "--role", "cpu"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("拉起 worker");
    let mut stdin: ChildStdin = child.stdin.take().unwrap();
    std::thread::sleep(Duration::from_millis(700));
    assert!(try_wait_alive(&mut child), "stdin 开着时 worker 应活着");
    writeln!(stdin, r#"{{"duty":0.5}}"#).unwrap();
    stdin.flush().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(try_wait_alive(&mut child), "收到控制帧后 worker 应继续活着");
    drop(stdin);
    // 同对拍测试：3 秒墙钟界在挤兑的 runner 上对 BELOW_NORMAL 进程过紧，放宽到心跳尺度 10s
    let deadline = Instant::now() + Duration::from_secs(10);
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        assert!(Instant::now() < deadline, "stdin 关闭后 worker 应退出");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(code, Some(0), "stdin 关闭是正常退出");
}

fn try_wait_alive(child: &mut Child) -> bool {
    matches!(child.try_wait(), Ok(None))
}

/// 采集器对拍：真 worker 满烧（duty 1.0），collector 经 OpenProcess + GetProcessTimes
/// 计量它的 CPU，load_worker 应显著大于 0（核心单测用自身 pid 充当替身，这里上真进程）。
#[test]
fn collector_measures_a_real_busy_worker() {
    // platform() 返回 Box<dyn Collector>：trait object 的方法不要求 trait 在作用域内
    use resguard_core::collector::{platform, ProcIds, SampleResult};
    use resguard_core::model::Snapshot;

    let mut child = Command::new(exe())
        .args(["worker", "--role", "cpu"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("拉起 worker");
    let mut stdin: ChildStdin = child.stdin.take().unwrap();
    writeln!(stdin, r#"{{"duty":1.0}}"#).unwrap();
    stdin.flush().unwrap();
    let procs = ProcIds {
        workers: vec![child.id()],
        holder: None,
    };
    let mut collector = platform();
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };
    // 首采样预热（记基线）；worker 从拉起就在烧
    assert!(matches!(
        collector.sample(&procs, now()),
        SampleResult::Warmup
    ));
    std::thread::sleep(Duration::from_millis(1100));
    let snapshot = match collector.sample(&procs, now()) {
        SampleResult::Data(snapshot) => *snapshot,
        other => panic!("应产出数据，实际 {other:?}"),
    };
    let Snapshot {
        load_worker,
        load_holder,
        ..
    } = snapshot;
    // duty 1.0 的 worker 拿满一个核：占整机 100/核数。阈值按核数折算（0.4 给调度与
    // 记账粒度留量），不假设 runner 核数——4 核 runner 上满烧 worker 只有 ~25 整机百分比。
    let one_core_share = 100.0 / collector.ncpu() as f32;
    assert!(
        load_worker > one_core_share * 0.4,
        "duty 1.0 的真 worker 应被计到至少 {one_core_share} 的四成，实测 {load_worker}"
    );
    assert_eq!(load_holder, 0.0);
    // 收尾：关 stdin 让 worker 正常退出。时限对齐产品自身的心跳尺度（10s）：BELOW_NORMAL 的
    // worker 在并行测试挤兑的 runner 上休息窗很窄，3 秒墙钟界曾被饿穿（CI 实测）
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "worker 10 秒内应退出");
        std::thread::sleep(Duration::from_millis(20));
    }
}
