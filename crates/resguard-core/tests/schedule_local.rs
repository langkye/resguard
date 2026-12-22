//! 系统本地时区的夏令时边界。独立子进程携带 TZ，避免修改并行测试的进程环境。
//! 只跑 unix：TZ 环境变量是 unix libc 的机制，Windows 的 chrono::Local 读系统时区
//! （CI runner 是 UTC，没有可拨的夏令时边界）——这份覆盖留在能控制时区的平台。
#![cfg(unix)]

use chrono::{Local, TimeZone};
use resguard_core::schedule::{evaluate, Trigger};

#[test]
fn local_wall_clock_grids_follow_daylight_saving() {
    if std::env::var_os("RESGUARD_DST_TEST_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "local_wall_clock_grids_follow_daylight_saving",
                "--nocapture",
            ])
            .env("RESGUARD_DST_TEST_CHILD", "1")
            .env("TZ", "America/New_York")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let local = |y, m, d, h, min| {
        Local
            .with_ymd_and_hms(y, m, d, h, min, 0)
            .single()
            .unwrap()
            .timestamp_millis()
    };
    for (month, day) in [(3, 8), (11, 1)] {
        let now = local(2026, month, day, 8, 0);
        let trigger = Trigger::parse(Some("2h"), None, None).unwrap();
        let window = evaluate(&trigger, 60_000, now, &Local);
        assert!(
            window.in_window,
            "夏令时切换日的 08:00 仍在两小时墙钟网格上：{window:?}"
        );
        assert_eq!(window.start_ms, Some(now));
        assert_eq!(window.next_ms, Some(local(2026, month, day, 10, 0)));
    }
    let cron = Trigger::parse(None, Some("30 2 * * *"), None).unwrap();
    let window = evaluate(&cron, 60_000, local(2026, 3, 8, 1, 59), &Local);
    assert!(!window.in_window);
    assert_eq!(
        window.next_ms,
        Some(local(2026, 3, 9, 2, 30)),
        "春季不存在的 02:30 当天跳过"
    );
}

#[test]
fn a_calendar_grid_skips_a_missing_local_day() {
    if std::env::var_os("RESGUARD_DST_TEST_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_calendar_grid_skips_a_missing_local_day",
                "--nocapture",
            ])
            .env("RESGUARD_DST_TEST_CHILD", "1")
            .env("TZ", "Pacific/Apia")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let now = Local
        .with_ymd_and_hms(2011, 12, 28, 12, 0, 0)
        .single()
        .unwrap()
        .timestamp_millis();
    let next = Local
        .with_ymd_and_hms(2012, 1, 1, 0, 0, 0)
        .single()
        .unwrap()
        .timestamp_millis();
    // 当地跨过国际日期变更线，2011-12-30 整天不存在；两日网格下一次应为 2012-01-01。
    let trigger = Trigger::parse(Some("2d"), None, None).unwrap();
    let window = evaluate(&trigger, 3_600_000, now, &Local);
    assert_eq!(window.next_ms, Some(next));
    assert!(!window.expired && !window.in_window);
}
