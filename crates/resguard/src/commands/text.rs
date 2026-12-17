//! 命令行输出（README「命令」一节）：把 API 的应答变成给人看的几行字。纯函数，不碰 IO。

use resguard_api::proto::{CleanupView, HttpView, MemoryView, StatusResponse};
use resguard_core::model::Snapshot;

use crate::fmt::{bytes, duration, pct, phase_label, ratio, zone_label};
use crate::timefmt;

/// `resguard status`：五行左右，一行一个方面。
pub fn status_text(status: &StatusResponse) -> String {
    let mut lines = vec![format!("采样时间  {}", sampled(status)), cpu_line(status)];
    if let Some(snapshot) = &status.snapshot {
        lines.push(load_line(snapshot));
    }
    lines.push(memory_line(status));
    lines.push(service_line(status));
    if let Some(schedule) = &status.schedule {
        lines.push(format!("计划      {}", schedule_text(schedule)));
    }
    lines.join("\n")
}

fn sampled(status: &StatusResponse) -> String {
    status.snapshot.as_ref().map_or_else(
        || "暂无采样（守护进程刚启动，或采样一直在失败）".to_owned(),
        |snapshot| timefmt::local(snapshot.ts),
    )
}

fn cpu_line(status: &StatusResponse) -> String {
    let control = &status.control;
    let mut parts = vec![format!(
        "目标 {}% ±{}%",
        pct(control.target_cpu),
        pct(control.deadband)
    )];
    if let Some(snapshot) = &status.snapshot {
        parts.push(format!("当前 {}%", pct(snapshot.cpu_total)));
    }
    if !control.enabled {
        parts.push("控制已关闭".to_owned());
    }
    parts.push(zone_label(&control.zone).to_owned());
    parts.push(format!(
        "worker {}/{}",
        control.workers, control.max_workers
    ));
    parts.push(format!("预算 {:.2}", control.d));
    if control.saturated {
        parts.push("饱和：是".to_owned());
    }
    if control.suspended {
        parts.push("崩溃风暴暂停中".to_owned());
    }
    parts.push(format!(
        "修改未写回：{}",
        if control.overridden { "是" } else { "否" }
    ));
    format!("CPU       {}", parts.join("   "))
}

/// 负载拆分：ResGuard 自己贡献了多少，其余来自哪里（规格 §5.3 的「ResGuard 自身贡献」）。
fn load_line(snapshot: &Snapshot) -> String {
    format!(
        "负载      ResGuard 自身 {}%（worker {}%，holder {}%）   外部 {}%",
        pct(snapshot.load_worker + snapshot.load_holder),
        pct(snapshot.load_worker),
        pct(snapshot.load_holder),
        pct(snapshot.external_cpu())
    )
}

fn memory_line(status: &StatusResponse) -> String {
    let memory = &status.memory;
    let mut parts = Vec::new();
    if memory.enabled {
        parts.push(format!(
            "目标 {}% ±{}%",
            pct(memory.target_percent),
            pct(memory.deadband_percent)
        ));
    } else {
        parts.push("维持已关闭".to_owned());
    }
    if let Some(snapshot) = &status.snapshot {
        parts.push(format!(
            "当前 {}%（{} / {}，可用 {}）",
            pct(ratio(snapshot.mem_used, snapshot.mem_total)),
            bytes(snapshot.mem_used),
            bytes(snapshot.mem_total),
            bytes(snapshot.mem_available)
        ));
    }
    if memory.enabled {
        // M4：持有量是 holder 的实际驻留量，与命令量可以不一样——不一样时两个都给
        if memory.held_target_bytes == memory.held_bytes {
            parts.push(format!("持有 {}", bytes(memory.held_bytes)));
        } else {
            parts.push(format!(
                "持有 {}（命令 {}）",
                bytes(memory.held_bytes),
                bytes(memory.held_target_bytes)
            ));
        }
        parts.push(format!("阶段：{}", phase_label(&memory.phase)));
        parts.push(format!("安全底线 {}%", pct(memory.safety_floor_percent)));
    }
    format!("内存      {}", parts.join("   "))
}

