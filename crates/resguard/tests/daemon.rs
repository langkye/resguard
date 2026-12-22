//! 真正的 `resguard daemon`（规格 §8：daemon 用真实进程测）：启动、经本地通道对话、单实例、退出。

mod support;

use std::io::Read;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

// 补丁类型跨平台（proto 层），unix 门控的用例之外 main 侧用例也用
use resguard_api::proto::{ControlPatch, Patch};

#[cfg(unix)]
use support::ONE_WORKER;
use support::{ensure_dead, spawn, Daemon, RuntimeEnv, QUIET};

// worker 的生命周期断言用的是 libc 信号（SIGTERM、信号 0 探活）：unix 机制专项（规格 §8 门控清单）
#[cfg(unix)]
#[test]
fn the_daemon_serves_the_api_and_stops_within_two_seconds() {
    let mut daemon = Daemon::start(ONE_WORKER);
    // 真的采到了这台机器，也真的拉起了一个 worker
    let status = daemon.wait_for(|status| status.control.workers == 1, "拉起 worker");
    let snapshot = status.snapshot.as_ref().expect("已有采样");
    assert!(snapshot.mem_total > 0, "{snapshot:?}");
    assert!(!snapshot.cpu_cores.is_empty(), "{snapshot:?}");
    assert_eq!(status.control.worker_pids.len(), 1, "{status:?}");
    assert!(!status.store_degraded, "{status:?}");
    assert!(!status.http.enabled, "测试配置里 HTTP 是关的");

    // 写命令经同一个 socket 生效：写回配置文件、走一次重载，新目标随即出现在状态里
    let patch = ControlPatch {
        enabled: Patch::Keep,
        target_cpu: Patch::Set(Some(50.0)),
    };
    let view = daemon.client().unwrap().control(&patch).unwrap();
    assert_eq!(
        (view.target_cpu, view.overridden),
        (50.0, false),
        "写回了文件：内存与文件一致"
    );
    assert_eq!(
        daemon
            .wait_for(|status| status.control.target_cpu == 50.0, "应用新目标")
            .control
            .target_cpu,
        50.0
    );

    // 历史与事件写进了库，又读得回来（第一个采样入库时立即提交一次）
    assert!(
        !daemon
            .client()
            .unwrap()
            .history(None, None)
            .unwrap()
            .is_empty(),
        "至少有一个历史点"
    );
    let events = daemon.client().unwrap().events(None).unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.message == "ResGuard 已启动"),
        "{events:?}"
    );

    // SIGTERM：worker 随之结束，落盘，退出（架构说明 §5：目标 2 秒内）
    let worker_pid = status.control.worker_pids[0];
    let (code, elapsed) = daemon.signal(libc::SIGTERM);
    assert_eq!(code, Some(0), "stderr：\n{}", daemon.stderr_text());
    assert!(
        elapsed < Duration::from_secs(2),
        "从 SIGTERM 到退出用了 {elapsed:?}。stderr：\n{}",
        daemon.stderr_text()
    );
    assert!(
        !daemon.socket.exists(),
        "退出时删掉 socket 文件（总览 D-17）"
    );
    assert!(
        daemon.root.join("history.db").exists(),
        "库文件留在临时目录里"
    );
    // SAFETY: 信号 0 只做存在性检查，不发任何信号。
    assert_ne!(
        unsafe { libc::kill(worker_pid as libc::pid_t, 0) },
        0,
        "worker 已随守护进程结束"
    );
}

// restart 的停止侧是 SIGTERM：unix 机制专项
#[cfg(unix)]
#[test]
fn a_runtime_change_is_written_to_the_config_file_and_outlives_a_restart() {
    let mut daemon = Daemon::start(QUIET);
    let patch = ControlPatch {
        enabled: Patch::Keep,
        target_cpu: Patch::Set(Some(45.0)),
    };
    let view = daemon.client().unwrap().control(&patch).unwrap();
    assert_eq!(
        (view.target_cpu, view.overridden),
        (45.0, false),
        "写回了文件：内存与文件一致"
    );
    // 配置文件里是新值，原有的部分原样保留
    let text = std::fs::read_to_string(&daemon.config_path).unwrap();
    assert!(
        text.contains("target_cpu = 45.0"),
        "配置文件里是新值：{text}"
    );
    assert!(
        text.contains("http_enabled = false") && text.contains("[memory]"),
        "其余部分原样保留：{text}"
    );
    // 重启之后还在：运行时修改不是只在内存里的
    assert_eq!(
        daemon.restart(),
        Some(0),
        "stderr：\n{}",
        daemon.stderr_text()
    );
    let status = daemon.wait_for(
        |status| status.snapshot.is_some(),
        "重启后拿出第一个成功采样",
    );
    assert_eq!(status.control.target_cpu, 45.0, "{status:?}");
    assert!(!status.control.overridden, "{status:?}");
}

