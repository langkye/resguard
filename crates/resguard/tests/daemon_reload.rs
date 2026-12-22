//! 配置热重载（架构说明 §5、规格 §6、L3），对着真的守护进程：
//! SIGHUP 与文件监听为同一份内容只重载一次；内容没变不算重载；非法配置保留旧值并说明原因；
//! 运行时修改写回配置文件之后，文件监听不为它多记一次。

mod support;

use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

// 控制补丁只有 unix 门控的第一条用例在用
#[cfg(unix)]
use resguard_api::proto::{ControlPatch, Patch};

use support::Daemon;

/// 控制关着、内存维持关着，目标由参数给出：只验证配置怎么生效，不产生负载。
/// （内存维持不带就落在默认值上——开；不许被测的守护进程在测试里做内存控制。）
fn config_with_target(target: u32) -> String {
    format!("[control]\nenabled = false\ntarget_cpu = {target}\n[memory]\nenabled = false\n")
}

// SIGHUP 是 unix 机制（规格 §8 门控清单）：用到它的用例逐个门控，文件监听重载用例两平台都跑
#[cfg(unix)]
#[test]
fn schedule_is_fully_hot_reloadable_and_invalid_changes_keep_the_old_plan() {
    let plan = "[[schedule]]\nevery = \"2h\"\nduration = \"15m\"\n";
    let daemon = Daemon::start(&format!("{}{plan}", config_with_target(30)));
    assert_eq!(
        daemon.status().unwrap().schedule.unwrap().trigger,
        "every 2h"
    );
    daemon.write_config(
        "[[schedule]]\ncron = \"* * * * *\"\nduration = \"2m\"\n",
        true,
    );
    let status = daemon.wait_for(
        |s| {
            s.schedule
                .as_ref()
                .is_some_and(|p| p.trigger.starts_with("cron") && p.active)
        },
        "热重载 cron 计划并接续窗口",
    );
    assert_eq!(status.control.workers, 0, "手动关闭时窗口内仍不维持");
    assert!(!status.memory.holder_alive);
    daemon.write_config("[[schedule]]\ncron = \"bad\"\n", false);
    daemon.hang_up();
    let event = daemon.wait_for_event(
        |e| e.message.contains("schedule.cron"),
        "拒绝错误的计划表达式",
    );
    assert_eq!(event.kind, "error");
    assert_eq!(
        daemon.status().unwrap().schedule.unwrap().duration_ms,
        120_000
    );
    daemon.write_config("schedule = []\n", false);
    daemon.wait_for(|s| s.schedule.is_none(), "热重载删除计划");
    assert!(!daemon.stderr_text().contains("要重启才生效"));
}

// 用例机制依赖 SIGHUP 与 Unix socket 补丁：unix 专属（Windows 无 SIGHUP，
// 文件监听热重载由真机验证程序覆盖）
#[cfg(unix)]
#[test]
fn a_change_seen_by_both_sighup_and_the_watcher_reloads_only_once() {
    let daemon = Daemon::start(&config_with_target(30));
    daemon.write_config(&config_with_target(40), false);
    daemon.hang_up();
    assert_eq!(
        daemon
            .wait_for(
                |status| status.control.target_cpu == 40.0,
                "SIGHUP 触发重载"
            )
            .control
            .target_cpu,
        40.0
    );
    // 文件监听稍后也会为这次保存触发一次：内容没变，不该再记一条。
    // 再改一次、不发信号；等监听把这一份应用上，就知道前一次的回调已经处理完了。
    daemon.write_config(&config_with_target(50), false);
    assert_eq!(
        daemon
            .wait_for(
                |status| status.control.target_cpu == 50.0,
                "文件监听触发重载"
            )
            .control
            .target_cpu,
        50.0
    );
    assert_eq!(daemon.reloads(), 2, "40 那份只算一次，加上 50 这份");
    // 运行时修改写回配置文件之后也走了一次重载（Task 31）：文件监听随后为这次写回触发，同样不该再记一条。
    // 停 2.5 秒（去抖窗口 500 毫秒再加余量），让监听的回调先处理完。
    let patch = ControlPatch {
        enabled: Patch::Keep,
        target_cpu: Patch::Set(Some(60.0)),
    };
    assert_eq!(
        daemon.client().unwrap().control(&patch).unwrap().target_cpu,
        60.0
    );
    assert_eq!(
        daemon
            .wait_for(|status| status.control.target_cpu == 60.0, "应用运行时修改")
            .control
            .target_cpu,
        60.0
    );
    std::thread::sleep(Duration::from_millis(2_500));
    assert_eq!(daemon.reloads(), 3, "写回之后的那次重载只算一次");
}

