//! Prometheus 指标端点（GET /metrics）：把 `Backend::status()` 的应答渲染成文本展示格式 0.0.4。
//! 统一 `resguard_` 前缀、全部 gauge；数据只取这一次状态与应答进程自己的构建事实，不新增采样路径。
//! 本端点只挂在 HTTP 一侧（与内嵌网页同理，见 `web::http_router`）：HTTP 关闭时监听器整体拆除，
//! 本端点随之不可达；Unix socket 上没有它。

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};

use crate::info::BuildInfo;
use crate::proto::{Backend, StatusResponse};

mod exposition;

pub use exposition::{parse_exposition, Family, Sample};

/// 展示格式版本随 Content-Type 给出；charset 显式声明，客户端不会按别的编码解释正文。
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// `GET /metrics`：取一次状态渲染成展示文本。版本取应答进程的构建事实，
/// 与 `GET /api/info` 的 `build.version` 同一个来源（`BuildInfo::current`）。
pub async fn serve(State(backend): State<Arc<dyn Backend>>) -> Response {
    let status = backend.status();
    let body = render(&status, &BuildInfo::current().version);
    let mut response = body.into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(CONTENT_TYPE));
    response
}

/// 把一份状态渲染成展示文本。`version` 进 `resguard_build_info` 的标签。
///
/// 状态没到之前省略对应的组，并在 HELP 里说明：快照类指标（CPU、负载、内存占用、自身占用）
/// 在首个成功采样之前整组省略；`resguard_schedule_enabled` 在配置里没有 `[[schedule]]` 时省略
/// （与 `/api/status` 的 `schedule` 段为 null 同一口径）。控制与内存的配置类指标、HTTP 开关、
/// 构建信息则始终输出。
pub fn render(status: &StatusResponse, version: &str) -> String {
    let mut out = String::new();
    family(
        &mut out,
        "resguard_build_info",
        "构建版本信息；值恒为 1，版本写在 version 标签里。",
    );
    sample_str(
        &mut out,
        "resguard_build_info",
        &[("version", version)],
        "1",
    );
    if let Some(snapshot) = &status.snapshot {
        family(
            &mut out,
            "resguard_cpu_total_percent",
            "整机 CPU 利用率（0–100）。首个成功采样之前本组省略。",
        );
        sample_f64(
            &mut out,
            "resguard_cpu_total_percent",
            &[],
            f64::from(snapshot.cpu_total),
        );
        family(
            &mut out,
            "resguard_cpu_core_percent",
            "各逻辑核利用率（0–100）。首个成功采样之前本组省略。",
        );
        for (index, percent) in snapshot.cpu_cores.iter().enumerate() {
            sample_f64(
                &mut out,
                "resguard_cpu_core_percent",
                &[("core", &index.to_string())],
                f64::from(*percent),
            );
        }
        family(
            &mut out,
            "resguard_loadavg",
            "系统平均负载（1/5/15 分钟）。首个成功采样之前本组省略。",
        );
        for (period, value) in [
            ("1", snapshot.loadavg1),
            ("5", snapshot.loadavg5),
            ("15", snapshot.loadavg15),
        ] {
            sample_f64(
                &mut out,
                "resguard_loadavg",
                &[("period", period)],
                f64::from(value),
            );
        }
        family(
            &mut out,
            "resguard_memory_used_bytes",
            "已用内存（mem_total − MemAvailable，字节）。首个成功采样之前本组省略。",
        );
        sample_u64(
            &mut out,
            "resguard_memory_used_bytes",
            &[],
            snapshot.mem_used,
        );
        family(
            &mut out,
            "resguard_memory_available_bytes",
            "可用内存（字节）。首个成功采样之前本组省略。",
        );
        sample_u64(
            &mut out,
            "resguard_memory_available_bytes",
            &[],
            snapshot.mem_available,
        );
    }
    family(
        &mut out,
        "resguard_memory_target_percent",
        "内存维持目标（占总内存的百分比）。",
    );
    sample_f64(
        &mut out,
        "resguard_memory_target_percent",
        &[],
        f64::from(status.memory.target_percent),
    );
    family(
        &mut out,
        "resguard_memory_held_bytes",
        "holder 实际驻留内存（字节）。",
    );
    sample_u64(
        &mut out,
        "resguard_memory_held_bytes",
        &[],
        status.memory.held_bytes,
    );
    if let Some(snapshot) = &status.snapshot {
        family(
            &mut out,
            "resguard_self_load_worker",
            "ResGuard 自身 CPU worker 贡献的整机百分比。首个成功采样之前本组省略。",
        );
        sample_f64(
            &mut out,
            "resguard_self_load_worker",
            &[],
            f64::from(snapshot.load_worker),
        );
        family(
            &mut out,
            "resguard_self_load_holder",
            "holder 贡献的整机百分比（不含在 self_load_worker 内）。首个成功采样之前本组省略。",
        );
        sample_f64(
            &mut out,
            "resguard_self_load_holder",
            &[],
            f64::from(snapshot.load_holder),
        );
    }
    let control = &status.control;
    family(
        &mut out,
        "resguard_control_enabled",
        "CPU 维持开关（1=开，0=关）。",
    );
    sample_str(
        &mut out,
        "resguard_control_enabled",
        &[],
        on_off(control.enabled),
    );
    family(
        &mut out,
        "resguard_control_target_cpu",
        "CPU 维持目标（%）。",
    );
    sample_f64(
        &mut out,
        "resguard_control_target_cpu",
        &[],
        f64::from(control.target_cpu),
    );
    family(&mut out, "resguard_control_workers", "运行中的 worker 数。");
    sample_u64(
        &mut out,
        "resguard_control_workers",
        &[],
        u64::from(control.workers),
    );
    family(
        &mut out,
        "resguard_control_worker_gain",
        "一个满负荷 worker 贡献的整机百分比（在线估计）。",
    );
    sample_f64(
        &mut out,
        "resguard_control_worker_gain",
        &[],
        f64::from(control.worker_gain),
    );
    family(&mut out, "resguard_control_deadband", "CPU 死区（%）。");
    sample_f64(
        &mut out,
        "resguard_control_deadband",
        &[],
        f64::from(control.deadband),
    );
    if let Some(schedule) = &status.schedule {
        family(
            &mut out,
            "resguard_schedule_enabled",
            "运行计划总开关（1=开，0=关）。配置里没有 [[schedule]] 时本组省略。",
        );
        sample_str(
            &mut out,
            "resguard_schedule_enabled",
            &[],
            on_off(schedule.enabled),
        );
    }
    family(
        &mut out,
        "resguard_http_enabled",
        "HTTP 面板开关（1=开，0=关）。HTTP 关闭时监听器整体拆除，本端点随之不可达。",
    );
    sample_str(
        &mut out,
        "resguard_http_enabled",
        &[],
        on_off(status.http.enabled),
    );
    out
}