#[test]
fn a_second_instance_in_the_same_runtime_dir_refuses_to_start() {
    let daemon = Daemon::start(QUIET);
    // 同一个运行时位置再起一个：unix 撞 socket 文件锁，Windows 撞命名互斥量（规格 §5）
    let stderr = failed_start(
        &daemon.config_path,
        Isolation::SameAs(daemon.runtime_env.clone()),
    );
    assert!(stderr.contains("已有 ResGuard 实例"), "{stderr}");
    // 先来的那个不受影响
    assert!(daemon.status().unwrap().snapshot.is_some());
}

#[test]
fn a_target_above_the_default_soft_cap_is_rejected_with_guidance() {
    // QUIET 配置没写 max_target_cpu（目标 30）：生效上限 = max(90, 30) = 90，状态视图里看得见
    let daemon = Daemon::start(QUIET);
    assert_eq!(daemon.status().unwrap().control.max_target_cpu, 90.0);
    let patch = ControlPatch {
        enabled: Patch::Keep,
        target_cpu: Patch::Set(Some(91.0)),
    };
    let error = daemon.client().unwrap().control(&patch).unwrap_err();
    // 错误体原样来自守护进程的配置校验：字段、上限与指引都在
    assert!(
        matches!(&error, resguard::client::ClientError::Api(body)
            if body.field == "control.target_cpu"
                && body.message.contains("91.0 超过上限 90.0（缺省 90；需要更高目标时在配置文件设置 control.max_target_cpu）")),
        "{error}"
    );
    // 被拒的请求不留痕迹；恰好到上限的 90 放行并写回
    assert_eq!(daemon.status().unwrap().control.target_cpu, 30.0);
    let patch = ControlPatch {
        enabled: Patch::Keep,
        target_cpu: Patch::Set(Some(90.0)),
    };
    let view = daemon.client().unwrap().control(&patch).unwrap();
    assert_eq!((view.target_cpu, view.max_target_cpu), (90.0, 90.0));
    let text = std::fs::read_to_string(&daemon.config_path).unwrap();
    assert!(text.contains("target_cpu = 90.0"), "写回了文件：{text}");
}

#[test]
fn a_bad_config_stops_startup_and_names_the_offending_field() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    std::fs::write(&config_path, "[control]\ntarget_cpu = 150\n").unwrap();
    let stderr = failed_start(&config_path, Isolation::Fresh);
    // 维持开关先于取值范围被校验（规格 §7）：Windows 上 150 还没轮到，control.enabled 先拒
    #[cfg(unix)]
    assert!(
        stderr.contains("control.target_cpu") && stderr.contains("150"),
        "{stderr}"
    );
    #[cfg(windows)]
    assert!(stderr.contains("control.enabled"), "{stderr}");
    assert!(
        !dir.path().join("resguard.sock").exists(),
        "没走到绑定 socket 那一步"
    );
}

#[test]
fn a_missing_config_path_is_an_error_not_a_silent_default() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("nope.toml");
    let stderr = failed_start(&config_path, Isolation::Fresh);
    assert!(stderr.contains("nope.toml"), "{stderr}");
}

/// 注定起不来的守护进程：不论测试怎么失败，退出前都结束它。
struct Doomed(Child);

impl Drop for Doomed {
    fn drop(&mut self) {
        ensure_dead(&mut self.0);
    }
}

/// 运行时隔离的给定方式：`Fresh` 独占一份（unix 的临时目录由本函数内部持有到子进程退出）；
/// `SameAs` 撞指定实例的同一个运行时位置（测单实例锁拒启）。
enum Isolation {
    Fresh,
    SameAs(support::RuntimeEnv),
}

/// 跑一次注定起不来的 `resguard daemon --config PATH`：等它退出，确认退出码是 1，返回它的 stderr。
/// 它要是不退出（不该启动的却启动了），10 秒后失败。
fn failed_start(config_path: &Path, isolation: Isolation) -> String {
    // unix 的 Fresh 用临时目录装运行时：活到本函数结束（那时子进程早已退出）
    #[cfg(unix)]
    let _dir_guard = if matches!(isolation, Isolation::Fresh) {
        Some(tempfile::tempdir().unwrap())
    } else {
        None
    };
    let runtime_env = match isolation {
        Isolation::Fresh => {
            #[cfg(unix)]
            {
                RuntimeEnv::for_dir(_dir_guard.as_ref().expect("Fresh 应已建好临时目录").path())
            }
            #[cfg(windows)]
            {
                RuntimeEnv::unique()
            }
        }
        Isolation::SameAs(env) => env,
    };
    let mut doomed = Doomed(spawn(config_path, runtime_env, Stdio::piped()));
    let child = &mut doomed.0;
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("查询子进程状态") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "resguard daemon 没有因为启动失败而退出"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .expect("stderr 已接通")
        .read_to_string(&mut stderr)
        .unwrap();
    assert_eq!(
        status.code(),
        Some(1),
        "启动失败的退出码是 1。stderr：\n{stderr}"
    );
    stderr
}
