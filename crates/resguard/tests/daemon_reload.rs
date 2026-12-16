//! 配置热重载（架构说明 §5、规格 §6、L3），对着真的守护进程：
//! SIGHUP 与文件监听为同一份内容只重载一次；内容没变不算重载；非法配置保留旧值并说明原因；
//! 运行时修改写回配置文件之后，文件监听不为它多记一次。

mod support;

use std::time::Duration;

use resguard_api::proto::{ControlPatch, Patch};

use support::Daemon;

/// 控制关着、内存维持关着，目标由参数给出：只验证配置怎么生效，不产生负载。
/// （内存维持不带就落在默认值上——开；不许被测的守护进程在测试里做内存控制。）
fn config_with_target(target: u32) -> String {
    format!("[control]\nenabled = false\ntarget_cpu = {target}\n[memory]\nenabled = false\n")
}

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