fn service_line(status: &StatusResponse) -> String {
    let store = if status.store_degraded {
        "存储 降级中（历史与事件暂不可用）"
    } else {
        "存储 正常"
    };
    let failures = if status.paused {
        format!("控制已暂停：采样连续失败 {} 次", status.fail_streak)
    } else {
        format!("连续采样失败 {}", status.fail_streak)
    };
    format!(
        "服务      {store}   {}   {failures}   已运行 {}",
        http_state(&status.http),
        duration(status.uptime_ms)
    )
}

fn http_state(http: &HttpView) -> String {
    let mut text = if !http.enabled {
        format!("HTTP 关 {}", http.listen)
    } else if http.listening {
        format!("HTTP 开 {}（监听中）", http.listen)
    } else {
        format!("HTTP 开 {}（没在监听：端口被占用？）", http.listen)
    };
    if http.overridden {
        text.push_str("，修改未写回");
    }
    text
}

/// `resguard http on|off` 的结果。`listening`：开了之后是否真的监听上了。
pub fn http_text(view: &HttpView, listening: bool) -> String {
    if !view.enabled {
        return "HTTP 服务已关闭".to_owned();
    }
    if listening {
        return format!("HTTP 服务已开启：http://{}/", view.listen);
    }
    format!("HTTP 服务已开启，但还没监听上（地址 {} 被占用？）。守护进程会自动重试，用 resguard status 查看状态。", view.listen)
}

/// `resguard memory` 的结果。
pub fn memory_text(view: &MemoryView) -> String {
    if !view.enabled {
        return "内存控制已关闭".to_owned();
    }
    format!(
        "内存控制已开启：目标 {:.1}%，死区 {:.1}%",
        view.target_percent, view.deadband_percent
    )
}

/// `resguard memory target` 的结果：目标改到多少；开关关着时注明开启后才生效。
pub fn memory_target_text(view: &MemoryView) -> String {
    if !view.enabled {
        return format!(
            "内存目标已改为 {:.1}%（内存控制当前关闭，开启后生效）",
            view.target_percent
        );
    }
    format!(
        "内存目标已改为 {:.1}%，死区 {:.1}%",
        view.target_percent, view.deadband_percent
    )
}

/// CLI 与 TUI 共用的计划描述；时间带日期，跨日窗口也不会歧义。
pub fn schedule_text(view: &resguard_api::proto::ScheduleView) -> String {
    let time = |ms: Option<i64>| ms.map_or_else(|| "无".into(), timefmt::local);
    let state = if !view.enabled {
        "已停用".to_owned()
    } else if view.expired {
        "已过期，维持暂停".to_owned()
    } else if view.active {
        format!("活跃（至 {}）", time(view.end_ms))
    } else {
        format!("计划窗口外，维持暂停，下次 {}", time(view.next_ms))
    };
    format!(
        "{}，时长 {}   {state}{}",
        view.trigger,
        duration(view.duration_ms),
        if view.overridden {
            "，修改未写回"
        } else {
            ""
        }
    )
}