/// 输出一组的头两行：HELP 与 TYPE（本端点全部是 gauge）。
fn family(out: &mut String, name: &str, help: &str) {
    out.push_str("# HELP ");
    out.push_str(name);
    out.push(' ');
    out.push_str(help);
    out.push_str("\n# TYPE ");
    out.push_str(name);
    out.push_str(" gauge\n");
}

/// 输出一行样本：名字、标签与已格式化的值。
fn sample_str(out: &mut String, name: &str, labels: &[(&str, &str)], value: &str) {
    out.push_str(name);
    if !labels.is_empty() {
        out.push('{');
        for (index, (key, value)) in labels.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str(key);
            out.push_str("=\"");
            escape_into(out, value);
            out.push('"');
        }
        out.push('}');
    }
    out.push(' ');
    out.push_str(value);
    out.push('\n');
}

fn sample_f64(out: &mut String, name: &str, labels: &[(&str, &str)], value: f64) {
    sample_str(out, name, labels, &number(value));
}

fn sample_u64(out: &mut String, name: &str, labels: &[(&str, &str)], value: u64) {
    sample_str(out, name, labels, &value.to_string());
}

/// 标签值里只有三个字符要转义：反斜杠、双引号、换行。
fn escape_into(out: &mut String, value: &str) {
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
}

/// 浮点值 → 展示格式的拼法：有限值按十进制原样，三个特殊值写 NaN / +Inf / -Inf。
fn number(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_owned()
    } else if value.is_infinite() {
        if value > 0.0 { "+Inf" } else { "-Inf" }.to_owned()
    } else {
        format!("{value}")
    }
}