#[test]
fn an_edited_file_is_reloaded_without_a_signal_and_unchanged_content_is_not() {
    let daemon = Daemon::start(&config_with_target(30));
    // 编辑器常见的保存方式：写临时文件再改名
    daemon.write_config(&config_with_target(45), true);
    assert_eq!(
        daemon
            .wait_for(
                |status| status.control.target_cpu == 45.0,
                "文件监听触发重载"
            )
            .control
            .target_cpu,
        45.0
    );
    // 内容没变的保存：不算重载。停 2.5 秒（去抖窗口 500 毫秒再加余量），让这次保存的回调先处理完
    daemon.write_config(&config_with_target(45), false);
    std::thread::sleep(Duration::from_millis(2_500));
    daemon.write_config(&config_with_target(50), false);
    assert_eq!(
        daemon
            .wait_for(
                |status| status.control.target_cpu == 50.0,
                "再次由文件监听触发重载"
            )
            .control
            .target_cpu,
        50.0
    );
    assert_eq!(daemon.reloads(), 2, "45 一次、50 一次；内容没变的保存不计");
}

/// 重载只应改动测试写的那一部分：脚手架统一给出的库文件路径、HTTP 开关与内存开关，
/// 不因重载回到默认值（整份覆写会让 HTTP 以默认值重新打开、内存维持重新开启）。
#[cfg(unix)]
#[test]
fn a_reload_only_changes_the_parts_the_test_wrote() {
    let daemon = Daemon::start(&config_with_target(30));
    daemon.write_config(&config_with_target(40), false);
    daemon.hang_up();
    let status = daemon.wait_for(
        |status| status.control.target_cpu == 40.0,
        "SIGHUP 触发重载",
    );
    assert!(!status.http.enabled, "{status:?}");
    assert!(!status.memory.enabled, "{status:?}");
}

#[cfg(unix)]
#[test]
fn a_rejected_reload_keeps_the_old_config_and_says_why() {
    let mut daemon = Daemon::start(&config_with_target(30));
    daemon.write_config("[control]\nenabled = false\ntarget_cpu = 150\n", false);
    daemon.hang_up();
    let event = daemon.wait_for_event(
        |event| event.message.contains("新配置被拒"),
        "记下被拒的重载",
    );
    assert!(
        event.message.contains("control.target_cpu") && event.message.contains("150"),
        "{event:?}"
    );
    let status = daemon.status().unwrap();
    assert_eq!(
        status.control.target_cpu, 30.0,
        "旧配置原样保留：{status:?}"
    );
    assert!(!status.control.enabled, "{status:?}");
    // 改对了再发一次信号：这一份放行
    daemon.write_config(&config_with_target(35), false);
    daemon.hang_up();
    assert_eq!(
        daemon
            .wait_for(|status| status.control.target_cpu == 35.0, "重载修好的配置")
            .control
            .target_cpu,
        35.0
    );
    // 重载过之后的退出仍然干净
    let (code, _) = daemon.signal(libc::SIGTERM);
    assert_eq!(code, Some(0), "stderr：\n{}", daemon.stderr_text());
}

/// 等待期间守护进程死了：wait_for 应当立即失败并说明子进程退出，而不是空等 10 秒超时。
// SIGKILL 是 unix 机制（规格 §8 门控清单）
#[cfg(unix)]
#[test]
fn a_daemon_that_dies_while_waiting_fails_immediately_with_reason() {
    let mut daemon = Daemon::start(&config_with_target(30));
    daemon.signal(libc::SIGKILL);
    let started = Instant::now();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        daemon.wait_for(|_| false, "一个永远不会满足的条件");
    }))
    .expect_err("wait_for 应当失败");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "子进程已退出，不该等满 10 秒"
    );
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("(无法取回失败信息)");
    assert!(
        message.contains("已退出"),
        "失败信息要说明子进程退出：{message}"
    );
}