/// `resguard cleanup` 的结果。
pub fn cleanup_text(view: &CleanupView) -> String {
    if view.samples_1m == 0 && view.events == 0 {
        return format!("没有可清理的数据（保留 {} 天）", view.older_than_days);
    }
    format!(
        "已清理：删除 {} 个 1 分钟聚合点、{} 条事件（保留 {} 天）",
        view.samples_1m, view.events, view.older_than_days
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use resguard_api::proto::{ControlView, MemoryView, TargetBounds};
    use resguard_core::model::Snapshot;

    /// 一个样例状态：什么都在正常范围内。
    fn status() -> StatusResponse {
        StatusResponse {
            ts: 1_765_778_400_000,
            snapshot: Some(Snapshot {
                ts: 1_765_778_400_000,
                cpu_total: 31.2,
                cpu_iowait: 0.0,
                cpu_cores: vec![30.0; 4],
                mem_total: 8 << 30,
                mem_used: 2 << 30,
                mem_available: 6 << 30,
                swap_total: 0,
                swap_used: 0,
                loadavg1: 1.2,
                loadavg5: 1.1,
                loadavg15: 1.0,
                load_worker: 21.0,
                load_holder: 0.5,
            }),
            control: ControlView {
                enabled: true,
                target_cpu: 30.0,
                max_target_cpu: 90.0,
                deadband: 5.0,
                max_workers: 4,
                zone: "inside".into(),
                d: 1.5,
                workers: 2,
                worker_pids: vec![11, 12],
                saturated: false,
                worker_gain: 25.0,
                suspended: false,
                overridden: false,
                target_bounds: Some(TargetBounds { low: 6, high: 90 }),
            },
            memory: MemoryView {
                enabled: true,
                target_percent: 40.0,
                deadband_percent: 3.0,
                safety_floor_percent: 12.0,
                phase: "normal".into(),
                held_bytes: 1 << 30,
                held_target_bytes: 1 << 30,
                holder_alive: true,
                holder_pid: Some(13),
                suspended: false,
                overridden: false,
                target_bounds: Some(TargetBounds { low: 1, high: 80 }),
            },
            paused: false,
            fail_streak: 0,
            store_degraded: false,
            http: HttpView {
                enabled: true,
                listen: "127.0.0.1:7788".into(),
                listening: true,
                overridden: false,
            },
            schedule: None,
            uptime_ms: 185_000,
            platform: Default::default(),
        }
    }

    /// 除第一行以外的正文。第一行是本地时间，跟着机器的时区走，单独验。
    fn body(text: &str) -> String {
        text.lines().skip(1).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn schedule_text_shows_window_state_and_unsaved_changes() {
        use resguard_api::proto::ScheduleView;
        let view = ScheduleView {
            enabled: true,
            trigger: "every 2h".into(),
            duration_ms: 900_000,
            next_ms: Some(1_765_778_400_000),
            ..Default::default()
        };
        let text = status_text(&StatusResponse {
            schedule: Some(view.clone()),
            ..status()
        });
        assert!(text.contains("计划"));
        assert!(text.contains("every 2h"));
        assert!(text.contains(&timefmt::local(view.next_ms.unwrap())));
        assert!(schedule_text(&view).contains("计划窗口外"));
        assert!(schedule_text(&ScheduleView {
            active: true,
            end_ms: view.next_ms,
            ..view.clone()
        })
        .contains("活跃（至"));
        assert!(schedule_text(&ScheduleView {
            expired: true,
            ..view.clone()
        })
        .contains("已过期"));
        assert!(schedule_text(&ScheduleView {
            enabled: false,
            overridden: true,
            ..view
        })
        .contains("已停用，修改未写回"));
    }

    #[test]
    fn status_text_reports_cpu_load_memory_and_service() {
        let text = status_text(&status());
        assert!(text.starts_with("采样时间  20"), "{text}");
        assert_eq!(
            body(&text),
            [
                "CPU       目标 30.0% ±5.0%   当前 31.2%   死区内   worker 2/4   预算 1.50   修改未写回：否",
                "负载      ResGuard 自身 21.5%（worker 21.0%，holder 0.5%）   外部 9.7%",
                "内存      目标 40.0% ±3.0%   当前 25.0%（2.0 GiB / 8.0 GiB，可用 6.0 GiB）   持有 1.0 GiB   阶段：正常   安全底线 12.0%",
                "服务      存储 正常   HTTP 开 127.0.0.1:7788（监听中）   连续采样失败 0   已运行 3 分 05 秒",
            ]
            .join("\n")
        );
    }

    #[test]
    fn a_daemon_without_a_sample_says_so_and_skips_the_numbers() {
        let text = status_text(&StatusResponse {
            snapshot: None,
            ..status()
        });
        assert!(text.starts_with("采样时间  暂无采样"), "{text}");
        assert!(!text.contains("当前"), "{text}");
        assert!(!text.contains("负载"), "{text}");
    }

    #[test]
    fn abnormal_states_are_spelled_out() {
        let text = status_text(&StatusResponse {
            control: ControlView {
                enabled: false,
                zone: "warmup".into(),
                saturated: true,
                suspended: true,
                overridden: true,
                ..status().control
            },
            memory: MemoryView {
                enabled: false,
                ..status().memory
            },
            paused: true,
            fail_streak: 10,
            store_degraded: true,
            http: HttpView {
                listening: false,
                overridden: true,
                ..status().http
            },
            ..status()
        });
        for fragment in [
            "控制已关闭",
            "预热中",
            "饱和：是",
            "崩溃风暴暂停中",
            "修改未写回：是",
            "维持已关闭",
            "存储 降级中",
            "（没在监听：端口被占用？），修改未写回",
            "控制已暂停：采样连续失败 10 次",
        ] {
            assert!(text.contains(fragment), "缺「{fragment}」：\n{text}");
        }
    }

    #[test]
    fn a_holder_whose_residency_differs_from_the_command_shows_both() {
        let memory = MemoryView {
            held_target_bytes: 2 << 30,
            phase: "recovering".into(),
            ..status().memory
        };
        let text = status_text(&StatusResponse { memory, ..status() });
        assert!(
            text.contains("持有 1.0 GiB（命令 2.0 GiB）   阶段：恢复中"),
            "{text}"
        );
    }

    #[test]
    fn memory_text_reports_state_and_targets() {
        let view = MemoryView {
            enabled: true,
            target_percent: 40.0,
            deadband_percent: 3.0,
            ..Default::default()
        };
        assert_eq!(memory_text(&view), "内存控制已开启：目标 40.0%，死区 3.0%");
        assert_eq!(
            memory_text(&MemoryView {
                enabled: false,
                ..view
            }),
            "内存控制已关闭"
        );
    }

    #[test]
    fn memory_target_text_reports_the_new_target() {
        let view = MemoryView {
            enabled: true,
            target_percent: 45.0,
            deadband_percent: 3.0,
            ..Default::default()
        };
        assert_eq!(memory_target_text(&view), "内存目标已改为 45.0%，死区 3.0%");
        assert_eq!(
            memory_target_text(&MemoryView {
                enabled: false,
                ..view
            }),
            "内存目标已改为 45.0%（内存控制当前关闭，开启后生效）"
        );
    }

    #[test]
    fn http_and_cleanup_have_one_line_each() {
        let on = HttpView {
            enabled: true,
            listen: "127.0.0.1:7788".into(),
            listening: true,
            overridden: false,
        };
        assert_eq!(
            http_text(&on, true),
            "HTTP 服务已开启：http://127.0.0.1:7788/"
        );
        assert_eq!(
            http_text(&on, false),
            "HTTP 服务已开启，但还没监听上（地址 127.0.0.1:7788 被占用？）。守护进程会自动重试，用 resguard status 查看状态。"
        );
        assert_eq!(
            http_text(
                &HttpView {
                    enabled: false,
                    ..on
                },
                false
            ),
            "HTTP 服务已关闭"
        );
        assert_eq!(
            cleanup_text(&CleanupView {
                older_than_days: 7,
                samples_1m: 12,
                events: 3
            }),
            "已清理：删除 12 个 1 分钟聚合点、3 条事件（保留 7 天）"
        );
        assert_eq!(
            cleanup_text(&CleanupView {
                older_than_days: 7,
                samples_1m: 0,
                events: 0
            }),
            "没有可清理的数据（保留 7 天）"
        );
    }
}