fn on_off(flag: bool) -> &'static str {
    if flag {
        "1"
    } else {
        "0"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use resguard_core::model::Snapshot;

    use crate::proto::{ControlView, HttpView, MemoryView, ScheduleView, StatusResponse};
    use crate::testsupport;

    /// 全字段齐备的状态夹具：数值都挑了 f32 能精确表示的，golden 文本不用对浮点尾数。
    fn fixture() -> StatusResponse {
        StatusResponse {
            ts: 1_000,
            snapshot: Some(Snapshot {
                ts: 1_000,
                cpu_total: 30.5,
                cpu_iowait: 0.0,
                cpu_cores: vec![10.25, 30.5, 50.75, 70.0],
                mem_total: 8 << 30,
                mem_used: 2 << 30,
                mem_available: 6 << 30,
                swap_total: 0,
                swap_used: 0,
                loadavg1: 0.5,
                loadavg5: 0.4375,
                loadavg15: 0.3125,
                load_worker: 20.5,
                load_holder: 0.25,
            }),
            control: ControlView {
                enabled: true,
                target_cpu: 30.0,
                deadband: 5.0,
                workers: 2,
                worker_gain: 25.0,
                ..Default::default()
            },
            memory: MemoryView {
                target_percent: 40.0,
                held_bytes: 1 << 30,
                ..Default::default()
            },
            http: HttpView {
                enabled: true,
                ..Default::default()
            },
            schedule: Some(ScheduleView {
                enabled: true,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn family_of<'a>(families: &'a [Family], name: &str) -> &'a Family {
        families
            .iter()
            .find(|family| family.name == name)
            .unwrap_or_else(|| panic!("缺组 {name}"))
    }

    fn single(families: &[Family], name: &str) -> f64 {
        let family = family_of(families, name);
        assert_eq!(family.samples.len(), 1, "{name} 应只有一个样本");
        family.samples[0].value
    }

    #[test]
    fn the_full_rendering_is_the_expected_text() {
        let text = render(&fixture(), "0.3.0");
        let expected = "# HELP resguard_build_info 构建版本信息；值恒为 1，版本写在 version 标签里。\n\
                        # TYPE resguard_build_info gauge\n\
                        resguard_build_info{version=\"0.3.0\"} 1\n\
                        # HELP resguard_cpu_total_percent 整机 CPU 利用率（0–100）。首个成功采样之前本组省略。\n\
                        # TYPE resguard_cpu_total_percent gauge\n\
                        resguard_cpu_total_percent 30.5\n\
                        # HELP resguard_cpu_core_percent 各逻辑核利用率（0–100）。首个成功采样之前本组省略。\n\
                        # TYPE resguard_cpu_core_percent gauge\n\
                        resguard_cpu_core_percent{core=\"0\"} 10.25\n\
                        resguard_cpu_core_percent{core=\"1\"} 30.5\n\
                        resguard_cpu_core_percent{core=\"2\"} 50.75\n\
                        resguard_cpu_core_percent{core=\"3\"} 70\n\
                        # HELP resguard_loadavg 系统平均负载（1/5/15 分钟）。首个成功采样之前本组省略。\n\
                        # TYPE resguard_loadavg gauge\n\
                        resguard_loadavg{period=\"1\"} 0.5\n\
                        resguard_loadavg{period=\"5\"} 0.4375\n\
                        resguard_loadavg{period=\"15\"} 0.3125\n\
                        # HELP resguard_memory_used_bytes 已用内存（mem_total − MemAvailable，字节）。首个成功采样之前本组省略。\n\
                        # TYPE resguard_memory_used_bytes gauge\n\
                        resguard_memory_used_bytes 2147483648\n\
                        # HELP resguard_memory_available_bytes 可用内存（字节）。首个成功采样之前本组省略。\n\
                        # TYPE resguard_memory_available_bytes gauge\n\
                        resguard_memory_available_bytes 6442450944\n\
                        # HELP resguard_memory_target_percent 内存维持目标（占总内存的百分比）。\n\
                        # TYPE resguard_memory_target_percent gauge\n\
                        resguard_memory_target_percent 40\n\
                        # HELP resguard_memory_held_bytes holder 实际驻留内存（字节）。\n\
                        # TYPE resguard_memory_held_bytes gauge\n\
                        resguard_memory_held_bytes 1073741824\n\
                        # HELP resguard_self_load_worker ResGuard 自身 CPU worker 贡献的整机百分比。首个成功采样之前本组省略。\n\
                        # TYPE resguard_self_load_worker gauge\n\
                        resguard_self_load_worker 20.5\n\
                        # HELP resguard_self_load_holder holder 贡献的整机百分比（不含在 self_load_worker 内）。首个成功采样之前本组省略。\n\
                        # TYPE resguard_self_load_holder gauge\n\
                        resguard_self_load_holder 0.25\n\
                        # HELP resguard_control_enabled CPU 维持开关（1=开，0=关）。\n\
                        # TYPE resguard_control_enabled gauge\n\
                        resguard_control_enabled 1\n\
                        # HELP resguard_control_target_cpu CPU 维持目标（%）。\n\
                        # TYPE resguard_control_target_cpu gauge\n\
                        resguard_control_target_cpu 30\n\
                        # HELP resguard_control_workers 运行中的 worker 数。\n\
                        # TYPE resguard_control_workers gauge\n\
                        resguard_control_workers 2\n\
                        # HELP resguard_control_worker_gain 一个满负荷 worker 贡献的整机百分比（在线估计）。\n\
                        # TYPE resguard_control_worker_gain gauge\n\
                        resguard_control_worker_gain 25\n\
                        # HELP resguard_control_deadband CPU 死区（%）。\n\
                        # TYPE resguard_control_deadband gauge\n\
                        resguard_control_deadband 5\n\
                        # HELP resguard_schedule_enabled 运行计划总开关（1=开，0=关）。配置里没有 [[schedule]] 时本组省略。\n\
                        # TYPE resguard_schedule_enabled gauge\n\
                        resguard_schedule_enabled 1\n\
                        # HELP resguard_http_enabled HTTP 面板开关（1=开，0=关）。HTTP 关闭时监听器整体拆除，本端点随之不可达。\n\
                        # TYPE resguard_http_enabled gauge\n\
                        resguard_http_enabled 1\n";
        assert_eq!(text, expected);
    }

    #[test]
    fn the_full_rendering_passes_the_strict_parser() {
        let text = render(&fixture(), "0.3.0");
        let families = parse_exposition(&text).unwrap();
        // 每一组都解析了出来：HELP 原文非空、名字都带前缀、都有样本
        assert!(families.len() >= 17, "组数太少：{}", families.len());
        for family in &families {
            assert!(family.name.starts_with("resguard_"), "{}", family.name);
            assert!(!family.help.is_empty(), "{}", family.name);
            assert!(!family.samples.is_empty(), "{}", family.name);
        }
        assert_eq!(single(&families, "resguard_cpu_total_percent"), 30.5);
        assert_eq!(
            single(&families, "resguard_memory_used_bytes"),
            f64::from(2u32 << 30)
        );
        assert_eq!(single(&families, "resguard_build_info"), 1.0);
    }

    #[test]
    fn cpu_values_stay_in_range_and_cores_match_the_snapshot() {
        let families = parse_exposition(&render(&fixture(), "0.3.0")).unwrap();
        assert!(
            (0.0..=100.0).contains(&single(&families, "resguard_cpu_total_percent")),
            "整机 CPU 超出值域"
        );
        let cores = family_of(&families, "resguard_cpu_core_percent");
        assert_eq!(cores.samples.len(), 4);
        for (index, sample) in cores.samples.iter().enumerate() {
            assert_eq!(sample.labels, vec![("core".to_owned(), index.to_string())]);
            assert!((0.0..=100.0).contains(&sample.value), "{}", sample.value);
        }
        // 三个期间都在，标签值就是字面数字
        let loadavg = family_of(&families, "resguard_loadavg");
        let periods: Vec<&str> = loadavg
            .samples
            .iter()
            .map(|sample| sample.labels[0].1.as_str())
            .collect();
        assert_eq!(periods, ["1", "5", "15"]);
    }

    #[test]
    fn before_the_first_sample_the_snapshot_metrics_are_omitted() {
        let status = StatusResponse {
            snapshot: None,
            ..fixture()
        };
        let families = parse_exposition(&render(&status, "0.3.0")).unwrap();
        for name in [
            "resguard_cpu_total_percent",
            "resguard_cpu_core_percent",
            "resguard_loadavg",
            "resguard_memory_used_bytes",
            "resguard_memory_available_bytes",
            "resguard_self_load_worker",
            "resguard_self_load_holder",
        ] {
            assert!(
                families.iter().all(|family| family.name != name),
                "{name} 在没有快照时不该出现"
            );
        }
        // 配置类指标与构建信息还在
        for name in [
            "resguard_control_target_cpu",
            "resguard_memory_target_percent",
            "resguard_memory_held_bytes",
            "resguard_http_enabled",
            "resguard_build_info",
        ] {
            family_of(&families, name);
        }
    }

    #[test]
    fn without_a_schedule_the_switch_is_omitted_and_a_disabled_one_is_zero() {
        let no_schedule = StatusResponse {
            schedule: None,
            ..fixture()
        };
        let families = parse_exposition(&render(&no_schedule, "0.3.0")).unwrap();
        assert!(families
            .iter()
            .all(|family| family.name != "resguard_schedule_enabled"));
        let mut disabled = fixture();
        disabled.schedule = Some(ScheduleView {
            enabled: false,
            ..Default::default()
        });
        let families = parse_exposition(&render(&disabled, "0.3.0")).unwrap();
        assert_eq!(single(&families, "resguard_schedule_enabled"), 0.0);
        // 开关类的另一个：控制关了就是 0
        let mut control_off = fixture();
        control_off.control.enabled = false;
        let families = parse_exposition(&render(&control_off, "0.3.0")).unwrap();
        assert_eq!(single(&families, "resguard_control_enabled"), 0.0);
    }

    #[test]
    fn the_version_label_escapes_and_round_trips() {
        let awkward = "a\"b\\c\nd";
        let families = parse_exposition(&render(&fixture(), awkward)).unwrap();
        let build = family_of(&families, "resguard_build_info");
        assert_eq!(build.samples[0].labels[0].1, awkward);
        let text = render(&fixture(), awkward);
        assert!(
            text.contains("resguard_build_info{version=\"a\\\"b\\\\c\\nd\"} 1"),
            "{text}"
        );
    }

    #[test]
    fn numbers_follow_the_exposition_spelling() {
        assert_eq!(number(30.0), "30");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(f64::NAN), "NaN");
        assert_eq!(number(f64::INFINITY), "+Inf");
        assert_eq!(number(f64::NEG_INFINITY), "-Inf");
        // 特殊值也过得了严格解析器
        let mut status = fixture();
        let plain = status.snapshot.take().unwrap();
        status.snapshot = Some(Snapshot {
            cpu_total: f32::NAN,
            loadavg1: f32::INFINITY,
            ..plain
        });
        let families = parse_exposition(&render(&status, "0.3.0")).unwrap();
        assert!(single(&families, "resguard_cpu_total_percent").is_nan());
        let loadavg = family_of(&families, "resguard_loadavg");
        let one = loadavg
            .samples
            .iter()
            .find(|sample| sample.labels[0].1 == "1")
            .unwrap();
        assert_eq!(one.value, f64::INFINITY);
    }

    // —— 路由 ——

    #[test]
    fn the_endpoint_serves_the_exact_content_type_over_http() {
        let response = testsupport::call(
            crate::web::http_router(testsupport::fixed_backend(fixture())),
            "GET",
            "/metrics",
            None,
        );
        assert_eq!(response.status, 200);
        assert_eq!(response.header("content-type"), Some(CONTENT_TYPE));
        let text = String::from_utf8(response.body).unwrap();
        let families = parse_exposition(&text).unwrap();
        assert_eq!(
            family_of(&families, "resguard_build_info").samples[0].labels[0].1,
            env!("CARGO_PKG_VERSION"),
            "版本来自应答进程的构建事实"
        );
    }

    #[test]
    fn other_methods_are_refused_and_the_socket_side_has_no_metrics() {
        let router = crate::web::http_router(testsupport::fixed_backend(fixture()));
        for method in ["POST", "PUT", "DELETE", "PATCH"] {
            let response = testsupport::call(router.clone(), method, "/metrics", None);
            assert_eq!(response.status, 405, "{method}");
        }
        // Unix socket 那一侧共用 api_router：/metrics 不在上面
        let response = testsupport::call(
            crate::router::api_router(testsupport::fixed_backend(fixture())),
            "GET",
            "/metrics",
            None,
        );
        assert_eq!(response.status, 404);
    }

    #[test]
    fn head_is_served_like_get() {
        let response = testsupport::call(
            crate::web::http_router(testsupport::fixed_backend(fixture())),
            "HEAD",
            "/metrics",
            None,
        );
        assert_eq!(response.status, 200);
        assert!(response.body.is_empty());
        assert_eq!(response.header("content-type"), Some(CONTENT_TYPE));
    }
}
