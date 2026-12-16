# ResGuard Phase 1 实现计划 · 子计划 4：客户端（CLI、TUI、网页）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 交付 README「命令」一节里除守护进程以外的全部命令，以及规格 §5 的两块面板：终端面板与内嵌网页。

**Architecture:** 范围、提议与任务索引见[实现计划总览](2026-12-15-resguard-implementation.md)。前置：[子计划 1](2026-12-15-resguard-implementation-1-core.md)、[子计划 2](2026-12-15-resguard-implementation-2-load-store.md)、[子计划 3](2026-12-15-resguard-implementation-3-daemon-api.md) 已完成。面板都是纯客户端（架构说明 §1）：经 Unix socket 走子计划 3 的 `Client`，守护进程不知道有没有人在看。TUI 分四层——数据模型、画面、终端、事件循环：前两层不碰 IO，事件循环经 `Console` trait 可以用脚本驱动。网页是无构建链的静态文件，数据逻辑是只做计算的 ES module，用 Node 自带的测试器测。设计依据：[架构说明](../../architecture.md) §1、§6，[设计规格](../specs/2026-12-14-resguard-design.md) §5.3、§5.4，[README](../../../README.md)「命令」一节。

**Tech Stack:** Rust stable、clap 4、ratatui 0.29、crossterm 0.28、rust-embed 8、`mime_guess` 2；网页是原生 ES modules 加 vendored 的 uPlot 1.6.32，测试用 Node 20 及以上自带的 `node --test`（只为跑测试，不是构建链）。

---

## 执行约定

与子计划 1 相同：每个任务按五步一组推进（写失败测试 → 确认失败 → 最小实现 → 确认通过 → 提交），任务大就再来一组；不改测试凑通过；类型与函数名是后续子计划的接口，不要改名；提交前 `cargo fmt`，提交信息 `<type>: <描述>`，不加署名行。**验证到什么程度，两半不一样**：Rust 代码未经编译验证，以测试为准；网页的 JavaScript 跑过——29 个测试是从计划文本里原样抽出来跑的，五个时区下全绿，页面也在浏览器里对着假接口打开看过（见[实现计划总览](2026-12-15-resguard-implementation.md) §1）。本子计划另有七点：

- **对外的行为靠 `resguard` 二进制的集成测试兜底**：拉起真正的守护进程（Task 33 的 `tests/support`），经 Unix socket 与 HTTP 和它对话。
- **测试里不开默认端口**。要开 HTTP 的测试用 `support::free_address()` 让内核挑一个空闲端口：开发机的 7788 上可能正跑着真的守护进程。
- **TUI 的四层各管一段**。`model`（按值进、按值出的数据模型）与 `view`（只往 `Frame` 上画）用单元测试测，画面用 ratatui 的 `TestBackend`；`console` 是 trait，事件循环的测试用照脚本出键的假终端加一个假的守护进程。Linux 的 `libc` 没有 `openpty`，所以**不造假终端做端到端测试**：真终端上的效果靠 Task 38 完成标准里的人工检查。
- **测试夹具只写关心的字段**。API 的应答类型与 `Snapshot` 都派生了 `Default`（子计划 3 Task 22、子计划 1 Task 3）：`StatusResponse { control: ControlView { target_cpu: 30.0, ..Default::default() }, ..Default::default() }`。
- **网页的 `.mjs` 文件里，只做计算的函数必须能在 Node 里单独跑**（不碰 `window`、`document`），测试只测这些。碰 DOM 的代码（`chart.mjs`、`cores.mjs`、`view.mjs` 的 `render*`、`app.mjs`）不在 Node 里测：能单独算的部分先抽成纯函数测掉，剩下的由 Task 42 的页面接线测试（核对 `index.html` 里的 `id` 与页面引用的路径）、Task 43 的集成测试和人工检查兜底。`document.createElement` 只在 `dom.mjs` 里出现。测试命令一律写全文件路径：`node --test web/test/model.test.mjs`（不同版本的 Node 对「给目录」的处理不一样）。
- **图表配色是算过的**（两块面板同一组值）：序列色 `#338ced`（整机 CPU）与 `#e76624`（ResGuard 自身），在白底 `#ffffff`、黑底 `#000000` 与暗色底 `#191919` 上通过色盲区分度与对比度检查；网页亮色主题用 `#257de0` 与 `#f47230`，其中 `#f47230` 对白底对比度不足 3:1，**必须配表格视图与可见的图例文字**（两样都有）。规矩只有一条要记：**颜色只给线条，不给文字**——标题、图例、数值一律用正文色，靠旁边的色块或线段表明归属。
- **网页资源不手改**。`web/vendor/` 下的三个文件从 uPlot 1.6.32 的发布包原样复制，校验值写在 Task 40 里。

## Task 35：CLI 子命令——`status`、`http`、`cleanup`

**Files:**
- Create: `crates/resguard/src/fmt.rs`、`crates/resguard/src/commands/mod.rs`、`crates/resguard/src/commands/text.rs`、`crates/resguard/tests/commands.rs`
- Modify: `crates/resguard/src/lib.rs`（加 `pub mod fmt;`、`pub mod commands;`）
- Modify: `crates/resguard/src/cli.rs`（加三个子命令与 `Switch`）、`crates/resguard/src/main.rs`（分派三个新子命令）
- Modify: `crates/resguard/tests/cli.rs`（加一个帮助输出的测试）、`crates/resguard/tests/support/mod.rs`（`start_with_http`、`free_address`、带响应头的 HTTP 请求）

> README「命令」一节里的三个客户端命令。每个都只做一件事：连上 Unix socket、发一个请求、把应答打成一行或几行文字。校验交给守护进程——越界的值由它回 400，命令把原因原样带出来，退出码 1。文字怎么排在 `commands/text.rs`，是纯函数。
>
> `resguard http on` 有个细节：开关拨过去之后，守护进程要稍后才真的绑上端口（Task 32 的启停循环）。命令等到监听状态跟上再返回——调用方紧接着去开浏览器、或者去占这个端口时，看到的已经是结果。

本任务两轮，十个步骤：先做纯函数（文字怎么排），再接命令行。

- [ ] **Step 1：写失败测试（纯函数）**

`crates/resguard/src/lib.rs` 加 `pub mod fmt;`、`pub mod commands;`。

`fmt.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_pick_the_largest_unit_that_fits() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.0 KiB");
        assert_eq!(bytes(1_536), "1.5 KiB");
        assert_eq!(bytes(3 * (1 << 20)), "3.0 MiB");
        assert_eq!(bytes((1 << 30) + 512 * (1 << 20)), "1.5 GiB");
        assert_eq!(bytes(1 << 40), "1.0 TiB");
    }

    #[test]
    fn durations_read_like_a_clock() {
        assert_eq!(duration(0), "0 秒");
        assert_eq!(duration(45_999), "45 秒");
        assert_eq!(duration(185_000), "3 分 05 秒");
        assert_eq!(duration(7_380_000), "2 小时 03 分");
        assert_eq!(duration(100_800_000), "1 天 4 小时");
    }

    #[test]
    fn a_negative_duration_is_shown_as_zero() {
        assert_eq!(duration(-5_000), "0 秒");
    }

    #[test]
    fn zones_and_phases_are_translated_and_unknowns_pass_through() {
        assert_eq!(zone_label("below"), "低于目标");
        assert_eq!(zone_label("inside"), "死区内");
        assert_eq!(zone_label("above"), "高于目标");
        assert_eq!(zone_label("warmup"), "预热中");
        assert_eq!(zone_label("sideways"), "sideways");
        assert_eq!(phase_label("normal"), "正常");
        assert_eq!(phase_label("floor-tripped"), "安全底线已触发");
        assert_eq!(phase_label("backoff"), "等待重填");
        assert_eq!(phase_label("recovering"), "恢复中");
        assert_eq!(phase_label("puzzled"), "puzzled");
    }

    #[test]
    fn a_ratio_of_nothing_is_zero() {
        assert_eq!(ratio(0, 0), 0.0);
        assert_eq!(ratio(1 << 30, 4 << 30), 25.0);
    }
}
```

`commands/mod.rs` 只写模块声明：

```rust
//! 命令行子命令（README「命令」一节）：连上守护进程、发一个请求、把结果打成文字。
//! 文字怎么排都在 `text` 里（纯函数）；这里只做连接、等待与退出码。

pub mod text;
```

`commands/text.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use resguard_api::proto::{ControlView, MemoryView};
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
            },
            paused: false,
            fail_streak: 0,
            store_degraded: false,
            http: HttpView { enabled: true, listen: "127.0.0.1:7788".into(), listening: true, overridden: false },
            uptime_ms: 185_000,
        }
    }

    /// 除第一行以外的正文。第一行是本地时间，跟着机器的时区走，单独验。
    fn body(text: &str) -> String {
        text.lines().skip(1).collect::<Vec<_>>().join("\n")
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
        let text = status_text(&StatusResponse { snapshot: None, ..status() });
        assert!(text.starts_with("采样时间  暂无采样"), "{text}");
        assert!(!text.contains("当前"), "{text}");
        assert!(!text.contains("负载"), "{text}");
    }

    #[test]
    fn abnormal_states_are_spelled_out() {
        let text = status_text(&StatusResponse {
            control: ControlView { enabled: false, zone: "warmup".into(), saturated: true, suspended: true, overridden: true, ..status().control },
            memory: MemoryView { enabled: false, ..status().memory },
            paused: true,
            fail_streak: 10,
            store_degraded: true,
            http: HttpView { listening: false, overridden: true, ..status().http },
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
        let memory = MemoryView { held_target_bytes: 2 << 30, phase: "recovering".into(), ..status().memory };
        let text = status_text(&StatusResponse { memory, ..status() });
        assert!(text.contains("持有 1.0 GiB（命令 2.0 GiB）   阶段：恢复中"), "{text}");
    }

    #[test]
    fn http_and_cleanup_have_one_line_each() {
        let on = HttpView { enabled: true, listen: "127.0.0.1:7788".into(), listening: true, overridden: false };
        assert_eq!(http_text(&on, true), "HTTP 服务已开启：http://127.0.0.1:7788/");
        assert_eq!(
            http_text(&on, false),
            "HTTP 服务已开启，但还没监听上（地址 127.0.0.1:7788 被占用？）。守护进程会自动重试，用 resguard status 查看状态。"
        );
        assert_eq!(http_text(&HttpView { enabled: false, ..on }, false), "HTTP 服务已关闭");
        assert_eq!(cleanup_text(&CleanupView { older_than_days: 7, samples_1m: 12, events: 3 }), "已清理：删除 12 个 1 分钟聚合点、3 条事件（保留 7 天）");
        assert_eq!(cleanup_text(&CleanupView { older_than_days: 7, samples_1m: 0, events: 0 }), "没有可清理的数据（保留 7 天）");
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard -- fmt commands`

> 勘误（2026-12-16，总览 E-62）：cargo test 只收一个过滤词（同 E-38），`fmt commands` 要放在 `--` 之后一起传给测试二进制。

预期：构建失败，`fmt.rs` 与 `text.rs` 的测试里 `cannot find function bytes`（`duration`、`status_text` 等同样找不到）。

- [ ] **Step 3：最小实现**

`fmt.rs` 在测试模块上方写入：

```rust
//! 数值的显示格式：命令行与 TUI 共用。网页有一份同约定的实现（`web/model.mjs`）。

/// 字节数 → `B` / `KiB` / `MiB` / `GiB` / `TiB`，保留一位小数；不足 1 KiB 时是整数字节。
pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut scaled = value as f64;
    let mut unit = 0;
    while scaled >= 1024.0 && unit < UNITS.len() - 1 {
        scaled /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{value} B") } else { format!("{scaled:.1} {}", UNITS[unit]) }
}

/// 毫秒时长 → 人读的形式：`45 秒`、`3 分 05 秒`、`2 小时 03 分`、`1 天 4 小时`。负数按 0 算。
pub fn duration(ms: i64) -> String {
    let secs = ms.max(0) / 1_000;
    let (mins, sec) = (secs / 60, secs % 60);
    let (hours, min) = (mins / 60, mins % 60);
    if secs < 60 {
        return format!("{secs} 秒");
    }
    if mins < 60 {
        return format!("{mins} 分 {sec:02} 秒");
    }
    if hours < 24 {
        return format!("{hours} 小时 {min:02} 分");
    }
    format!("{} 天 {} 小时", hours / 24, hours % 24)
}

/// 百分比，保留一位小数。
pub fn pct(value: f32) -> String {
    format!("{value:.1}")
}

/// `zone` 是英文标识，这里翻成文字。命令行与 TUI 共用；不认识的值原样给出。
pub fn zone_label(zone: &str) -> &str {
    match zone {
        "below" => "低于目标",
        "inside" => "死区内",
        "above" => "高于目标",
        "warmup" => "预热中",
        other => other,
    }
}

/// 内存维持的 `phase`，同上。
pub fn phase_label(phase: &str) -> &str {
    match phase {
        "normal" => "正常",
        "floor-tripped" => "安全底线已触发",
        "backoff" => "等待重填",
        "recovering" => "恢复中",
        other => other,
    }
}

/// `part` 占 `whole` 的百分比；`whole` 为 0（还没采到）时按 0 算。
pub fn ratio(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        return 0.0;
    }
    part as f32 / whole as f32 * 100.0
}
```

`commands/text.rs` 在测试模块上方写入：

```rust
//! 命令行输出（README「命令」一节）：把 API 的应答变成给人看的几行字。纯函数，不碰 IO。

use resguard_api::proto::{CleanupView, HttpView, StatusResponse};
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
    lines.join("\n")
}

fn sampled(status: &StatusResponse) -> String {
    status
        .snapshot
        .as_ref()
        .map_or_else(|| "暂无采样（守护进程刚启动，或采样一直在失败）".to_owned(), |snapshot| timefmt::local(snapshot.ts))
}

fn cpu_line(status: &StatusResponse) -> String {
    let control = &status.control;
    let mut parts = vec![format!("目标 {}% ±{}%", pct(control.target_cpu), pct(control.deadband))];
    if let Some(snapshot) = &status.snapshot {
        parts.push(format!("当前 {}%", pct(snapshot.cpu_total)));
    }
    if !control.enabled {
        parts.push("控制已关闭".to_owned());
    }
    parts.push(zone_label(&control.zone).to_owned());
    parts.push(format!("worker {}/{}", control.workers, control.max_workers));
    parts.push(format!("预算 {:.2}", control.d));
    if control.saturated {
        parts.push("饱和：是".to_owned());
    }
    if control.suspended {
        parts.push("崩溃风暴暂停中".to_owned());
    }
    parts.push(format!("修改未写回：{}", if control.overridden { "是" } else { "否" }));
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
        parts.push(format!("目标 {}% ±{}%", pct(memory.target_percent), pct(memory.deadband_percent)));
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
            parts.push(format!("持有 {}（命令 {}）", bytes(memory.held_bytes), bytes(memory.held_target_bytes)));
        }
        parts.push(format!("阶段：{}", phase_label(&memory.phase)));
        parts.push(format!("安全底线 {}%", pct(memory.safety_floor_percent)));
    }
    format!("内存      {}", parts.join("   "))
}

fn service_line(status: &StatusResponse) -> String {
    let store = if status.store_degraded { "存储 降级中（历史与事件暂不可用）" } else { "存储 正常" };
    let failures = if status.paused {
        format!("控制已暂停：采样连续失败 {} 次", status.fail_streak)
    } else {
        format!("连续采样失败 {}", status.fail_streak)
    };
    format!("服务      {store}   {}   {failures}   已运行 {}", http_state(&status.http), duration(status.uptime_ms))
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

/// `resguard cleanup` 的结果。
pub fn cleanup_text(view: &CleanupView) -> String {
    if view.samples_1m == 0 && view.events == 0 {
        return format!("没有可清理的数据（保留 {} 天）", view.older_than_days);
    }
    format!("已清理：删除 {} 个 1 分钟聚合点、{} 条事件（保留 {} 天）", view.samples_1m, view.events, view.older_than_days)
}
```

> 勘误（2026-12-16，总览 E-63）：`ControlView`、`MemoryView` 只在测试夹具里用到，顶层导入它们会在非测试构建报 unused（clippy `-D warnings` 拒收）——顶层导入去掉这两个，测试模块内自行 `use resguard_api::proto::{ControlView, MemoryView};`（修复提交 aee744f）。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard -- fmt commands`

> 勘误（2026-12-16，总览 E-62）：同上，命令补 `--`。

预期：`fmt` 为 `5 passed`，`commands::text` 为 `5 passed`。

哪个失败先看：

- `status_text_reports_*`：把实际输出与期望逐段对照（断言消息里有全文）。多半是分隔用的空格数不对——各项之间是三个空格。
- `bytes_pick_*` 的 `1.5 GiB`：`scaled` 必须用 `f64` 除；用整数除会得到 `1.0`。

- [ ] **Step 5：提交**

```bash
cargo fmt
git add crates/resguard/src
git commit -m "feat: 命令行输出的文字格式"
```

- [ ] **Step 6：写失败测试（命令行与真的守护进程）**

`crates/resguard/tests/commands.rs`：

```rust
//! README「命令」一节里的三个客户端命令，对着真的守护进程：`status`、`http`、`cleanup`。

mod support;

use std::path::Path;
use std::process::{Command, Output};

use support::{Daemon, QUIET, free_address, http_request};

/// 跑一次 `resguard <args…>`，运行时目录是 `runtime_dir`。
fn run(runtime_dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_resguard")).args(args).env("XDG_RUNTIME_DIR", runtime_dir).output().expect("启动 resguard")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// 回环地址 `listen` 上的 `/api/status`；没人监听或应答不是 200 时为 `None`。
fn status_over_http(listen: &str) -> Option<serde_json::Value> {
    let response = http_request(listen, "GET", "/api/status")?;
    (response.status == 200).then(|| serde_json::from_slice(&response.body).ok()).flatten()
}

#[test]
fn status_prints_the_state_and_json_is_machine_readable() {
    let daemon = Daemon::start(QUIET);
    let output = run(&daemon.root, &["status"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.starts_with("采样时间  20"), "{text}");
    assert!(text.contains("CPU       目标 30.0%"), "{text}");
    assert!(text.contains("控制已关闭"), "测试配置里控制是关的：{text}");
    assert!(text.contains("服务      存储 正常"), "{text}");

    let output = run(&daemon.root, &["status", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).expect("--json 输出是合法 JSON");
    assert_eq!(json["control"]["target_cpu"], 30.0);
    assert_eq!(json["control"]["enabled"], false);
    assert!(json["snapshot"]["mem_total"].as_u64().unwrap() > 0, "{json}");
    assert_eq!(json["http"]["enabled"], false);
}

#[test]
fn http_on_opens_the_port_and_off_closes_it() {
    let listen = free_address();
    let daemon = Daemon::start_with_http(QUIET, &listen);
    // 开：命令等到真的监听上才返回，顺带给出地址
    let output = run(&daemon.root, &["http", "on"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), format!("HTTP 服务已开启：http://{listen}/"));
    assert_eq!(status_over_http(&listen).unwrap()["http"]["listening"], true);
    // 关：端口随即放开。开关两次都写回了配置文件（子计划 3 Task 31）：内存与文件一致
    let output = run(&daemon.root, &["http", "off"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "HTTP 服务已关闭");
    assert!(status_over_http(&listen).is_none(), "关了之后不该还有人监听");
    let status = daemon.status().unwrap();
    assert_eq!((status.http.enabled, status.http.overridden), (false, false), "开关写回了配置文件：内存与文件一致");
    let text = std::fs::read_to_string(&daemon.config_path).unwrap();
    assert!(text.contains("http_enabled = false") && text.contains(&format!("http_listen = \"{listen}\"")), "写回只换了开关，监听地址那一行原样保留：{text}");
}

#[test]
fn http_on_an_occupied_port_is_reported_as_not_listening() {
    // 先把这个地址占住
    let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let listen = squatter.local_addr().unwrap().to_string();
    let daemon = Daemon::start_with_http(QUIET, &listen);
    let output = run(&daemon.root, &["http", "on"]);
    assert_eq!(output.status.code(), Some(1), "没监听上算失败：{}", stdout(&output));
    assert!(stderr(&output).contains("还没监听上"), "{}", stderr(&output));
    // 开关本身拨过去了，也写回了配置文件：面板上看得出「开着，但没在监听」
    let status = daemon.wait_for(|status| status.http.enabled, "开关已打开");
    assert_eq!((status.http.listening, status.http.overridden), (false, false));
}

#[test]
fn cleanup_deletes_by_retention_and_rejects_a_bad_age() {
    let daemon = Daemon::start(QUIET);
    // 刚起的库：没有可清理的东西。不带参数时用配置里的保留期（默认 7 天）
    let output = run(&daemon.root, &["cleanup"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "没有可清理的数据（保留 7 天）");
    let output = run(&daemon.root, &["cleanup", "--older-than", "3"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "没有可清理的数据（保留 3 天）");
    // 越界的保留期由守护进程拒绝（L9 的范围）：命令把原因原样带出来
    let output = run(&daemon.root, &["cleanup", "--older-than", "0"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stderr(&output).trim(), "resguard: older_than_days：必须在 1–3650 之间");
}

#[test]
fn without_a_daemon_every_command_fails_with_a_hint() {
    // 客户端最后还会去试 /run/resguard.sock。那上面真有实例在跑时不能拿它做「连不上」的测试
    if std::os::unix::net::UnixStream::connect("/run/resguard.sock").is_ok() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let attempts: [&[&str]; 3] = [["status"], ["http", "on"], ["cleanup"]];
    for args in attempts {
        let output = run(dir.path(), &args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(stderr(&output).contains("连不上守护进程"), "{args:?}：{}", stderr(&output));
    }
}
```

> 勘误（2026-12-16，总览 E-64）：三个数组字面量长度不一，`for args in [["status"], …]` 推不出统一的 `[&[&str]]`（E0277）——先把三次尝试绑成 `let attempts: [&[&str]; 3]`，断言不动。

`crates/resguard/tests/cli.rs` 末尾追加：

```rust
#[test]
fn help_lists_the_client_commands() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard")).arg("--help").output().expect("启动 resguard");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    for name in ["daemon", "status", "http", "cleanup"] {
        assert!(text.contains(name), "{name} 应该出现在帮助里：{text}");
    }
}
```

`crates/resguard/tests/support/mod.rs` 三处改动。

(1) 导入换成（多了 `BufReader` 与 `http1`）：

```rust
use std::io::BufReader;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use resguard::client::{Client, ClientError};
use resguard_api::http1;
use resguard_api::proto::{EventDto, StatusResponse};
```

(2) `impl Daemon` 开头的 `start` 整体换成下面三个方法（`client`、`status` 等其余方法不动）：

```rust
    /// 用 `sections` 起一个守护进程，等它拿出第一个成功采样。HTTP 关着，地址是默认值。
    pub fn start(sections: &str) -> Self {
        Self::launch(sections, "[api]\nhttp_enabled = false\n")
    }

    /// 同上，但把 HTTP 的监听地址指定成 `listen`（开关仍是关的）：要开 HTTP 的测试用它。
    /// **不要传默认的 7788**：开发机上那上面可能正跑着真的守护进程。用 `free_address()` 让内核挑端口。
    pub fn start_with_http(sections: &str, listen: &str) -> Self {
        Self::launch(sections, &format!("[api]\nhttp_enabled = false\nhttp_listen = \"{listen}\"\n"))
    }

    /// 库文件路径与 `api` 一节由这里统一给出，`sections` 接在后面。
    fn launch(sections: &str, api: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let text = format!("[store]\npath = \"{}\"\n{api}{}", dir.path().join("history.db").display(), sections);
        std::fs::write(dir.path().join("config.toml"), text).unwrap();
        let stderr = dir.path().join("stderr.log");
        let child = spawn(&dir.path().join("config.toml"), dir.path(), Stdio::from(std::fs::File::create(&stderr).unwrap()));
        let daemon = Self {
            child: RefCell::new(child),
            root: dir.path().to_path_buf(),
            config_path: dir.path().join("config.toml"),
            socket: dir.path().join("resguard.sock"),
            stderr,
            _dir: dir,
        };
        daemon.wait_for(|status| status.snapshot.is_some(), "拿出第一个成功采样");
        daemon
    }
```

> 勘误（2026-12-16，总览 E-68）：E-51 之后 `Daemon.child` 是 `RefCell<Child>`，结构体字面量要写 `child: RefCell::new(child),`（文件顶部也要 `use std::cell::RefCell;`）。

(3) 文件末尾追加：

```rust
/// 一个现在空着的回环地址：让内核挑一个端口，再放开。
pub fn free_address() -> String {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string()
}

/// 连上 HTTP 发一个不带正文的请求，读回整个应答（状态码、响应头、正文）。
/// 读超时 2 秒；连不上、超时或应答不完整都是 `None`。
pub fn http_request(listen: &str, method: &str, path: &str) -> Option<http1::Message> {
    let stream = TcpStream::connect(listen).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut stream = TcpStream::connect(listen).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    http1::write_request(&mut stream, method, path, None).ok()?;
    let mut reader = BufReader::new(stream);
    http1::read_message(&mut reader).ok()
}
```

> 勘误（2026-12-16，总览 E-67）：`BufReader` 不实现 `Write`，`write_request` 得先写到 `TcpStream`，再包 `BufReader` 读应答（同 E-30）。

- [ ] **Step 7：确认失败**

Run: `cargo test -p resguard --test commands --test cli`

预期：构建通过（脚手架的新方法都在）；`tests/commands.rs` 的 5 个与 `tests/cli.rs` 新加的 `help_lists_the_client_commands` 全部 `FAILED`：`status`、`http`、`cleanup` 还不是子命令，二进制以退出码 2 拒绝（`error: unrecognized subcommand`），与断言的退出码 0 / 1 对不上。

- [ ] **Step 8：最小实现**

`crates/resguard/src/cli.rs`：`use` 不变；`Command` 的 `derive` 之下加一个枚举，`pub enum Command` 里 `Daemon` 与 `Worker` 两个变体之间插入三个变体：

```rust
/// `resguard http on|off` 的参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Switch {
    On,
    Off,
}
```

```rust
    /// 一次性查询状态，适合脚本
    Status {
        /// 以 JSON 输出
        #[arg(long)]
        json: bool,
    },
    /// 开关 HTTP 服务
    Http {
        #[arg(value_enum)]
        state: Switch,
    },
    /// 手动清理历史数据
    Cleanup {
        /// 删除多少天之前的数据；不给则用配置里的保留期
        #[arg(long, value_name = "DAYS")]
        older_than: Option<u32>,
    },
```

`crates/resguard/src/main.rs` 整体替换为：

```rust
use std::process::ExitCode;

use clap::Parser;
use resguard::cli::{Cli, Command};
use resguard::commands;
use resguard::daemon::{launch, worker_main};

fn main() -> ExitCode {
    let xdg_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    match Cli::parse().command {
        Command::Daemon { config } => launch::daemon(config),
        Command::Worker { role, block_size, parent } => ExitCode::from(worker_main::run(role, block_size, parent) as u8),
        Command::Status { json } => commands::status(json, xdg_runtime_dir.as_deref()),
        Command::Http { state } => commands::http(state, xdg_runtime_dir.as_deref()),
        Command::Cleanup { older_than } => commands::cleanup(older_than, xdg_runtime_dir.as_deref()),
    }
}
```

`commands/mod.rs` 在 `pub mod text;` 之下追加：

```rust
use std::ffi::OsStr;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use crate::client::{Client, ClientError};
use resguard_api::proto::{CleanupBody, HttpPatch, HttpView, Patch};

use crate::cli::Switch;
use text::{cleanup_text, http_text, status_text};

/// 命令失败时的退出码。
const FAILURE: u8 = 1;
/// 拨了 HTTP 开关之后，等监听状态跟上的最长时间。
const LISTEN_WAIT: Duration = Duration::from_secs(2);
const POLL_EVERY: Duration = Duration::from_millis(100);

/// `resguard status [--json]`：`--json` 原样输出 `/api/status` 的应答，其余打成几行字。
pub fn status(json: bool, xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    report(Client::connect(xdg_runtime_dir).and_then(|client| {
        client.status().and_then(|status| {
            if json {
                serde_json::to_string_pretty(&status).map_err(|e| ClientError::Protocol(format!("状态编码失败：{e}")))
            } else {
                Ok(status_text(&status))
            }
        })
    }))
}

/// `resguard http on|off`。开了之后等它真的监听上再报告；没监听上算失败（多半是端口被占着）。
pub fn http(state: Switch, xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    let enabled = state == Switch::On;
    let result = Client::connect(xdg_runtime_dir).and_then(|client| switch_http(&client, enabled));
    match result {
        Ok((view, false)) if view.enabled => {
            eprintln!("resguard: {}", http_text(&view, false));
            ExitCode::from(FAILURE)
        }
        Ok((view, listening)) => report(Ok(http_text(&view, listening))),
        Err(error) => report(Err(error)),
    }
}

/// 拨开关，等监听状态跟上。返回生效后的视图与「是否真的在监听」。
fn switch_http(client: &Client, enabled: bool) -> Result<(HttpView, bool), ClientError> {
    let view = client.set_http(&HttpPatch { enabled: Patch::Set(Some(enabled)) })?;
    // 调用方可能紧接着去连（或去占）这个端口：等结果出来再返回
    let followed = wait_listening(client, view.enabled);
    // 元组的两项从左到右求值：先绑局部变量，`view.enabled` 借用结束后再构造 Ok
    let listening = view.enabled && followed;
    Ok((view, listening))
}

/// 反复查状态，直到 HTTP 的监听状态等于 `wanted`。超过 `LISTEN_WAIT`、或状态查不了，都当作没跟上。
fn wait_listening(client: &Client, wanted: bool) -> bool {
    let deadline = Instant::now() + LISTEN_WAIT;
    loop {
        match client.status() {
            Err(_) => return false,
            Ok(status) if status.http.listening == wanted => return true,
            Ok(_) if Instant::now() >= deadline => return false,
            Ok(_) => thread::sleep(POLL_EVERY),
        }
    }
}

/// `resguard cleanup [--older-than DAYS]`。不带参数时守护进程用配置里的保留期。
pub fn cleanup(older_than_days: Option<u32>, xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    report(
        Client::connect(xdg_runtime_dir)
            .and_then(|client| client.cleanup(&CleanupBody { older_than_days }))
            .map(|view| cleanup_text(&view)),
    )
}

/// 成功的文字打到 stdout，退出码 0；失败的打到 stderr（`resguard: 原因`），退出码 1。
fn report(result: Result<String, ClientError>) -> ExitCode {
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("resguard: {error}");
            ExitCode::from(FAILURE)
        }
    }
}
```

> 勘误（2026-12-16，总览 E-65/E-66）：库内模块要用 `crate::client::…`，`resguard::client` 只在集成测试里成立（E0433）；`switch_http` 末行元组从左到右求值，`view.enabled && followed` 会先动 `view` 再整体 move 进 `Ok`，E0382——先绑局部变量 `listening` 再返回（同 E-35）。

- [ ] **Step 9：确认通过**

Run: `cargo test -p resguard`

预期：全绿。`fmt` 为 `5 passed`，`commands::text` 为 `5 passed`，`tests/cli.rs` 为 `3 passed`，`tests/commands.rs` 为 `5 passed`；子计划 3 的测试数目不变。

哪个失败先看：

- `http_on_opens_*` 的「还没监听上」：看守护进程的 stderr 里有没有「HTTP 起不来」。有则是端口没挑对——必须用 `free_address()`，不能写死端口。
- `http_on_an_occupied_*` 的退出码是 0：`wait_listening` 没等到就返回了 `true`。查 `switch_http` 里 `followed` 的算法——`view.enabled` 为真时才算「监听上了」。
- `without_a_daemon_*` 报连上了：这台机器的 `/run/resguard.sock` 上有实例。测试开头的跳过条件没生效，先把那个实例停掉再跑。

- [ ] **Step 10：提交**

```bash
cargo fmt
git add crates/resguard
git commit -m "feat: status、http、cleanup 三个命令"
```

## Task 36：TUI 数据模型与按键

**Files:**
- Create: `crates/resguard/src/tui/mod.rs`、`crates/resguard/src/tui/model.rs`
- Modify: `crates/resguard/src/lib.rs`（加 `pub mod tui;`）

> 规格 §5.3 的面板分四层做，这是第一层：面板上有什么（状态、历史、事件、时间窗、一行提示），按键翻成什么请求。全部按值进、按值出，不碰 IO。
>
> 规矩：**按键不改界面上的数字，只发请求**。数字在守护进程的应答回来时才换（`apply_control`）。面板上显示的因此永远是守护进程认下的值，不会先跳到 31、再被 400 打回 30。

- [ ] **Step 1：写失败测试**

`crates/resguard/src/lib.rs` 加 `pub mod tui;`。

`tui/mod.rs` 只写模块声明：

```rust
//! 终端面板（规格 §5.3）。`model` 是数据与按键，`view` 把模型画到终端上，`console` 管真终端，
//! `run` 是事件循环。守护进程不知道有没有人在看：面板只是一个走 Unix socket 的客户端。

pub mod model;
```

`tui/model.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use resguard_api::proto::ErrorBody;

    const NOW_MS: i64 = 1_700_000_000_000;

    /// 守护进程说：控制开着，目标 `target_cpu`%。
    fn at(target_cpu: f32) -> Model {
        Model::new().with_status(
            StatusResponse { control: ControlView { enabled: true, target_cpu, ..Default::default() }, ..Default::default() },
            NOW_MS,
        )
    }

    fn control(model: &Model) -> &ControlView {
        &model.status.as_ref().expect("已有状态").control
    }

    #[test]
    fn keys_become_requests_and_the_numbers_wait_for_the_daemon() {
        // 启停：发的是「取反」
        let (next, request) = at(30.0).on_key(Key::Toggle, NOW_MS);
        assert_eq!(request, Some(Request::SetEnabled(false)));
        assert!(next.status.as_ref().unwrap().control.enabled, "应答回来之前，界面上的数字不动");
        // 上下键：目标每次挪 1 个百分点
        let (next, request) = at(30.0).on_key(Key::Up, NOW_MS);
        assert_eq!(request, Some(Request::SetTarget(31.0)));
        assert_eq!(control(&next).target_cpu, 30.0);
        assert_eq!(at(30.0).on_key(Key::Down, NOW_MS).1, Some(Request::SetTarget(29.0)));
    }

    #[test]
    fn the_target_stops_at_the_ends_of_its_range() {
        assert_eq!(at(99.0).on_key(Key::Up, NOW_MS).1, None, "已经在上限：没有请求可发");
        assert_eq!(at(99.0).on_key(Key::Down, NOW_MS).1, Some(Request::SetTarget(98.0)));
        assert_eq!(at(1.0).on_key(Key::Down, NOW_MS).1, None, "已经在下限");
        assert_eq!(at(1.0).on_key(Key::Up, NOW_MS).1, Some(Request::SetTarget(2.0)));
    }

    #[test]
    fn keys_before_the_first_status_only_produce_a_notice() {
        let (next, request) = Model::new().on_key(Key::Toggle, NOW_MS);
        assert_eq!(request, None);
        assert_eq!(next.notice.as_ref().unwrap().text, "还没有拿到守护进程的状态，稍等一下再按键。");
    }

    #[test]
    fn the_answer_replaces_the_control_section_and_clears_the_notice() {
        let view = ControlView { enabled: false, target_cpu: 31.0, overridden: true, ..Default::default() };
        let next = at(30.0).noted("上一句提示", NOW_MS).apply_control(view);
        assert_eq!((control(&next).enabled, control(&next).target_cpu, control(&next).overridden), (false, 31.0, true));
        assert_eq!(next.notice, None);
        // 连状态都还没拿到：应答无处可放，原样返回
        assert_eq!(Model::new().apply_control(ControlView::default()).status, None);
    }

    #[test]
    fn a_failed_request_keeps_the_data_and_explains_why() {
        let error = ClientError::Api(ErrorBody {
            code: "bad_request".into(),
            message: "必须小于 min(target_cpu, 100 − target_cpu)，实际 5".into(),
            field: "control.deadband".into(),
        });
        let next = at(30.0).on_key(Key::Up, NOW_MS).0.failed("控制请求", &error, NOW_MS);
        assert_eq!(control(&next).target_cpu, 30.0, "被拒绝的修改不留在界面上");
        assert_eq!(next.notice.as_ref().unwrap().text, "控制请求失败：control.deadband：必须小于 min(target_cpu, 100 − target_cpu)，实际 5");
        // 状态一秒来一次，提示不会被它冲掉；留满 8 秒才撤
        let still = next.clone().with_status(StatusResponse::default(), NOW_MS + 1_000);
        assert_eq!(still.notice, next.notice);
        assert_eq!(next.with_status(StatusResponse::default(), NOW_MS + NOTICE_MS).notice, None);
    }

    #[test]
    fn digits_switch_the_window_and_drop_the_old_history() {
        let with_history = at(30.0).with_history(vec![HistoryPointDto::default()]);
        let (next, request) = with_history.on_key(Key::Digit(1), NOW_MS);
        assert_eq!((next.window, next.history.len(), request), (Window::Min5, 0, Some(Request::Reload)));
        // 默认窗口是 15 分钟；已经是这个窗口时再按 `2`，什么都不发
        assert_eq!(at(30.0).window, Window::Min15);
        assert_eq!(at(30.0).on_key(Key::Digit(2), NOW_MS).1, None);
    }

    #[test]
    fn windows_match_their_keys_and_spans() {
        assert_eq!([1_u8, 2, 3, 4, 5].map(Window::from_key), [Some(Window::Min5), Some(Window::Min15), Some(Window::Hour1), Some(Window::Hour6), Some(Window::Day24)]);
        assert_eq!((Window::from_key(0), Window::from_key(6)), (None, None));
        assert_eq!(Window::ALL.map(Window::ms), [300_000, 900_000, 3_600_000, 21_600_000, 86_400_000]);
        assert_eq!(Window::ALL.map(Window::label), ["5 分钟", "15 分钟", "1 小时", "6 小时", "24 小时"]);
        // 要向守护进程取的区间：现在往前一个窗口
        assert_eq!(at(30.0).range(1_700_000_000_000), (1_699_999_100_000, 1_700_000_000_000));
    }

    #[test]
    fn quit_is_only_a_flag() {
        assert!(!at(30.0).should_quit);
        assert!(at(30.0).on_key(Key::Quit, NOW_MS).0.should_quit);
        assert!(at(30.0).quit().should_quit);
    }
}
```

> 勘误（2026-12-16，总览 E-70/E-71）：`Window::from_key` 收 `u8`，`Window::ALL.map(Window::from_key)` 类型对不上——改 `[1_u8, 2, 3, 4, 5].map(Window::from_key)`，断言内容不动；对 `bool` 用 `assert_eq!(…, true)` 会撞 clippy 的 `bool_assert_comparison`（`-D warnings` 拒收），改 `assert!(…)`。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard tui::model`

预期：构建失败，`cannot find type Model`（`Key`、`Request`、`Window` 同样找不到）。

- [ ] **Step 3：最小实现**

`tui/model.rs` 在测试模块上方写入：

```rust
//! TUI 的数据模型：面板上有什么、按了什么键、该向守护进程发什么。按值进、按值出，不碰 IO。
//! 事件循环（`run`）只认这里的类型；画面（`view`）只读这里的 `Model`。

use crate::client::ClientError;
use resguard_api::proto::{ControlView, EventDto, HistoryPointDto, StatusResponse};
use resguard_core::config::limits;

/// 时间窗：规格 §5.3 的快捷键 `1`–`5`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Window {
    Min5,
    /// 面板打开时的窗口。
    #[default]
    Min15,
    Hour1,
    Hour6,
    Day24,
}

impl Window {
    /// 顺序即快捷键的次序。
    pub const ALL: [Window; 5] = [Window::Min5, Window::Min15, Window::Hour1, Window::Hour6, Window::Day24];

    /// 数字键 `digit`（1–5）对应的时间窗；别的数字是 `None`。
    pub fn from_key(digit: u8) -> Option<Self> {
        match digit {
            1 => Some(Self::Min5),
            2 => Some(Self::Min15),
            3 => Some(Self::Hour1),
            4 => Some(Self::Hour6),
            5 => Some(Self::Day24),
            _ => None,
        }
    }

    /// 窗口跨度（毫秒）。
    pub fn ms(self) -> i64 {
        match self {
            Self::Min5 => 5 * 60_000,
            Self::Min15 => 15 * 60_000,
            Self::Hour1 => 3_600_000,
            Self::Hour6 => 6 * 3_600_000,
            Self::Day24 => 24 * 3_600_000,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Min5 => "5 分钟",
            Self::Min15 => "15 分钟",
            Self::Hour1 => "1 小时",
            Self::Hour6 => "6 小时",
            Self::Day24 => "24 小时",
        }
    }
}

/// 一次按键，已经从终端事件翻译过来（翻译在 `console`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// `s`：启动或暂停控制
    Toggle,
    /// `+` 或上方向键
    Up,
    /// `-` 或下方向键
    Down,
    /// 数字键 1–5：切换时间窗
    Digit(u8),
    Quit,
}

/// 面板要向守护进程发出的一个请求。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    SetEnabled(bool),
    SetTarget(f32),
    /// 时间窗换了，把历史重新取一遍
    Reload,
}

/// 提示在画面上留多久。状态一秒刷新一次，提示不能被下一次刷新马上冲掉——看的人还没读完。
pub const NOTICE_MS: i64 = 8_000;

/// 状态行下面的一句话：成功的确认，或失败的原因。
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    /// 显示到这个时刻（Unix 毫秒）为止。
    pub until_ms: i64,
}

/// 面板当前的样子。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub status: Option<StatusResponse>,
    pub history: Vec<HistoryPointDto>,
    /// 新的在前（守护进程就是这样给的）。
    pub events: Vec<EventDto>,
    pub window: Window,
    pub notice: Option<Notice>,
    pub should_quit: bool,
}

impl Model {
    pub fn new() -> Self {
        Self::default()
    }

    /// 换上新的状态。之前的提示过了保留期才撤，没过就留着。
    pub fn with_status(self, status: StatusResponse, now_ms: i64) -> Self {
        let notice = self.notice.filter(|notice| now_ms < notice.until_ms);
        Self { status: Some(status), notice, ..self }
    }

    pub fn with_history(self, history: Vec<HistoryPointDto>) -> Self {
        Self { history, ..self }
    }

    pub fn with_events(self, events: Vec<EventDto>) -> Self {
        Self { events, ..self }
    }

    /// 切换时间窗。旧窗口的历史不再对题，清掉等新的取回来。
    pub fn with_window(self, window: Window) -> Self {
        Self { window, history: Vec::new(), ..self }
    }

    /// 守护进程接受了控制修改：用它的应答换掉状态里的那一段，提示随即撤掉。
    pub fn apply_control(self, view: ControlView) -> Self {
        match self.status {
            Some(status) => Self { status: Some(StatusResponse { control: view, ..status }), notice: None, ..self },
            None => self,
        }
    }

    /// 在状态行下面显示一句话，留 `NOTICE_MS` 这么久。
    pub fn noted(self, message: impl Into<String>, now_ms: i64) -> Self {
        Self { notice: Some(Notice { text: message.into(), until_ms: now_ms + NOTICE_MS }), ..self }
    }

    /// 一个请求失败了：数据留着不动，把原因写到提示行上。
    pub fn failed(self, what: &str, error: &ClientError, now_ms: i64) -> Self {
        self.noted(format!("{what}失败：{error}"), now_ms)
    }

    /// 要向守护进程取的历史区间：`now_ms` 往前一个时间窗。
    pub fn range(&self, now_ms: i64) -> (i64, i64) {
        (now_ms - self.window.ms(), now_ms)
    }

    /// 处理一次按键：新的模型，加上要发给守护进程的请求（没有就是 `None`）。
    pub fn on_key(self, key: Key, now_ms: i64) -> (Self, Option<Request>) {
        match key {
            Key::Quit => (self.quit(), None),
            Key::Digit(digit) => match Window::from_key(digit) {
                // 已经在这个窗口：不重取
                Some(window) if window != self.window => (self.with_window(window), Some(Request::Reload)),
                _ => (self, None),
            },
            Key::Toggle | Key::Up | Key::Down => self.control_request(key, now_ms),
        }
    }

    pub fn quit(self) -> Self {
        Self { should_quit: true, ..self }
    }

    /// 启停与上下键：按守护进程上一次给的值算出要发的请求。界面上的数字不在这里改。
    fn control_request(self, key: Key, now_ms: i64) -> (Self, Option<Request>) {
        let Some(control) = self.status.as_ref().map(|status| &status.control) else {
            return (self.noted("还没有拿到守护进程的状态，稍等一下再按键。", now_ms), None);
        };
        let request = match key {
            Key::Toggle => Some(Request::SetEnabled(!control.enabled)),
            Key::Up => nudge(control.target_cpu, 1.0),
            Key::Down => nudge(control.target_cpu, -1.0),
            _ => None,
        };
        (self, request)
    }
}

/// 目标挪 `delta` 个百分点，夹在 `limits::TARGET_CPU` 之内；已经到边上时没有请求可发。
fn nudge(target: f32, delta: f32) -> Option<Request> {
    let nudged = (target + delta).clamp(limits::TARGET_CPU.0, limits::TARGET_CPU.1);
    (nudged != target).then_some(Request::SetTarget(nudged))
}
```

> 勘误（2026-12-16，总览 E-69）：`model.rs` 在 `resguard` 库内，`use resguard::client::…` 是库外视角（E0433）——改成 `use crate::client::ClientError;`。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard tui::model`

预期：`8 passed`。

哪个失败先看：

- `windows_match_*` 的区间：15 分钟是 `900_000` 毫秒，`range` 的起点是 `now_ms − 900_000`。
- `digits_switch_*` 报 `request` 是 `None`：`on_key` 里比较的是新旧窗口，按 `1` 时旧窗口必须是默认的 `Min15`。

- [ ] **Step 5：提交**

```bash
cargo fmt
git add crates/resguard/src
git commit -m "feat: TUI 的数据模型与按键"
```

## Task 37：TUI 画面

**Files:**
- Create: `crates/resguard/src/tui/theme.rs`、`crates/resguard/src/tui/view.rs`
- Modify: `crates/resguard/src/tui/mod.rs`（加 `pub mod theme;`、`pub mod view;`）

> 规格 §5.3 列的五块——顶部状态栏、CPU 趋势图（叠加 ResGuard 自身贡献与目标线 / 死区）、内存趋势图、各核条形图、事件列表——加一行快捷键。`draw` 只读 `Model`，往 `Frame` 上画；拿 ratatui 的 `TestBackend` 就能拿测试看画出来的字。
>
> 三件事是定了的，别改：
>
> - **高度怎么分**：固定的行（标题 1、状态 2、各核标题 1、快捷键 1）之外，剩下的高度按 3 : 2 : 1 分给 CPU 图、内存图、事件列表。用 `Constraint::Fill` 而不是 `Min` 或 `Length`——ratatui 默认的 `Flex::Legacy` 会把多出来的高度全塞给最后一个 `Min`。
> - **死区画成两条虚线**，目标是实线。图表把同一个数据集里的点依次相连，画不了虚线，所以一条虚线是「两格实、两格空」的许多小段，每段一个数据集。终端里没有半透明，画不了带子；两条边足够看出死区多宽。
> - **颜色只给线**。图例、坐标轴、数值都不上序列色（ratatui 自带的图例会把文字染成线的颜色，所以图例自己画）。参考线与刻度用中灰 `#767676`：终端的底色事先不知道，这个灰在黑底、白底、`#191919` 上对比度分别是 4.6 : 1、4.5 : 1、3.9 : 1。

- [ ] **Step 1：写失败测试**

`tui/mod.rs` 追加 `pub mod view;`。

`tui/view.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::Color;
    use ratatui::Terminal;
    use resguard_api::proto::{ControlView, EventDto, MemoryView};
    use resguard_core::model::Snapshot;

    use super::super::model::NOTICE_MS;

    const NOW_MS: i64 = 1_700_000_000_000;
    const WIDTH: u16 = 100;
    const HEIGHT: u16 = 30;

    /// 第 `i` 个历史点，在默认的 15 分钟窗口里均匀排开：CPU 从 30% 爬到 39%。
    fn point(i: i32) -> HistoryPointDto {
        HistoryPointDto {
            ts: NOW_MS - 900_000 + i64::from(i) * 90_000,
            cpu_total: 30.0 + i as f32,
            mem_used: (2u64 << 30) + i as u64 * (16 << 20),
            load_worker: 20.0,
            load_holder: 0.5,
            ..Default::default()
        }
    }

    fn model() -> Model {
        Model::new()
            .with_status(
                StatusResponse {
                    snapshot: Some(Snapshot {
                        cpu_total: 31.2,
                        cpu_cores: vec![75.0, 50.0, 0.0, 100.0],
                        mem_total: 8 << 30,
                        mem_used: 2 << 30,
                        load_worker: 21.0,
                        load_holder: 0.5,
                        ..Default::default()
                    }),
                    control: ControlView { enabled: true, target_cpu: 30.0, deadband: 5.0, workers: 2, max_workers: 4, zone: "inside".into(), d: 1.5, ..Default::default() },
                    memory: MemoryView { enabled: true, target_percent: 40.0, deadband_percent: 3.0, held_bytes: 1 << 30, ..Default::default() },
                    uptime_ms: 185_000,
                    ..Default::default()
                },
                NOW_MS,
            )
            .with_history((0..10).map(point).collect())
            .with_events(vec![
                EventDto { ts: 1_700_000_000_000, kind: "error".into(), message: "HTTP 起不来，稍后重试：端口被占用".into() },
                EventDto { ts: 1_699_999_999_000, kind: "control".into(), message: "CPU worker 数 1 → 2（D = 1.50）".into() },
                EventDto { ts: 1_699_999_998_000, kind: "warn".into(), message: "内存 holder 已退出，持有量清零".into() },
            ])
    }

    /// 把 `model` 画到一块 `width` × `height` 的测试终端上，返回画完的缓冲区。
    fn render(model: &Model, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, model, NOW_MS)).unwrap();
        terminal.backend().buffer().clone()
    }

    /// 一帧的文字：一行一个元素，去掉行尾空格。
    /// 宽字符（比如中文）在缓冲区里占两格、续格是空白：按符号宽度跳过续格，拼回原文。
    fn render_lines(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                let mut line = String::new();
                let mut x = 0;
                while x < buffer.area.width {
                    let symbol = buffer[(x, y)].symbol();
                    line.push_str(symbol);
                    x += symbol.width().max(1) as u16;
                }
                line.trim_end().to_owned()
            })
            .collect()
    }

    /// 画着盲文点（图表里的线）、前景色是 `color` 的格子：每行几个。
    fn braille_per_row(buffer: &Buffer, color: Color) -> BTreeMap<u16, usize> {
        let mut rows = BTreeMap::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let cell = &buffer[(x, y)];
                let is_line = cell.symbol().chars().any(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch));
                if is_line && cell.fg == color {
                    *rows.entry(y).or_insert(0) += 1;
                }
            }
        }
        rows
    }

    #[test]
    fn the_header_sums_up_cpu_and_memory() {
        let lines = render_lines(&render(&model(), WIDTH, HEIGHT));
        assert!(lines[0].starts_with("ResGuard   CPU 31.2%（目标 30.0%，worker 2/4）   内存 25.0%（目标 40.0%，持有 1.0 GiB）"), "{lines:?}");
        let lines = render_lines(&render(&Model::new(), WIDTH, HEIGHT));
        assert!(lines[0].contains("还没有拿到"), "{lines:?}");
    }

    #[test]
    fn the_state_line_names_the_zone_the_budget_and_the_window() {
        let lines = render_lines(&render(&model(), WIDTH, HEIGHT));
        for fragment in ["死区内", "预算 1.50", "存储 正常", "时间窗 15 分钟"] {
            assert!(lines[1].contains(fragment), "缺「{fragment}」：{:?}", lines[1]);
        }
        // 不正常的状态挨个写出来。这一行很长，所以终端给宽一点
        let flagged = StatusResponse {
            control: ControlView { enabled: false, saturated: true, ..Default::default() },
            paused: true,
            fail_streak: 10,
            store_degraded: true,
            ..Default::default()
        };
        let lines = render_lines(&render(&Model::new().with_status(flagged, NOW_MS).with_window(Window::Day24), 200, HEIGHT));
        for fragment in ["控制已关闭", "饱和", "采样连续失败 10 次", "存储 降级", "时间窗 24 小时"] {
            assert!(lines[1].contains(fragment), "缺「{fragment}」：{:?}", lines[1]);
        }
    }

    #[test]
    fn a_notice_takes_the_second_state_line() {
        let lines = render_lines(&render(&model().noted("控制请求失败：范围不对", NOW_MS), WIDTH, HEIGHT));
        assert_eq!(lines[2], "控制请求失败：范围不对");
        assert_eq!(lines(&render(&model(), WIDTH, HEIGHT))[2], "", "没有提示时这一行是空的");
        // 过了保留期的提示不再显示
        assert_eq!(lines(&render(&model().noted("过期的话", NOW_MS - NOTICE_MS), WIDTH, HEIGHT))[2], "");
    }

    #[test]
    fn charts_draw_each_series_in_its_own_color_and_the_target_as_a_line() {
        let buffer = render(&model(), WIDTH, HEIGHT);
        for color in [theme::MACHINE, theme::OWN] {
            let rows = braille_per_row(&buffer, color);
            assert!(rows.values().any(|&count| count >= 5), "没有画出 {color:?} 的线：{rows:?}");
        }
        // 目标线是一条实线，横贯整行（图例里的色块只有一个字符，不够长）
        let target = braille_per_row(&buffer, theme::SECONDARY);
        assert!(target.values().max().copied().unwrap_or(0) >= usize::from(WIDTH) / 2, "目标线太短：{target:?}");
    }

    #[test]
    fn a_dashed_line_is_segments_with_gaps_and_a_solid_line_is_one() {
        assert_eq!(Reference::solid(0, 100, 30.0).0, vec![vec![(0.0, 30.0), (100.0, 30.0)]]);
        let dashed = Reference::dotted(0, 100, 30.0, 4).0;
        assert_eq!(dashed.len(), 4);
        assert_eq!(dashed[0], vec![(0.0, 30.0), (12.5, 30.0)]);
        assert_eq!(dashed[3], vec![(75.0, 30.0), (87.5, 30.0)]);
        assert!(dashed.windows(2).all(|pair| pair[0][1].0 < pair[1][0].0), "段与段之间要空出来");
    }

    #[test]
    fn per_core_meters_show_every_core() {
        let text = render_lines(&render(&model(), WIDTH, HEIGHT)).join("\n");
        assert!(text.contains("各核 CPU（4 个）"), "{text}");
        for meter in [" 0 ██████░░  75%", " 1 ████░░░░  50%", " 2 ░░░░░░░░   0%", " 3 ████████ 100%"] {
            assert!(text.contains(meter), "缺「{meter}」：{text}");
        }
        // 核多的机器：一行 5 个、最多 4 行，只画前 20 个，并且说明画了多少
        let many = StatusResponse { snapshot: Some(Snapshot { cpu_cores: vec![10.0; 64], ..Default::default() }), ..Default::default() };
        assert_eq!((per_row(100), meter_rows(64, 100)), (5, 4));
        let text = render_lines(&render(&Model::new().with_status(many, NOW_MS), 100, 40)).join("\n");
        assert!(text.contains("各核 CPU（共 64 个，画出前 20 个）"), "{text}");
        assert!(text.contains("19 █░░░░░░░  10%"), "{text}");
    }

    #[test]
    fn events_are_newest_first_and_errors_stand_out() {
        let buffer = render(&model(), WIDTH, HEIGHT);
        let lines = render_lines(&buffer);
        let error_at = lines.iter().position(|line| line.contains("[error] HTTP 起不来")).expect("错误事件在列表里");
        let control_at = lines.iter().position(|line| line.contains("[control] CPU worker 数")).expect("控制事件在列表里");
        assert!(error_at < control_at, "新的在前：{lines:?}");
        assert!(lines[error_at].ends_with("[error] HTTP 起不来，稍后重试：端口被占用"), "{:?}", lines[error_at]);
        let errors: Vec<_> = buffer.content().iter().filter(|cell| cell.fg == theme::ERROR).collect();
        assert!(errors.len() >= 10, "出错的那一行是红的：{errors:?}");
        assert!(errors.iter().all(|cell| cell.modifier.contains(Modifier::BOLD)), "而且是粗体");
    }

    #[test]
    fn the_keys_line_is_exact() {
        let lines = render_lines(&render(&model(), WIDTH, HEIGHT));
        assert_eq!(lines[usize::from(HEIGHT) - 1], "s 启停   +/- 目标   1–5 时间窗   q 退出");
    }

    #[test]
    fn a_small_terminal_keeps_the_header_the_state_and_the_keys() {
        let lines = render_lines(&render(&model(), 80, 24));
        assert!(lines[0].starts_with("ResGuard"), "{lines:?}");
        assert!(lines[1].contains("死区内"), "{lines:?}");
        assert_eq!(lines[23], "s 启停   +/- 目标   1–5 时间窗   q 退出");
    }
}
```

> 勘误（2026-12-16，总览 E-73/E-74/E-75/E-77）：`Terminal` 没有 `into_backend()`——用 `terminal.backend().buffer().clone()`；逐行助手改名 `render_lines`，并按符号宽度跳过宽字符的续格（CJK 占两格、续格是空白，直接逐格拼会把中文切碎）；`Buffer::get(x, y)` 已弃用，用 `&buffer[(x, y)]`；测试夹具用到的 `ControlView`、`EventDto`、`MemoryView` 在测试模块内自行导入。`unicode-width = "0.2"` 加进 `resguard` 的 dev-dependencies（ratatui 的传递依赖里本来就有）。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard tui::view`

预期：构建失败：`cannot find type Model`（`draw`、`Reference`、`meter_rows` 同样找不到），以及 `could not find theme in super`（`theme.rs` 还没有）。

- [ ] **Step 3：最小实现**

`tui/mod.rs` 追加 `pub mod theme;`。

`tui/theme.rs`：

```rust
//! TUI 的颜色。序列色与网页是同一组值（子计划 4 的执行约定）。
//! 文字一律用终端的默认前景色；颜色只给图表里的线，和事件里的错误。

use ratatui::style::Color;

/// 整机 CPU。
pub const MACHINE: Color = Color::Rgb(0x33, 0x8c, 0xed);
/// ResGuard 自身的贡献。
pub const OWN: Color = Color::Rgb(0xe7, 0x66, 0x24);
/// 次要色：坐标轴与刻度、目标线、死区的两条边。
/// 黑底、白底上对比度分别是 4.6 : 1 与 4.5 : 1——终端的底色事先不知道，只能两头都顾。
pub const SECONDARY: Color = Color::Rgb(0x76, 0x76, 0x76);
/// 事件里的错误。红在黑底、白底上都看得清。
pub const ERROR: Color = Color::Red;
```

`tui/view.rs` 在测试模块上方写入：

```rust
//! TUI 的画面：把 `Model` 画到一帧上。只读模型，不做 IO。
//! 自上而下：标题行、状态两行、CPU 趋势图、内存趋势图、各核条形图、事件列表、快捷键行。
//! 图表与事件列表分掉剩下的高度，比例是 3 : 2 : 1。

use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::symbols::Marker;
use ratatui::widgets::{Axis, Block, Chart, Dataset, GraphType, Paragraph};
use ratatui::Frame;
use resguard_api::proto::{EventDto, HistoryPointDto, HttpView, StatusResponse};

use super::model::{Model, Window};
use super::theme;
use crate::fmt::{bytes, pct, ratio, zone_label};
use crate::timefmt;

/// 各核条形图里，一个核占的列数：两位序号、空格、8 格的条、空格、`100%`。
const METER_WIDTH: u16 = 17;
/// 各核条形图最多占几行：核很多的机器只画排得下的前几个，把高度留给图表。
const MAX_METER_ROWS: usize = 4;

/// 画一帧。`now_ms` 是「现在」，也就是历史图的右端。
pub fn draw(frame: &mut Frame, model: &Model, now_ms: i64) {
    let cores = core_percents(model);
    let [header, state, cpu, memory, meters, events_title, events, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Fill(3),
        Constraint::Fill(2),
        Constraint::Length(1 + meter_rows(cores.len(), frame.area().width) as u16),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    // 图表借用这里的数据：数据得活得比图表久
    let charts = Charts::new(model, now_ms, dashes_in(cpu.width), dashes_in(memory.width));

    frame.render_widget(header_line(model), header);
    frame.render_widget(state_lines(model, now_ms), state);
    frame.render_widget(charts.cpu(), cpu);
    frame.render_widget(charts.memory(), memory);
    frame.render_widget(meters_block(&cores, meters.width), meters);
    frame.render_widget(Paragraph::new("事件（新的在前）"), events_title);
    frame.render_widget(event_lines(model), events);
    frame.render_widget(keys_line(), keys);
}

/// 一条虚线拆成几段：作图区大约每 4 格一段。边框、纵轴与刻度占去几列。
fn dashes_in(chart_width: u16) -> usize {
    usize::from(chart_width.saturating_sub(8) / 4).max(2)
}

/// 标题行：`ResGuard   CPU 31.2%（目标 30.0%，worker 2/4）   内存 25.0%（目标 40.0%，持有 1.0 GiB）`。
fn header_line(model: &Model) -> Line<'static> {
    let mut spans = vec![Span::styled("ResGuard", Style::new().add_modifier(Modifier::BOLD))];
    match model.status.as_ref() {
        Some(status) => {
            spans.push(Span::raw(format!("   CPU {}", cpu_now(status))));
            spans.push(Span::raw(format!("（目标 {}%，worker {}/{}）", pct(status.control.target_cpu), status.control.workers, status.control.max_workers)));
            spans.push(Span::raw(format!("   内存 {}", memory_now(status))));
        }
        None => spans.push(Span::raw("   还没有拿到守护进程的状态")),
    }
    Line::from(spans)
}

/// 整机 CPU；还没有采样时画一个破折号。
fn cpu_now(status: &StatusResponse) -> String {
    status.snapshot.as_ref().map_or_else(|| "—".to_owned(), |snapshot| format!("{}%", pct(snapshot.cpu_total)))
}

fn memory_now(status: &StatusResponse) -> String {
    let Some(snapshot) = &status.snapshot else {
        return "—".to_owned();
    };
    let used = pct(ratio(snapshot.mem_used, snapshot.mem_total));
    if !status.memory.enabled {
        return format!("{used}%（维持已关闭）");
    }
    if status.memory.held_bytes == 0 {
        format!("{used}%（目标 {}%）", pct(status.memory.target_percent))
    } else {
        format!("{used}%（目标 {}%，持有 {}）", pct(status.memory.target_percent), bytes(status.memory.held_bytes))
    }
}

/// 状态两行：第一行是状态，第二行是提示（没有提示、或提示过了保留期时是空的）。
fn state_lines(model: &Model, now_ms: i64) -> Paragraph<'static> {
    let notice = model.notice.as_ref().filter(|notice| now_ms < notice.until_ms).map_or_else(String::new, |notice| notice.text.clone());
    Paragraph::new(vec![Line::from(state_parts(model).join("   ")), Line::from(notice)])
}

fn state_parts(model: &Model) -> Vec<String> {
    let Some(status) = &model.status else {
        return vec!["正在等守护进程的第一个状态".to_owned()];
    };
    let control = &status.control;
    let mut parts = Vec::new();
    if !control.enabled {
        parts.push("控制已关闭".to_owned());
    }
    parts.push(zone_label(&control.zone).to_owned());
    parts.push(format!("预算 {:.2}", control.d));
    if control.saturated {
        parts.push("饱和：worker 已到上限".to_owned());
    }
    if control.suspended {
        parts.push("崩溃风暴：暂不增加".to_owned());
    }
    if status.paused {
        parts.push(format!("采样连续失败 {} 次，暂不增减", status.fail_streak));
    }
    parts.push(if status.store_degraded { "存储 降级".to_owned() } else { "存储 正常".to_owned() });
    parts.push(http_label(&status.http));
    parts.push(format!("时间窗 {}", model.window.label()));
    parts
}

fn http_label(http: &HttpView) -> String {
    if !http.enabled {
        return "HTTP 关".to_owned();
    }
    if http.listening {
        format!("HTTP 开 {}", http.listen)
    } else {
        "HTTP 开，但没在监听".to_owned()
    }
}

/// 这一帧里图表要画的数据。图表借用这里的数据，所以它得活过这一帧的绘制。
struct Charts {
    from: i64,
    to: i64,
    /// CPU 图的参考线：死区的两条边与目标线。
    cpu_lines: Vec<Reference>,
    /// 内存图的参考线。内存维持关着时是空的。
    memory_lines: Vec<Reference>,
    machine: Vec<(f64, f64)>,
    own: Vec<(f64, f64)>,
    memory: Vec<(f64, f64)>,
}

impl Charts {
    fn new(model: &Model, now_ms: i64, cpu_dashes: usize, memory_dashes: usize) -> Self {
        let (from, to) = model.range(now_ms);
        let control = model.status.as_ref().map(|status| &status.control);
        let memory = model.status.as_ref().map(|status| &status.memory);
        let total = model.status.as_ref().and_then(|status| status.snapshot.as_ref()).map_or(0, |snapshot| snapshot.mem_total);
        Self {
            from,
            to,
            cpu_lines: control.into_iter().flat_map(|control| band(control.target_cpu, control.deadband, from, to, cpu_dashes)).collect(),
            memory_lines: memory
                .into_iter()
                .filter(|memory| memory.enabled)
                .flat_map(|memory| band(memory.target_percent, memory.deadband_percent, from, to, memory_dashes))
                .collect(),
            machine: line(&model.history, |point| f64::from(point.cpu_total)),
            own: line(&model.history, |point| f64::from(point.load_worker + point.load_holder)),
            memory: line(&model.history, |point| f64::from(ratio(point.mem_used, total))),
        }
    }

    /// CPU 趋势图。先画参考线，数据线画在它们上面。
    fn cpu(&self) -> Chart<'_> {
        let mut datasets: Vec<Dataset<'_>> = self.cpu_lines.iter().flat_map(Reference::datasets).collect();
        datasets.push(dataset(&self.machine, theme::MACHINE));
        datasets.push(dataset(&self.own, theme::OWN));
        Chart::new(datasets)
            .block(Block::bordered().title("CPU 趋势（%）").title_bottom(cpu_legend()))
            .x_axis(self.time_axis())
            .y_axis(percent_axis())
            .legend_position(None)
    }

    /// 内存趋势图：已用内存占总量的百分比。只有一条线，不要图例。
    fn memory(&self) -> Chart<'_> {
        let mut datasets: Vec<Dataset<'_>> = self.memory_lines.iter().flat_map(Reference::datasets).collect();
        datasets.push(dataset(&self.memory, theme::MACHINE));
        Chart::new(datasets)
            .block(Block::bordered().title("内存趋势（已用 %）"))
            .x_axis(self.time_axis())
            .y_axis(percent_axis())
            .legend_position(None)
    }

    /// 横轴：窗口的起点、中点、终点，标本地时间。超过一小时的窗口带上日期。
    fn time_axis(&self) -> Axis<'static> {
        let dated = self.to - self.from > Window::Hour1.ms();
        let labels: Vec<Line<'static>> = [self.from, self.from + (self.to - self.from) / 2, self.to]
            .iter()
            .map(|&ms| {
                let local = timefmt::local(ms);
                Line::from(if dated { local[5..16].to_owned() } else { local[11..16].to_owned() })
            })
            .collect();
        Axis::default().bounds([self.from as f64, self.to as f64]).labels(labels).style(Style::new().fg(theme::SECONDARY))
    }
}

/// 纵轴：0–100%。
fn percent_axis() -> Axis<'static> {
    Axis::default().bounds([0.0, 100.0]).labels(["100", "50", "0"]).style(Style::new().fg(theme::SECONDARY))
}

fn dataset(points: &[(f64, f64)], color: Color) -> Dataset<'_> {
    Dataset::default().data(points).marker(Marker::Braille).graph_type(GraphType::Line).style(Style::new().fg(color))
}

/// `value` 随时间的折线。落在区间外的点由图表裁掉。
fn line(history: &[HistoryPointDto], value: impl Fn(&HistoryPointDto) -> f64) -> Vec<(f64, f64)> {
    history.iter().map(|point| (point.ts as f64, value(point))).collect()
}

/// 目标线与死区的两条边。先给两条边，后给目标：后面的画在上面。
fn band(center: f32, half_width: f32, from: i64, to: i64, dashes: usize) -> [Reference; 3] {
    [
        Reference::dotted(from, to, center - half_width, dashes),
        Reference::dotted(from, to, center + half_width, dashes),
        Reference::solid(from, to, center),
    ]
}

/// 一条水平参考线。图表把同一个数据集里的点依次连起来，画不了虚线：
/// 所以虚线是一段一段的，每段一组点。
struct Reference(Vec<Vec<(f64, f64)>>);

impl Reference {
    fn solid(from: i64, to: i64, value: f32) -> Self {
        Self(vec![vec![(from as f64, f64::from(value)), (to as f64, f64::from(value))]])
    }

    /// `dashes` 段「两格实、两格空」。
    fn dotted(from: i64, to: i64, value: f32, dashes: usize) -> Self {
        let span = (to - from) as f64;
        let point = |i: usize| (from as f64 + span * i as f64 / (2 * dashes) as f64, f64::from(value));
        Self((0..dashes).map(|i| vec![point(2 * i), point(2 * i + 1)]).collect())
    }

    fn datasets(&self) -> impl Iterator<Item = Dataset<'_>> + '_ {
        self.0.iter().map(|segment| dataset(segment, theme::SECONDARY))
    }
}

/// CPU 图的图例，画在下边框的右端。不用图表自带的：它会把文字也染成线的颜色。
fn cpu_legend() -> Line<'static> {
    let secondary = Style::new().fg(theme::SECONDARY);
    Line::from(vec![
        Span::styled("━", Style::new().fg(theme::MACHINE)),
        Span::raw(" 整机   "),
        Span::styled("━", Style::new().fg(theme::OWN)),
        Span::raw(" ResGuard 自身   "),
        Span::styled("━", secondary),
        Span::raw(" 目标   "),
        Span::styled("┄", secondary),
        Span::raw(" 死区"),
    ])
    .right_aligned()
}

fn core_percents(model: &Model) -> Vec<f32> {
    model.status.as_ref().and_then(|status| status.snapshot.as_ref()).map_or_else(Vec::new, |snapshot| snapshot.cpu_cores.clone())
}

/// 一行排得下几个核。
fn per_row(width: u16) -> usize {
    usize::from(width / METER_WIDTH).max(1)
}

/// 条形图要占几行。
fn meter_rows(cores: usize, width: u16) -> usize {
    cores.div_ceil(per_row(width)).min(MAX_METER_ROWS)
}

fn meters_block(cores: &[f32], width: u16) -> Paragraph<'static> {
    let shown = (meter_rows(cores.len(), width) * per_row(width)).min(cores.len());
    let title = if shown < cores.len() {
        format!("各核 CPU（共 {} 个，画出前 {} 个）", cores.len(), shown)
    } else {
        format!("各核 CPU（{} 个）", cores.len())
    };
    let mut lines = vec![Line::from(title)];
    for (row, chunk) in cores[..shown].chunks(per_row(width)).enumerate() {
        let offset = row * per_row(width);
        let meters: Vec<String> = chunk.iter().enumerate().map(|(column, percent)| meter(offset + column, *percent)).collect();
        lines.push(Line::from(meters.join("   ")));
    }
    Paragraph::new(lines)
}

/// 一个核的条：` 0 ██████░░  75%`。
fn meter(index: usize, percent: f32) -> String {
    const CELLS: usize = 8;
    let percent = percent.clamp(0.0, 100.0);
    let filled = (percent / 100.0 * CELLS as f32).round() as usize;
    format!("{index:>2} {}{} {:>3}%", "█".repeat(filled), "░".repeat(CELLS - filled), percent as u16)
}

fn event_lines(model: &Model) -> Paragraph<'static> {
    let lines: Vec<Line<'static>> = model
        .events
        .iter()
        .map(|event| {
            Line::from(vec![
                Span::raw(format!("{} [{}] ", clock(event.ts), event.kind)),
                Span::styled(event.message.clone(), event_style(&event.kind)),
            ])
        })
        .collect();
    Paragraph::new(lines)
}

/// 轻重看方括号里的字就知道。颜色只给错误再加一层：黄字在白底的终端上看不见，所以警告只加粗。
fn event_style(kind: &str) -> Style {
    match kind {
        "error" => Style::new().fg(theme::ERROR).add_modifier(Modifier::BOLD),
        "warn" => Style::new().add_modifier(Modifier::BOLD),
        _ => Style::new(),
    }
}

/// `HH:MM:SS`，本地时间。
fn clock(ms: i64) -> String {
    timefmt::local(ms)[11..19].to_owned()
}

/// 快捷键行：`s 启停   +/- 目标   1–5 时间窗   q 退出`。键名加粗。
fn keys_line() -> Line<'static> {
    let key = Style::new().add_modifier(Modifier::BOLD);
    Line::from(vec![
        Span::styled("s", key),
        Span::raw(" 启停   "),
        Span::styled("+/-", key),
        Span::raw(" 目标   "),
        Span::styled("1–5", key),
        Span::raw(" 时间窗   "),
        Span::styled("q", key),
        Span::raw(" 退出"),
    ])
}
```

> 勘误（2026-12-16，总览 E-72/E-76）：`Marker` 在 `ratatui::symbols` 里，不在 `widgets`；`event_lines` 的 `collect()` 不标类型推不出来（E0282）——写成 `let lines: Vec<Line<'static>> = …`。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard tui::view`

预期：`9 passed`。

哪个失败先看：

- `charts_draw_*` 报「目标线太短」：`braille_per_row` 只数盲文点。参考线如果是用 `Marker::Dot` 画的，格子里是 `•`，数不上——参考线与数据线都要用 `Marker::Braille`。
- `charts_draw_*` 报「没有画出 … 的线」：历史点必须散布在整个窗口里（夹具里的 `point` 就是这么造的）。挤在左端的几个点会落在同一个格子里。
- `the_state_line_*` 缺最后几项：状态行从左往右排，放不下的被截掉。正常状态在 100 列内放得下；带全部标记的那一行要用 200 列。
- `a_small_terminal_*` 的第 24 行不是快捷键：固定高度的几行之和是 7 行，终端只有不到 7 行时才会被挤掉。查 `Layout` 的约束里有没有混进 `Min` 或多余的 `Length`。

- [ ] **Step 5：提交**

```bash
cargo fmt
git add crates/resguard/src
git commit -m "feat: TUI 画面"
```

## Task 38：TUI 事件循环与 `resguard tui`

**Files:**
- Create: `crates/resguard/src/tui/console.rs`、`crates/resguard/src/tui/run.rs`、`crates/resguard/tests/tui.rs`
- Modify: `crates/resguard/src/tui/mod.rs`（加 `pub mod console;`、`pub mod run;`）
- Modify: `crates/resguard/src/cli.rs`（加 `Tui` 子命令）、`crates/resguard/src/main.rs`（分派 `tui`）
- Modify: `crates/resguard/tests/cli.rs`（帮助输出的名单里加 `tui`）

> 前三个任务加起来还不会动：这里把循环接上。`run.rs` 是循环——按节奏取状态（1 秒）、历史（5 秒）、事件（1 秒），把按键变成请求；`console.rs` 管真终端，并把 crossterm 的事件翻译成 `Key`。
>
> 循环只经两个接口碰外面：`Console`（画一帧、等一次按键）与 `Api`（四个读请求加一个写请求）。两样都有真的实现，也都能在测试里换成假的——所以循环的逻辑全部可以用假终端加假守护进程钉死，不用真终端。
>
> 三条规矩：
>
> - **先连、后进面板**。连不上守护进程时，错误打在普通的屏幕上；面板里出的事，先把终端恢复了再往 stderr 写。
> - **提示要留够 8 秒**（`NOTICE_MS`）。状态一秒来一次，一次刷新不能把刚出现的错误冲掉。
> - **stdout 不是终端就拒绝启动**。这时进原始模式会把重定向的输出搞乱。

本任务两轮，十个步骤：先做循环与按键翻译（单元测试），再接命令行。

- [ ] **Step 1：写失败测试**

`tui/mod.rs` 追加 `pub mod console;`、`pub mod run;` 与 `pub use run::run;`。

> 勘误（2026-12-16，总览 E-87）：`main.rs` 里写的是 `tui::run(...)`——模块与入口函数同名，缺 `pub use run::run;` 的话 `tui::run` 解析到模块名上（E0423）。

`tui/console.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn the_documented_keys_are_recognized() {
        assert_eq!(key_of(press(KeyCode::Char('s'), KeyModifiers::NONE)), Some(Key::Toggle));
        assert_eq!(key_of(press(KeyCode::Char('+'), KeyModifiers::SHIFT)), Some(Key::Up), "Shift 与 = 打出来的是 +");
        assert_eq!(key_of(press(KeyCode::Char('='), KeyModifiers::NONE)), Some(Key::Up));
        assert_eq!(key_of(press(KeyCode::Up, KeyModifiers::NONE)), Some(Key::Up));
        assert_eq!(key_of(press(KeyCode::Char('-'), KeyModifiers::NONE)), Some(Key::Down));
        assert_eq!(key_of(press(KeyCode::Down, KeyModifiers::NONE)), Some(Key::Down));
        assert_eq!(key_of(press(KeyCode::Char('5'), KeyModifiers::NONE)), Some(Key::Digit(5)));
        assert_eq!(key_of(press(KeyCode::Char('q'), KeyModifiers::NONE)), Some(Key::Quit));
        assert_eq!(key_of(press(KeyCode::Esc, KeyModifiers::NONE)), Some(Key::Quit));
        assert_eq!(key_of(press(KeyCode::Char('c'), KeyModifiers::CONTROL)), Some(Key::Quit), "原始模式下终端不再自己处理 Ctrl-C");
    }

    #[test]
    fn everything_else_is_ignored() {
        let held = Event::Key(KeyEvent::new_with_kind(KeyCode::Char('s'), KeyModifiers::NONE, KeyEventKind::Repeat));
        let released = Event::Key(KeyEvent::new_with_kind(KeyCode::Char('s'), KeyModifiers::NONE, KeyEventKind::Release));
        for event in [
            press(KeyCode::Char('x'), KeyModifiers::NONE),
            press(KeyCode::Char('9'), KeyModifiers::NONE),
            press(KeyCode::Char('s'), KeyModifiers::CONTROL),
            press(KeyCode::Enter, KeyModifiers::NONE),
            held,
            released,
            Event::Resize(80, 24),
        ] {
            assert_eq!(key_of(event), None);
        }
    }
}
```

`tui/run.rs` 只写：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use resguard_api::proto::ErrorBody;

    use super::super::model::Window;

    /// 照脚本应答的假守护进程：记下每一个请求。
    #[derive(Default)]
    struct FakeDaemon {
        status: StatusResponse,
        /// `PUT /api/control` 的应答，按次序给。脚本用完还有请求，是测试写错了。
        control: RefCell<VecDeque<Result<ControlView, ClientError>>>,
        /// 事件端点是不是回 503（存储降级中）。
        events_down: bool,
        requests: RefCell<Vec<String>>,
    }

    impl FakeDaemon {
        /// 控制开着、目标 30%。
        fn online() -> Self {
            Self {
                status: StatusResponse { control: ControlView { enabled: true, target_cpu: 30.0, ..Default::default() }, ..Default::default() },
                ..Default::default()
            }
        }

        fn accepts(view: ControlView) -> Result<ControlView, ClientError> {
            Ok(view)
        }

        fn rejects(field: &str, message: &str) -> Result<ControlView, ClientError> {
            Err(ClientError::Api(ErrorBody { code: "bad_request".into(), message: message.into(), field: field.into() }))
        }

        fn requests(&self) -> Vec<String> {
            self.requests.borrow().clone()
        }
    }

    impl Api for FakeDaemon {
        fn status(&self) -> Result<StatusResponse, ClientError> {
            self.requests.borrow_mut().push("GET /api/status".into());
            Ok(self.status.clone())
        }

        fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ClientError> {
            self.requests.borrow_mut().push(format!("GET /api/events?limit={}", limit.unwrap_or_default()));
            if self.events_down {
                return Err(ClientError::Api(ErrorBody { code: "store_unavailable".into(), message: "历史与事件暂不可用".into(), field: String::new() }));
            }
            Ok(vec![EventDto { ts: 1_000, kind: "info".into(), message: "ResGuard 已启动".into() }])
        }

        fn history(&self, from_ms: Option<i64>, to_ms: Option<i64>) -> Result<Vec<HistoryPointDto>, ClientError> {
            self.requests.borrow_mut().push(format!("GET /api/history?from={}&to={}", from_ms.unwrap_or_default(), to_ms.unwrap_or_default()));
            Ok(vec![HistoryPointDto::default()])
        }

        fn control(&self, patch: &ControlPatch) -> Result<ControlView, ClientError> {
            self.requests.borrow_mut().push(format!("PUT /api/control {}", serde_json::to_string(patch).unwrap()));
            self.control.borrow_mut().pop_front().expect("控制请求没有安排应答")
        }
    }

    /// 照脚本出键的假终端：记下画过的每一帧。脚本走完之后每次都给「退出」。
    #[derive(Default)]
    struct Scripted {
        keys: VecDeque<Key>,
        frames: Vec<Model>,
    }

    impl Console for Scripted {
        fn draw(&mut self, model: &Model, _now_ms: i64) -> io::Result<()> {
            self.frames.push(model.clone());
            Ok(())
        }

        fn next_key(&mut self, _timeout: Duration) -> io::Result<Option<Key>> {
            Ok(Some(self.keys.pop_front().unwrap_or(Key::Quit)))
        }
    }

    /// 起好会话、画一帧、逐个出键；每步之间只过 100 毫秒，免得撞上周期刷新。
    fn play<'a>(daemon: &'a FakeDaemon, keys: &[Key]) -> (Session<'a>, Scripted) {
        const START_MS: i64 = 1_700_000_000_000;
        let mut session = Session::new(daemon);
        session.load(START_MS).unwrap();
        let mut console = Scripted { keys: keys.iter().copied().collect(), frames: Vec::new() };
        console.draw(&session.model, START_MS).unwrap();
        for (step, key) in keys.iter().enumerate() {
            let now_ms = START_MS + step as i64 * 100;
            session.step(Some(*key), now_ms);
            console.draw(&session.model, now_ms).unwrap();
        }
        (session, console)
    }

    #[test]
    fn the_first_frame_already_shows_the_state() {
        let daemon = FakeDaemon::online();
        let (_, console) = play(&daemon, &[]);
        let first = &console.frames[0];
        let status = first.status.as_ref().expect("第一帧就有状态");
        assert_eq!((status.control.target_cpu, first.events.len(), first.history.len()), (30.0, 1, 1));
        assert_eq!(daemon.requests(), ["GET /api/status", "GET /api/events?limit=50", "GET /api/history?from=1699999100000&to=1700000000000"]);
    }

    #[test]
    fn keys_put_the_request_and_the_answer_replaces_the_control_section() {
        let daemon = FakeDaemon {
            control: RefCell::new(VecDeque::from([
                FakeDaemon::accepts(ControlView { enabled: false, target_cpu: 30.0, overridden: true, ..Default::default() }),
                FakeDaemon::accepts(ControlView { enabled: false, target_cpu: 31.0, overridden: true, ..Default::default() }),
                FakeDaemon::accepts(ControlView { enabled: false, target_cpu: 32.0, overridden: true, ..Default::default() }),
            ])),
            ..FakeDaemon::online()
        };
        let (_, console) = play(&daemon, &[Key::Toggle, Key::Up, Key::Up]);
        let puts: Vec<String> = daemon.requests().into_iter().filter(|request| request.starts_with("PUT")).collect();
        assert_eq!(puts, ["PUT /api/control {\"enabled\":false}", "PUT /api/control {\"target_cpu\":31.0}", "PUT /api/control {\"target_cpu\":32.0}"]);
        // 每次按键之后画的那一帧上，是守护进程应答里的值
        let shown: Vec<(bool, f32)> = console.frames.iter().map(|frame| frame.shown_control()).collect();
        assert_eq!(shown, [(true, 30.0), (false, 30.0), (false, 31.0), (false, 32.0)]);
    }

    #[test]
    fn a_rejected_request_keeps_the_old_value_and_explains() {
        let daemon = FakeDaemon {
            control: RefCell::new(VecDeque::from([FakeDaemon::rejects("control.deadband", "必须小于 min(target_cpu, 100 − target_cpu)，实际 5")])),
            ..FakeDaemon::online()
        };
        let (session, console) = play(&daemon, &[Key::Up]);
        assert_eq!(console.frames.last().unwrap().shown_control(), (true, 30.0));
        assert_eq!(session.model.notice.as_ref().unwrap().text, "控制请求失败：control.deadband：必须小于 min(target_cpu, 100 − target_cpu)，实际 5");
    }

    #[test]
    fn a_failing_refresh_keeps_the_data_and_says_why() {
        let daemon = FakeDaemon { events_down: true, ..FakeDaemon::online() };
        let mut session = Session::new(&daemon);
        // 事件取不到不算连不上：状态在，面板照样开
        session.load(10_000).unwrap();
        assert_eq!(session.model.shown_control(), (true, 30.0));
        assert_eq!(session.model.notice.as_ref().unwrap().text, "取事件失败：历史与事件暂不可用");
    }

    #[test]
    fn history_is_requested_for_the_current_window() {
        let daemon = FakeDaemon::online();
        let mut session = Session::new(&daemon);
        session.refresh_history(1_700_000_000_000);
        session.refresh_history(1_700_000_000_100);
        assert_eq!(daemon.requests(), ["GET /api/history?from=1699999100000&to=1700000000000", "GET /api/history?from=1699999100100&to=1700000000100"]);
    }

    #[test]
    fn refreshes_happen_on_schedule() {
        let daemon = FakeDaemon::online();
        let mut session = Session::new(&daemon);
        session.load(10_000).unwrap();
        assert_eq!(daemon.requests().len(), 3);
        // 还没到点：什么都不取
        session.step(None, 10_500);
        assert_eq!(daemon.requests().len(), 3);
        assert_eq!(session.wait(10_500), Duration::from_millis(250));
        // 一秒到点：取状态与事件，不取历史
        session.step(None, 11_000);
        assert_eq!(daemon.requests()[3..], ["GET /api/status", "GET /api/events?limit=50"]);
        // 五秒到点：三个都取
        session.step(None, 15_000);
        assert_eq!(daemon.requests()[5..], ["GET /api/status", "GET /api/events?limit=50", "GET /api/history?from=-885000&to=15000"]);
        // 下一次刷新在一秒之后，但最多只等 250 毫秒：窗口大小变了要尽快重画
        assert_eq!(session.wait(15_001), Duration::from_millis(250));
        assert_eq!(session.wait(15_900), Duration::from_millis(100));
    }

    #[test]
    fn changing_the_window_refetches_history_right_away() {
        let daemon = FakeDaemon::online();
        let mut session = Session::new(&daemon);
        session.load(10_000).unwrap();
        session.step(Some(Key::Digit(1)), 10_200);
        assert_eq!(daemon.requests()[3..], ["GET /api/history?from=-289800&to=10200"]);
        assert_eq!(session.model.window, Window::Min5);
        // 已经在 5 分钟窗口上再按 `1`：什么都不发
        session.step(Some(Key::Digit(1)), 10_300);
        assert_eq!(daemon.requests().len(), 4);
    }

    #[test]
    fn drive_stops_on_quit_and_passes_terminal_errors_through() {
        let daemon = FakeDaemon::online();
        let mut session = Session::new(&daemon);
        session.load(now_ms()).unwrap();
        let mut console = Scripted::default();
        drive(&mut console, &mut session).unwrap();
        assert!(session.model.should_quit);
        assert_eq!(console.frames.len(), 2, "进来时一帧，按下退出之后收尾一帧");

        struct Broken;
        impl Console for Broken {
            fn draw(&mut self, _model: &Model, _now_ms: i64) -> io::Result<()> {
                Err(io::Error::other("终端断了"))
            }

            fn next_key(&mut self, _timeout: Duration) -> io::Result<Option<Key>> {
                Ok(None)
            }
        }
        let mut session = Session::new(&daemon);
        session.load(now_ms()).unwrap();
        assert_eq!(drive(&mut Broken, &mut session).unwrap_err().to_string(), "终端断了");
    }

    /// 测试里读「画面上的控制状态」：(是否启用, 目标)。
    trait Shown {
        fn shown_control(&self) -> (bool, f32);
    }

    impl Shown for Model {
        fn shown_control(&self) -> (bool, f32) {
            let control = &self.status.as_ref().expect("已有状态").control;
            (control.enabled, control.target_cpu)
        }
    }
}
```

> 勘误（2026-12-16，总览 E-80/E-81/E-84/E-85）：`wait(10_500)` 期望写成了 500 毫秒，与同函数末行自证的「最多等 250 毫秒」矛盾——改 `250`（`LONGEST_WAIT_MS` 上限）；三处历史查询的期望起点少了/错位数字——`load` 的窗口是 `1699999100000`，开停各 100 毫秒那次是 `1699999100100`，五秒到点那次是从当前时间倒推 15 分钟再回放 15 秒的 `-885000`；`FakeDaemon.control` 的脚本要被请求消耗掉，`front().cloned()` 既不消耗（第二次按键还是旧应答）又要求 `ClientError: Clone`——字段与两处构造都包 `RefCell`，方法里 `borrow_mut().pop_front()`；`play` 的返回类型带着 `Session<'_>`，匿名生命周期进不了返回位置（E0106）——显式写 `<'a>`。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard tui::`

> 勘误（2026-12-16，总览 E-79）：cargo test 只收一个过滤词（同 E-38/E-62），两个模块前缀改成一个公共前缀 `tui::`。

预期：构建失败：`cannot find function key_of`；`run.rs` 的测试里 `cannot find trait Api`、`cannot find type Session`、`not found trait Console`。

- [ ] **Step 3：最小实现**

`tui/console.rs` 在测试模块上方写入：

```rust
//! TUI 的终端：真终端与测试用的假终端共用的接口，外加按键翻译。

use std::io::{self, IsTerminal};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

use super::model::{Key, Model};

/// 事件循环对终端的全部要求。
pub trait Console {
    /// 画一帧。
    fn draw(&mut self, model: &Model, now_ms: i64) -> io::Result<()>;
    /// 等一次按键，最多等 `timeout`。等到超时是 `None`。
    fn next_key(&mut self, timeout: Duration) -> io::Result<Option<Key>>;
}

/// 真终端：进入备用屏幕与原始模式，离开时恢复。
pub struct TermConsole {
    terminal: ratatui::DefaultTerminal,
}

impl TermConsole {
    /// stdout 不是终端（被重定向，或在管道里）时拒绝启动：这时进原始模式会把输出搞乱。
    pub fn new() -> io::Result<Self> {
        if !io::stdout().is_terminal() {
            return Err(io::Error::other("stdout 不是终端：面板要画在终端里，不能重定向到文件或管道"));
        }
        Ok(Self { terminal: ratatui::try_init()? })
    }
}

impl Drop for TermConsole {
    /// 不论怎么离开（出错也一样），都把终端恢复原样。
    fn drop(&mut self) {
        let _ = ratatui::try_restore();
    }
}

impl Console for TermConsole {
    fn draw(&mut self, model: &Model, now_ms: i64) -> io::Result<()> {
        self.terminal.draw(|frame| super::view::draw(frame, model, now_ms))?;
        Ok(())
    }

    fn next_key(&mut self, timeout: Duration) -> io::Result<Option<Key>> {
        if crossterm::event::poll(timeout)? {
            Ok(key_of(crossterm::event::read()?))
        } else {
            Ok(None)
        }
    }
}

/// 终端事件 → 面板的按键。只认「按下」，不认松开；修饰键只接受 Shift（`+` 要靠它打出来）。
pub fn key_of(event: Event) -> Option<Key> {
    let Event::Key(key) = event else {
        return None;
    };
    if key.kind != KeyEventKind::Press {
        return None;
    }
    // 原始模式下终端不再自己处理 Ctrl-C，这里当成退出
    if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
        return Some(Key::Quit);
    }
    let unmodified = key.modifiers == KeyModifiers::NONE || key.modifiers == KeyModifiers::SHIFT;
    if !unmodified {
        return None;
    }
    match key.code {
        KeyCode::Char('q') | KeyCode::Esc => Some(Key::Quit),
        KeyCode::Char('s') => Some(Key::Toggle),
        KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Up => Some(Key::Up),
        KeyCode::Char('-') | KeyCode::Char('_') | KeyCode::Down => Some(Key::Down),
        KeyCode::Char(digit @ '1'..='5') => Some(Key::Digit(digit as u8 - b'0')),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn the_documented_keys_are_recognized() {
        assert_eq!(key_of(press(KeyCode::Char('s'), KeyModifiers::NONE)), Some(Key::Toggle));
        assert_eq!(key_of(press(KeyCode::Char('+'), KeyModifiers::SHIFT)), Some(Key::Up), "Shift 与 = 打出来的是 +");
        assert_eq!(key_of(press(KeyCode::Char('='), KeyModifiers::NONE)), Some(Key::Up));
        assert_eq!(key_of(press(KeyCode::Up, KeyModifiers::NONE)), Some(Key::Up));
        assert_eq!(key_of(press(KeyCode::Char('-'), KeyModifiers::NONE)), Some(Key::Down));
        assert_eq!(key_of(press(KeyCode::Down, KeyModifiers::NONE)), Some(Key::Down));
        assert_eq!(key_of(press(KeyCode::Char('5'), KeyModifiers::NONE)), Some(Key::Digit(5)));
        assert_eq!(key_of(press(KeyCode::Char('q'), KeyModifiers::NONE)), Some(Key::Quit));
        assert_eq!(key_of(press(KeyCode::Esc, KeyModifiers::NONE)), Some(Key::Quit));
        assert_eq!(key_of(press(KeyCode::Char('c'), KeyModifiers::CONTROL)), Some(Key::Quit), "原始模式下终端不再自己处理 Ctrl-C");
    }

    #[test]
    fn everything_else_is_ignored() {
        let held = Event::Key(KeyEvent::new_with_kind(KeyCode::Char('s'), KeyModifiers::NONE, KeyEventKind::Repeat));
        let released = Event::Key(KeyEvent::new_with_kind(KeyCode::Char('s'), KeyModifiers::NONE, KeyEventKind::Release));
        for event in [
            press(KeyCode::Char('x'), KeyModifiers::NONE),
            press(KeyCode::Char('9'), KeyModifiers::NONE),
            press(KeyCode::Char('s'), KeyModifiers::CONTROL),
            press(KeyCode::Enter, KeyModifiers::NONE),
            held,
            released,
            Event::Resize(80, 24),
        ] {
            assert_eq!(key_of(event), None);
        }
    }
}
```

> 勘误（2026-12-16，总览 E-82/E-86）：`Terminal::draw` 返回 `io::Result<CompletedFrame>`，要 `?; Ok(())` 才对得上 `Console::draw` 的签名；计划的 `console.rs` 没带测试，实现按 TDD 补了 `key_of` 的两个测试——`KeyEvent` 只在测试里用，顶层导入会在非测试构建报 unused（clippy `-D warnings` 拒收），移进测试模块。

`tui/run.rs` 在测试模块上方写入：

```rust
//! TUI 的事件循环：按节奏取状态、历史与事件，把按键变成请求。
//! 只经 `Console` 与 `Api` 两个接口碰外面，所以能用假终端与假守护进程测。

use std::ffi::OsStr;
use std::io;
use std::process::ExitCode;
use std::time::Duration;

use crate::client::{Client, ClientError};
use resguard_api::proto::{ControlPatch, ControlView, EventDto, HistoryPointDto, Patch, StatusResponse};
use resguard_core::time::now_ms;

use super::console::{Console, TermConsole};
use super::model::{Key, Model, Request};

/// 状态与事件多久取一次（毫秒）。
const STATUS_EVERY_MS: i64 = 1_000;
/// 历史多久取一次（毫秒）。
const HISTORY_EVERY_MS: i64 = 5_000;
/// 事件列表最多取多少条。
const EVENT_LIMIT: u32 = 50;
/// 等按键时最多等这么久（毫秒）。到点要回去重画：窗口大小变了、提示过期了。
const LONGEST_WAIT_MS: i64 = 250;

/// 事件循环对守护进程的全部要求。`Client` 实现了它；测试给一个照脚本应答的。
pub trait Api {
    fn status(&self) -> Result<StatusResponse, ClientError>;
    fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ClientError>;
    fn history(&self, from_ms: Option<i64>, to_ms: Option<i64>) -> Result<Vec<HistoryPointDto>, ClientError>;
    fn control(&self, patch: &ControlPatch) -> Result<ControlView, ClientError>;
}

impl Api for Client {
    fn status(&self) -> Result<StatusResponse, ClientError> {
        Client::status(self)
    }

    fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ClientError> {
        Client::events(self, limit)
    }

    fn history(&self, from_ms: Option<i64>, to_ms: Option<i64>) -> Result<Vec<HistoryPointDto>, ClientError> {
        Client::history(self, from_ms, to_ms)
    }

    fn control(&self, patch: &ControlPatch) -> Result<ControlView, ClientError> {
        Client::control(self, patch)
    }
}

/// 一次面板会话：连着的守护进程，加上面板上现在的样子。
pub struct Session<'a> {
    api: &'a dyn Api,
    pub model: Model,
    /// 上一次取到状态的时刻（Unix 毫秒）。
    refreshed_ms: i64,
    /// 上一次取到历史的时刻。
    history_ms: i64,
}

impl<'a> Session<'a> {
    pub fn new(api: &'a dyn Api) -> Self {
        Self { api, model: Model::new(), refreshed_ms: 0, history_ms: 0 }
    }

    /// 刚连上时取齐一次。取不到状态（守护进程刚好退出了）才算失败；
    /// 历史与事件取不到只是提示——存储降级的时候它们本来就拿不到，面板照样能看。
    pub fn load(&mut self, now_ms: i64) -> Result<(), ClientError> {
        self.refresh_status(now_ms)?;
        self.refresh_events(now_ms);
        self.refresh_history(now_ms);
        Ok(())
    }

    /// 走一步：先处理按键（按键引起的请求当场发出去），再看哪些数据到点该刷新了。
    pub fn step(&mut self, key: Option<Key>, now_ms: i64) {
        if let Some(key) = key {
            self.press(key, now_ms);
        }
        if now_ms - self.refreshed_ms >= STATUS_EVERY_MS {
            self.refresh_status(now_ms);
            self.refresh_events(now_ms);
        }
        if now_ms - self.history_ms >= HISTORY_EVERY_MS {
            self.refresh_history(now_ms);
        }
    }

    /// 到下一次该刷新还有多久。最多等 `LONGEST_WAIT_MS`。
    pub fn wait(&self, now_ms: i64) -> Duration {
        let until_status = self.refreshed_ms + STATUS_EVERY_MS - now_ms;
        let until_history = self.history_ms + HISTORY_EVERY_MS - now_ms;
        Duration::from_millis(until_status.min(until_history).clamp(0, LONGEST_WAIT_MS) as u64)
    }

    fn press(&mut self, key: Key, now_ms: i64) {
        let (model, request) = std::mem::take(&mut self.model).on_key(key, now_ms);
        self.model = model;
        match request {
            // 换了时间窗：旧的历史已经清掉，马上取新的
            Some(Request::Reload) => self.refresh_history(now_ms),
            Some(request) => self.send(request, now_ms),
            None => {}
        }
    }

    /// 发一个控制请求。应答直接换掉状态里的那一段；被拒绝就把原因写到提示行，数字不动。
    fn send(&mut self, request: Request, now_ms: i64) {
        let patch = match request {
            Request::SetEnabled(enabled) => ControlPatch { enabled: Patch::Set(Some(enabled)), target_cpu: Patch::Keep },
            Request::SetTarget(target_cpu) => ControlPatch { enabled: Patch::Keep, target_cpu: Patch::Set(Some(target_cpu)) },
            Request::Reload => return,
        };
        let model = std::mem::take(&mut self.model);
        self.model = match self.api.control(&patch) {
            Ok(view) => model.apply_control(view),
            Err(error) => model.failed("控制请求", &error, now_ms),
        };
    }

    fn refresh_status(&mut self, now_ms: i64) -> Result<(), ClientError> {
        match self.api.status() {
            Ok(status) => {
                self.model = std::mem::take(&mut self.model).with_status(status, now_ms);
                self.refreshed_ms = now_ms;
                Ok(())
            }
            // 取不到：旧数据留着，把原因告诉看的人；只有刚连上那次算失败
            Err(error) => {
                self.show_failure("取状态", &error, now_ms);
                Err(error)
            }
        }
    }

    fn refresh_events(&mut self, now_ms: i64) {
        match self.api.events(Some(EVENT_LIMIT)) {
            Ok(events) => self.model = std::mem::take(&mut self.model).with_events(events),
            Err(error) => self.show_failure("取事件", error, now_ms),
        }
    }

    fn refresh_history(&mut self, now_ms: i64) {
        let (from, to) = self.model.range(now_ms);
        match self.api.history(Some(from), Some(to)) {
            Ok(history) => {
                self.model = std::mem::take(&mut self.model).with_history(history);
                self.history_ms = now_ms;
            }
            Err(error) => self.show_failure("取历史", error, now_ms),
        }
    }

    fn show_failure(&mut self, what: &str, error: ClientError, now_ms: i64) {
        self.model = std::mem::take(&mut self.model).failed(what, &error, now_ms);
    }
}

/// 事件循环：画一帧，等一次按键，走一步。终端出错，或看的人按了退出，就结束。
pub fn drive(console: &mut dyn Console, session: &mut Session) -> io::Result<()> {
    loop {
        console.draw(&session.model, now_ms())?;
        if session.model.should_quit {
            return Ok(());
        }
        let key = console.next_key(session.wait(now_ms()))?;
        session.step(key, now_ms());
    }
}

/// `resguard tui`：连上守护进程，取齐第一屏，进终端面板；出来时终端恢复原样。
pub fn run(xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    // 先连、后进面板：连不上时，错误打在普通的屏幕上
    let client = match Client::connect(xdg_runtime_dir) {
        Ok(client) => client,
        Err(error) => return report(Err(error)),
    };
    let mut session = Session::new(&client);
    if let Err(error) = session.load(now_ms()) {
        return report(Err(error));
    }
    let mut console = match TermConsole::new() {
        Ok(console) => console,
        Err(error) => return report(Err(ClientError::Io(error.to_string()))),
    };
    // 先恢复终端，再把面板里出的事写到 stderr 上
    let outcome = drive(&mut console, &mut session);
    drop(console);
    report(outcome.map_err(|error| ClientError::Io(error.to_string())))
}

/// 正常退出是 0；出错把原因写到 stderr（`resguard: 原因`），退出码 1。
fn report(result: Result<(), ClientError>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("resguard: {error}");
            ExitCode::FAILURE
        }
    }
}
```

> 勘误（2026-12-16，总览 E-78/E-83）：`run.rs` 也是库内模块，`use resguard::client::…` 要 `crate::client::…`（E0433）；`load` 里 `self.refresh_status(now_ms)?;` 用了 `?`，`refresh_status` 就得返回 `Result<(), ClientError>`——出错时既记提示（`show_failure`）又把错误传回去，周期刷新那一路用 `let _ =` 接住。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard tui::`

> 勘误（2026-12-16，总览 E-79）：同上，命令改成一个公共前缀 `tui::`。

预期：`tui::console` 为 `2 passed`，`tui::run` 为 `8 passed`。

哪个失败先看：

- `keys_put_*` 的请求体多出一个字段（例如 `{"enabled":false,"target_cpu":null}`）：`send` 里没变的那个字段必须是 `Patch::Keep`——`Keep` 不序列化。
- `refreshes_happen_*`：`step` 里先处理按键，再按「距上次取到过了多久」判断；失败的那次刷新不更新时刻，下一秒会再试。

- [ ] **Step 5：提交**

```bash
cargo fmt
git add crates/resguard/src
git commit -m "feat: TUI 的终端与事件循环"
```

- [ ] **Step 6：写失败测试（命令行）**

`crates/resguard/tests/tui.rs`：

```rust
//! `resguard tui` 的入口：连不上守护进程、或 stdout 不是终端时，说清楚原因，退出码 1。
//! 面板画在真终端上的样子没法自动测（见子计划 4 的执行约定）；循环的逻辑在 `tui::run` 的单元测试里。

mod support;

use std::path::Path;
use std::process::{Command, Output};

use support::{Daemon, QUIET};

fn tui(runtime_dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_resguard")).arg("tui").env("XDG_RUNTIME_DIR", runtime_dir).output().expect("启动 resguard")
}

#[test]
fn without_a_daemon_tui_explains_and_exits() {
    // 客户端最后还会去试 /run/resguard.sock。那上面真有实例在跑时不能拿它做「连不上」的测试
    if std::os::unix::net::UnixStream::connect("/run/resguard.sock").is_ok() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let output = tui(dir.path());
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("连不上守护进程"), "{stderr}");
    assert!(output.stdout.is_empty(), "没进面板，stdout 不该有输出");
}

#[test]
fn tui_refuses_to_draw_into_a_piped_stdout() {
    // 守护进程在跑，但 stdout 不是终端（测试里它是一根管道）
    let daemon = Daemon::start(QUIET);
    let output = tui(&daemon.root);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("stdout 不是终端"), "{stderr}");
    assert!(output.stdout.is_empty(), "{output:?}");
}
```

`crates/resguard/tests/cli.rs` 的 `help_lists_the_client_commands` 改一行——名单里加 `tui`：

```rust
    for name in ["daemon", "status", "http", "cleanup", "tui"] {
```

- [ ] **Step 7：确认失败**

Run: `cargo test -p resguard --test tui --test cli`

预期：构建通过；`tests/tui.rs` 的 2 个与 `tests/cli.rs` 的 `help_lists_the_client_commands` 都是 `FAILED`：`tui` 还不是子命令，二进制以退出码 2 拒绝（`error: unrecognized subcommand 'tui'`），帮助里也没有它。

- [ ] **Step 8：最小实现**

`crates/resguard/src/cli.rs`：`pub enum Command` 里，`Daemon` 变体之后插入：

```rust
    /// 终端面板：趋势图、各核负载、事件，可启停与调目标
    Tui,
```

`crates/resguard/src/main.rs` 整体替换为：

```rust
use std::process::ExitCode;

use clap::Parser;
use resguard::cli::{Cli, Command};
use resguard::commands;
use resguard::daemon::{launch, worker_main};
use resguard::tui;

fn main() -> ExitCode {
    let xdg_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    match Cli::parse().command {
        Command::Daemon { config } => launch::daemon(config),
        Command::Tui => tui::run(xdg_runtime_dir.as_deref()),
        Command::Status { json } => commands::status(json, xdg_runtime_dir.as_deref()),
        Command::Http { state } => commands::http(state, xdg_runtime_dir.as_deref()),
        Command::Cleanup { older_than } => commands::cleanup(older_than, xdg_runtime_dir.as_deref()),
        Command::Worker { role, block_size, parent } => ExitCode::from(worker_main::run(role, block_size, parent) as u8),
    }
}
```

- [ ] **Step 9：确认通过**

Run: `cargo test -p resguard`

预期：全绿。`tests/tui.rs` 为 `2 passed`，`tests/cli.rs` 为 `3 passed`，`tests/commands.rs` 为 `5 passed`；子计划 3 的测试与 Task 36、37 的单元测试数目不变。

哪个失败先看：

- `tui_refuses_*` 报的是「连不上守护进程」：`run` 里连守护进程要排在 `TermConsole::new()` 前面，反过来会把两个错误混在一起。
- `without_a_daemon_*` 报连上了：这台机器的 `/run/resguard.sock` 上有实例。测试开头的跳过条件没生效，先把那个实例停掉再跑。

- [ ] **Step 10：提交**

```bash
cargo fmt
git add crates/resguard
git commit -m "feat: resguard tui"
```

**真终端上的检查（人工，提交后做一次）**

开两个终端窗口：一个 `cargo run -- daemon`，另一个 `cargo run -- tui`。对着下面逐条看，有问题回到 Task 37 或本任务改：

- [ ] 80 列 × 24 行的窗口里，标题行、状态行、两张图、各核条、事件列表、快捷键行都在，没有互相压盖；把窗口拉大拉小，画面跟着变。
- [ ] CPU 图里整机是蓝线、ResGuard 自身是橙线；中间一根灰色实线是目标，上下各一条灰色虚线是死区。图例在下边框的右端，文字是终端的默认色。
- [ ] 按 `s`：一秒内标题行里的 worker 数跟着变，事件列表多出一条控制记录。再按 `s` 恢复。
- [ ] 按 `+`、`-`：目标线挪动。按住上方向键不放：目标一格一格地走，不乱跳。
- [ ] 按 `1`–`5`：横轴的时间范围跟着换，图随即重画。
- [ ] 面板开着的时候，把守护进程停掉：一秒内提示行出现「取状态失败：…」，已有的图留着不动，再按键也只多一行提示。把守护进程重新拉起来：画面自己恢复。
- [ ] `q`、`Esc`、`Ctrl-C` 都能退出；退出后终端恢复正常（回显在，没有留在备用屏幕里）。
- [ ] 黑底与白底的终端里各看一遍：三条线分得清，目标线与刻度看得见，`[error]` 开头的事件是粗体红字。
- [ ] `cargo run -- tui > /tmp/out.txt`：不进面板，stderr 写着「stdout 不是终端」，退出码是 1。

## Task 39：网页数据逻辑与 CSV 导出

**Files:**
- Create: `web/model.mjs`、`web/csv.mjs`、`web/test/model.test.mjs`、`web/test/csv.test.mjs`

> 规格 §5.4：网页是纯静态 HTML + ES modules，没有 Node 构建链。能这样做的前提是数据逻辑不依赖 DOM——`model.mjs` 把 API 的 JSON 变成图要的列、把数值变成文字；`csv.mjs` 把一个区间的历史变成表格软件能打开的文本。两个文件都不碰 `window`、`document`，所以用 Node 自带的测试器就能测（执行约定第五条）。
>
> 文字与命令行、TUI 是同一套读法（Task 35 的 `fmt`：`1.5 GiB`、`3 分 05 秒`），三个界面看起来才像一个程序。

本任务两轮，十个步骤：先数据逻辑，再 CSV。

- [ ] **Step 1：写失败测试（数据逻辑）**

`web/test/model.test.mjs`：

```js
import test from "node:test";
import assert from "node:assert/strict";

import {
  DEFAULT_WINDOW,
  TARGET_RANGE,
  WINDOWS,
  cpuRows,
  formatAxisTime,
  formatBytes,
  formatDuration,
  formatPercent,
  formatTime,
  memoryRows,
  nextTarget,
  parseRange,
  toLocalInput,
  windowRange,
} from "../model.mjs";

test("windows match the tui keys and the default is fifteen minutes", () => {
  assert.deepEqual(WINDOWS.map((window) => window.id), ["min5", "min15", "hour1", "hour6", "day24"]);
  assert.deepEqual(WINDOWS.map((window) => window.ms), [300_000, 900_000, 3_600_000, 21_600_000, 86_400_000]);
  assert.equal(DEFAULT_WINDOW, "min15");
  assert.deepEqual(windowRange("hour1", 10_000_000), [6_400_000, 10_000_000]);
  // 认不得的窗口按默认的算
  assert.deepEqual(windowRange("nope", 10_000_000), windowRange("min15", 10_000_000));
});

test("a custom range needs two real times in order", () => {
  const from = new Date(2026, 11, 15, 9).getTime();
  const to = new Date(2026, 11, 15, 10).getTime();
  // 输入框给的是本地时间
  assert.deepEqual(parseRange("2026-12-15T09:00", "2026-12-15T10:00"), { ok: true, from, to });
  assert.deepEqual(parseRange("", "2026-12-15T10:00"), { ok: false, reason: "请把起始和结束时间都填上" });
  assert.deepEqual(parseRange("2026-12-15T10:00", "2026-12-15T09:00"), { ok: false, reason: "起始时间要早于结束时间" });
});

test("history becomes columns with resguard's own share added up", () => {
  const points = [
    { ts: 1_000, cpu_total: 30.5, cpu_min: 30, cpu_max: 31, mem_used: 2_000, load_worker: 3.5, load_holder: 0.5 },
    { ts: 2_000, cpu_total: 40, cpu_min: 40, cpu_max: 40, mem_used: 4_000, load_worker: 10, load_holder: 0 },
  ];
  assert.deepEqual(cpuRows(points), [
    [1_000, 2_000],
    [30.5, 40],
    [4, 10],
  ]);
  assert.deepEqual(memoryRows(points, 8_000), [
    [1_000, 2_000],
    [25, 50],
  ]);
  assert.deepEqual(memoryRows(points, 0), [[], []]);
});

test("bytes durations and percents read like the command line", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(1023), "1023 B");
  assert.equal(formatBytes(1_536), "1.5 KiB");
  assert.equal(formatBytes(3 * 2 ** 20), "3.0 MiB");
  assert.equal(formatBytes(2 ** 30 + 512 * 2 ** 20), "1.5 GiB");
  assert.equal(formatBytes(2 ** 40), "1.0 TiB");
  assert.equal(formatDuration(0), "0 秒");
  assert.equal(formatDuration(45_999), "45 秒");
  assert.equal(formatDuration(185_000), "3 分 05 秒");
  assert.equal(formatDuration(7_380_000), "2 小时 03 分");
  assert.equal(formatDuration(100_800_000), "1 天 4 小时");
  assert.equal(formatDuration(-5_000), "0 秒");
  assert.equal(formatPercent(30.04), "30.0%");
  assert.equal(formatPercent(31.26), "31.3%");
});

test("times are shown in local time and axis labels grow a date as the ticks spread out", () => {
  const ms = new Date(2026, 11, 15, 10, 5, 3).getTime();
  assert.equal(formatTime(ms), "2026-12-15 10:05:03");
  assert.equal(toLocalInput(ms), "2026-12-15T10:05");
  // 15 秒一个刻度：写出秒；1 分钟与 5 分钟：只写时分；30 分钟：带上日期；2 天：只有日期
  assert.equal(formatAxisTime(ms, 15_000), "10:05:03");
  assert.equal(formatAxisTime(ms, 60_000), "10:05");
  assert.equal(formatAxisTime(ms, 5 * 60_000), "10:05");
  assert.equal(formatAxisTime(ms, 30 * 60_000), "12-15 10:05");
  assert.equal(formatAxisTime(ms, 2 * 24 * 60 * 60_000), "12-15");
});

test("the target moves one percent and stops at the ends of its range", () => {
  assert.deepEqual(TARGET_RANGE, [1, 99]);
  assert.equal(nextTarget(30, 1), 31);
  assert.equal(nextTarget(30, -1), 29);
  assert.equal(nextTarget(99, 1), null);
  assert.equal(nextTarget(1, -1), null);
});
```

测试里涉及时间的断言都不依赖时区：本地时间用 `new Date(2026, 11, 15, …)` 构造，再格式化回本地时间；午夜的边界不碰。

- [ ] **Step 2：确认失败**

Run: `node --test web/test/model.test.mjs`

预期：`fail 1`，报 `Error [ERR_MODULE_NOT_FOUND]: Cannot find module '…/web/model.mjs'`——测试文件有了，被测的模块还没有。

- [ ] **Step 3：最小实现**

`web/model.mjs`：

```js
// 网页的数据逻辑：时间窗、历史点拆列、格式化。只做计算，不碰 DOM，能在 Node 里单独测。
// 字段名与 API 的 JSON 一致（子计划 3 的 `HistoryPointDto`、`StatusResponse`）。

/** 时间窗预设，与 TUI 的 `1`–`5` 一一对应（Task 36 的 `Window`）。 */
export const WINDOWS = [
  { id: "min5", label: "5 分钟", ms: 5 * 60_000 },
  { id: "min15", label: "15 分钟", ms: 15 * 60_000 },
  { id: "hour1", label: "1 小时", ms: 60 * 60_000 },
  { id: "hour6", label: "6 小时", ms: 6 * 60 * 60_000 },
  { id: "day24", label: "24 小时", ms: 24 * 60 * 60_000 },
];

/** 默认时间窗，与 TUI 相同。 */
export const DEFAULT_WINDOW = "min15";

/** 目标 CPU 百分比的可调范围，与守护进程的校验一致（`limits::TARGET_CPU`）。 */
export const TARGET_RANGE = [1, 99];

/** 一分钟。轴上刻度不到一分钟时要写出秒。 */
const MINUTE = 60_000;
/** 半小时。刻度不短于它时要写出日期。 */
const HALF_HOUR = 30 * MINUTE;
/** 一天。刻度不短于它时只写日期：隔这么远的两个刻度，时分是多余的。 */
const DAY = 24 * 60 * MINUTE;

const BYTE_UNITS = [
  ["TiB", 2 ** 40],
  ["GiB", 2 ** 30],
  ["MiB", 2 ** 20],
  ["KiB", 2 ** 10],
];

const pad = (part) => String(part).padStart(2, "0");

const windowById = (id) => WINDOWS.find((candidate) => candidate.id === id);

/** 某个时间窗现在对应的区间 `[from, to]`（Unix 毫秒）。认不得的 `id` 按默认窗算。 */
export function windowRange(id, now) {
  const wanted = windowById(id) ?? windowById(DEFAULT_WINDOW);
  return [now - wanted.ms, now];
}

/** 「起始」「结束」两个输入框的值（`datetime-local` 的格式，本地时间）→ 区间。填得不完整或有矛盾时给出原因。 */
export function parseRange(fromValue, toValue) {
  const from = new Date(fromValue).getTime();
  const to = new Date(toValue).getTime();
  if (!Number.isFinite(from) || !Number.isFinite(to)) return { ok: false, reason: "请把起始和结束时间都填上" };
  if (from >= to) return { ok: false, reason: "起始时间要早于结束时间" };
  return { ok: true, from, to };
}

/** 历史点 → uPlot 的列式数据 `[时间, 整机 CPU %, ResGuard 自身 %]`。自身贡献 = worker + holder（定案 H2）。 */
export function cpuRows(points) {
  return [
    points.map((point) => point.ts),
    points.map((point) => point.cpu_total),
    points.map((point) => point.load_worker + point.load_holder),
  ];
}

/** 历史点 → `[时间, 已用内存 %]`。还不知道内存总量时没有可画的。 */
export function memoryRows(points, memTotal) {
  if (!(memTotal > 0)) return [[], []];
  return [points.map((point) => point.ts), points.map((point) => (100 * point.mem_used) / memTotal)];
}

/** 字节数：够上一级就换单位，留一位小数。与命令行、TUI 同一种读法。 */
export function formatBytes(bytes) {
  const unit = BYTE_UNITS.find(([_, size]) => bytes >= size);
  if (!unit) return `${bytes} B`;
  return `${(bytes / unit[1]).toFixed(1)} ${unit[0]}`;
}

/** 时长，读起来像钟表：`45 秒`、`3 分 05 秒`、`2 小时 03 分`、`1 天 4 小时`。 */
export function formatDuration(ms) {
  const total = Math.max(0, Math.floor(ms / 1000));
  const days = Math.floor(total / 86_400);
  const hours = Math.floor((total % 86_400) / 3_600);
  const minutes = Math.floor((total % 3_600) / 60);
  const seconds = total % 60;
  if (days > 0) return `${days} 天 ${hours} 小时`;
  if (hours > 0) return `${hours} 小时 ${pad(minutes)} 分`;
  if (minutes > 0) return `${minutes} 分 ${pad(seconds)} 秒`;
  return `${seconds} 秒`;
}

/** 百分比，一位小数。 */
export function formatPercent(value) {
  return `${value.toFixed(1)}%`;
}

/** 本地时间 `YYYY-MM-DD HH:MM:SS`，与命令行输出一致。 */
export function formatTime(ms) {
  const date = new Date(ms);
  return `${toLocalInput(ms).slice(0, 10)} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/** `datetime-local` 输入框要的格式：`YYYY-MM-DDTHH:mm`，本地时间。 */
export function toLocalInput(ms) {
  const date = new Date(ms);
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/**
 * 横轴刻度上的时间，本地时间。写多细看相邻两个刻度隔多久（`stepMs`）：
 * 不到一分钟写出秒，不到半小时只写时分，不到一天带上日期，再长只写日期。
 */
export function formatAxisTime(ms, stepMs) {
  const date = new Date(ms);
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  if (stepMs < MINUTE) return `${time}:${pad(date.getSeconds())}`;
  if (stepMs < HALF_HOUR) return time;
  const day = toLocalInput(ms).slice(5, 10);
  return stepMs < DAY ? `${day} ${time}` : day;
}

/** 目标挪一步（一个百分点）。已经到边上时返回 `null`：按钮这时应该是灰的。 */
export function nextTarget(target, step) {
  const [min, max] = TARGET_RANGE;
  const nudged = Math.min(max, Math.max(min, target + step));
  return nudged === target ? null : nudged;
}
```

- [ ] **Step 4：确认通过**

Run: `node --test web/test/model.test.mjs`

预期：6 行 `✔`，末尾 `tests 6`、`pass 6`、`fail 0`。

- [ ] **Step 5：提交**

```bash
git add web/model.mjs web/test/model.test.mjs
git commit -m "feat: 网页数据逻辑"
```

- [ ] **Step 6：写失败测试（CSV）**

`web/test/csv.test.mjs`：

```js
import test from "node:test";
import assert from "node:assert/strict";

import { csvField, exportFileName, historyCsv } from "../csv.mjs";

const HEADER = "时间（UTC）,整机 CPU %,整机 CPU 最低 %,整机 CPU 最高 %,已用内存（字节）,worker 贡献 %,holder 贡献 %";

const point = (ts, cpu) => ({ ts, cpu_total: cpu, cpu_min: cpu, cpu_max: cpu, mem_used: 1024, load_worker: 2.5, load_holder: 0.1 });

test("history is exported oldest first with a bom and crlf line ends", () => {
  // 时间用 UTC 构造：这个测试在哪个时区跑都一样
  const csv = historyCsv([point(Date.UTC(2026, 11, 15, 10, 1), 31.2), point(Date.UTC(2026, 11, 15, 10), 30)]);
  assert.equal(
    csv,
    ["\uFEFF" + HEADER, "2026-12-15T10:00:00.000Z,30,30,30,1024,2.5,0.1", "2026-12-15T10:01:00.000Z,31.2,31.2,31.2,1024,2.5,0.1"].join("\r\n") + "\r\n",
  );
});

test("a field with a comma a quote or a newline is quoted", () => {
  assert.equal(csvField(30), "30");
  assert.equal(csvField("a,b"), '"a,b"');
  assert.equal(csvField('说 "你好"'), '"说 ""你好"""');
  assert.equal(csvField("两\n行"), '"两\n行"');
});

test("an empty range is only a header and the file name carries the range", () => {
  assert.equal(historyCsv([]), `\uFEFF${HEADER}\r\n`);
  assert.equal(exportFileName(new Date(2026, 11, 15, 9).getTime(), new Date(2026, 11, 15, 10).getTime()), "resguard-20261215-0900_20261215-1000.csv");
});
```

`\uFEFF` 是 UTF-8 BOM 的转义写法，照着敲这六个字符——**不要往文件里粘一个看不见的 BOM 字符**，那种东西在差异里看不出来，删的时候也没人发现。

- [ ] **Step 7：确认失败**

Run: `node --test web/test/csv.test.mjs`

预期：`fail 1`，报 `ERR_MODULE_NOT_FOUND`，找不到 `web/csv.mjs`。

- [ ] **Step 8：最小实现**

`web/csv.mjs`：

```js
// CSV 导出（规格 §5.4）：把一个区间的历史点写成表格软件能直接打开的文本。
// 数值保持原值、时间写成 UTC——导出的东西是拿来做事后分析的，不能带着显示用的舍入。

/** 表头。字段的顺序与 `HistoryPointDto` 一致。 */
const HEADER = ["时间（UTC）", "整机 CPU %", "整机 CPU 最低 %", "整机 CPU 最高 %", "已用内存（字节）", "worker 贡献 %", "holder 贡献 %"];

const pad = (part) => String(part).padStart(2, "0");

/** 一个字段：带逗号、引号或换行时用引号包起来，引号本身写成两个（RFC 4180）。 */
export function csvField(value) {
  const text = String(value);
  return /[",\r\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

/** 文件名里的时间戳：`YYYYMMDD-HHmm`，本地时间。 */
function stamp(ms) {
  const date = new Date(ms);
  return `${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}-${pad(date.getHours())}${pad(date.getMinutes())}`;
}

/** 导出文件的名字：带上区间，两次导出不会互相覆盖。 */
export function exportFileName(from, to) {
  return `resguard-${stamp(from)}_${stamp(to)}.csv`;
}

/** 历史点 → CSV 文本：UTF-8 BOM（Excel 靠它认出 UTF-8）、CRLF 行尾、按时间从早到晚。 */
export function historyCsv(points) {
  const rows = [...points]
    .sort((a, b) => a.ts - b.ts)
    .map((point) => [new Date(point.ts).toISOString(), point.cpu_total, point.cpu_min, point.cpu_max, point.mem_used, point.load_worker, point.load_holder]);
  return `\uFEFF${[HEADER, ...rows].map((row) => row.map(csvField).join(",")).join("\r\n")}\r\n`;
}
```

- [ ] **Step 9：确认通过**

Run: `node --test web/test/model.test.mjs web/test/csv.test.mjs`

预期：`tests 9`、`pass 9`、`fail 0`。

- [ ] **Step 10：提交**

```bash
git add web/csv.mjs web/test/csv.test.mjs
git commit -m "feat: 历史数据导出 CSV"
```

## Task 40：趋势图、各核条与 uPlot（vendoring）

**Files:**
- Create: `web/dom.mjs`、`web/chart.mjs`、`web/cores.mjs`、`web/test/chart.test.mjs`
- Create（从发布包原样复制，不手写）: `web/vendor/uplot.iife.min.js`、`web/vendor/uplot.min.css`、`web/vendor/LICENSE.uplot`

> 规格 §5.4 点名用 vendored 的 uPlot（MIT，约 50 KB）。三个文件从 npm 的发布包里原样复制进仓库，不走 npm、不留构建链；校验值写进测试，谁手改了 `web/vendor/` 下的东西，测试立刻红。
>
> uPlot 的接口在写这份计划时对照 1.6.32 的源码核实过，执行时仍以浏览器为准。有三处容易踩，先说在前面：
>
> - **时间戳是毫秒**。uPlot 默认把横轴当秒（它的 `ms` 选项默认是 `1e-3`），不写 `ms: 1` 的话刻度全错。
> - **刻度文字要自己写，而且只能是字符串**。uPlot 自带的横轴文字是英文格式（`Feb 29 12:56`），时间本身已经是当地的；`values` 回调只认字符串数组（它拿到什么就画什么），给对象会画出一排 `[object Object]`。
> - **画布上认不了 CSS 变量**。颜色、字体由调用方传具体的值进来（Task 42 的 `app.mjs` 从样式表读）。
>
> 带子与目标线不在数据里，是两个钩子画的：`drawAxes` 在轴画完、数据线还没画时触发，带子垫在线下面；`draw` 在全部画完之后触发，目标线压在最上面。

本任务两轮，十个步骤：先图，再各核条。

- [ ] **Step 1：写失败测试（图）**

`web/test/chart.test.mjs`：

```js
import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

import { CHART_HEIGHT, chartOptions, dashedLine, fillBand, pointerInFrame, tooltipPosition } from "../chart.mjs";

/** `web/vendor/` 下两个运行时文件：uPlot 1.6.32 发布包里的原样，不许手改（执行约定第七条）。 */
const VENDOR = [
  ["uplot.iife.min.js", "19c8d4c6ad88929a79f4ae49d6f7161566dfd0ba3d15cc495e974f787eb78f1f"],
  ["uplot.min.css", "df630c6a8d6f8eeaff264b50f73ce5b114f646ffd9a0bb74f049b0a00135fa04"],
];

/** 假的 uPlot 实例：画布上的每个调用、每次赋值都记下来。纵轴 0 在图区底（y = 100），100 在顶（y = 0）。 */
function fakePlot() {
  const calls = [];
  const ctx = new Proxy(
    {},
    {
      get: (_target, name) => (...args) => {
        calls.push([name, ...args]);
      },
      set: (_target, name, value) => {
        calls.push([name, value]);
        return true;
      },
    },
  );
  const u = {
    ctx,
    bbox: { left: 10, top: 5, width: 200, height: 100 },
    valToPos: (value) => 100 - value,
    cursor: { left: 60, top: 70 },
  };
  return { u, calls };
}

const spec = {
  width: 800,
  height: CHART_HEIGHT,
  from: 0,
  to: 900_000,
  band: () => ({ target: 30, low: 25, high: 35 }),
  reference: "#666666",
  grid: "#e7e7e7",
  axis: "#c2c2c2",
  surface: "#ffffff",
  pxRatio: 2,
};
const series = [
  { label: "整机", color: "#257de0", format: (value) => `${value}%` },
  { label: "ResGuard 自身", color: "#f47230", format: (value) => `${value}%` },
];

test("the vendored uplot files are exactly the published ones", () => {
  for (const [name, sha256] of VENDOR) {
    const bytes = readFileSync(new URL(`../vendor/${name}`, import.meta.url));
    assert.equal(createHash("sha256").update(bytes).digest("hex"), sha256, `${name} 与 uPlot 1.6.32 发布包里的不一致`);
  }
});

test("options pin both axes and draw each series in its own color", () => {
  const onCursor = () => {};
  const options = chartOptions({ ...spec, series, onCursor });
  // 时间戳是毫秒：uPlot 默认按秒理解横轴
  assert.equal(options.ms, 1);
  assert.deepEqual(options.scales, { x: { min: 0, max: 900_000 }, y: { range: [0, 100] } });
  assert.equal(options.legend.show, false);
  assert.deepEqual(options.series, [
    { label: "时间" },
    { label: "整机", stroke: "#257de0", width: 2, points: { show: false } },
    { label: "ResGuard 自身", stroke: "#f47230", width: 2, points: { show: false } },
  ]);
  // 拖动不缩放；指针有落点、没有十字线
  assert.deepEqual(options.cursor.drag, { setScale: false, x: false, y: false });
  assert.deepEqual([options.cursor.show, options.cursor.x, options.cursor.y, options.cursor.points.show], [true, false, false, true]);
  assert.deepEqual(options.hooks.setCursor, [onCursor]);
});

test("the band lies under the lines and the target is a dashed line on top", () => {
  const { hooks } = chartOptions({ ...spec, series, onCursor: () => {} });
  const band = fakePlot();
  hooks.drawAxes[0](band.u);
  assert.deepEqual(band.calls, [
    ["fillStyle", "rgba(102, 102, 102, 0.12)"],
    ["fillRect", 10, 65, 200, 10],
  ]);
  const line = fakePlot();
  hooks.draw[0](line.u);
  assert.deepEqual(line.calls, [
    ["strokeStyle", "#666666"],
    ["lineWidth", 3],
    ["setLineDash", [10, 8]],
    ["beginPath"],
    ["moveTo", 10, 70],
    ["lineTo", 210, 70],
    ["stroke"],
    ["setLineDash", []],
  ]);
  // 还没有状态时两样都不画
  const bare = fakePlot();
  const { hooks: none } = chartOptions({ ...spec, series, band: () => null, onCursor: () => {} });
  none.drawAxes[0](bare.u);
  none.draw[0](bare.u);
  assert.deepEqual(bare.calls, []);
});

test("axis labels are strings: local times that grow seconds or a date as the ticks ask", () => {
  const { axes } = chartOptions({ ...spec, series, onCursor: () => {} });
  const ms = new Date(2026, 11, 15, 10, 5, 3).getTime();
  // uPlot 拿到什么就画什么（`"" + val`）：给对象会画出一排 `[object Object]`
  const labels = (stepMs) => axes[0].values(null, [ms, ms + stepMs], 0, 60, stepMs);
  assert.deepEqual(labels(15_000), ["10:05:03", "10:05:18"]);
  assert.deepEqual(labels(60_000), ["10:05", "10:06"]);
  assert.deepEqual(labels(1_800_000), ["12-15 10:05", "12-15 10:35"]);
  assert.deepEqual(axes[1].values(null, [0, 50, 100], 1, 60, 50), ["0%", "50%", "100%"]);
  // 5 分钟的时间窗在宽屏上刻度只有十几秒：刻度之间要留得下带秒的时刻
  assert.equal(axes[0].space, 64);
});

test("the tooltip sits beside the pointer and stays inside the frame", () => {
  const frame = { width: 600, height: 240 };
  const tip = { width: 120, height: 60 };
  // 默认在指针右边，上下居中
  assert.deepEqual(tooltipPosition(frame, tip, { left: 100, top: 120 }), { left: 112, top: 90 });
  // 右边放不下：挪到左边
  assert.deepEqual(tooltipPosition(frame, tip, { left: 550, top: 120 }), { left: 418, top: 90 });
  // 贴着上下边：夹回图框之内
  assert.deepEqual(tooltipPosition(frame, tip, { left: 100, top: 10 }), { left: 112, top: 0 });
  assert.deepEqual(tooltipPosition(frame, tip, { left: 100, top: 235 }), { left: 112, top: 180 });
  // 图框比提示框还窄：贴着左边放，不出框
  assert.deepEqual(tooltipPosition({ width: 100, height: 240 }, tip, { left: 10, top: 120 }), { left: 0, top: 90 });
  // uPlot 的指针坐标相对绘图区：加上绘图区在图框里的偏移
  const { u } = fakePlot();
  assert.deepEqual(pointerInFrame(u, 2), { left: 65, top: 72.5 });
});
```

测试不碰浏览器：`chartOptions` 只造一个配置对象，两个钩子直接拿假的 uPlot 调，画布上的调用被 `Proxy` 记进数组，断言看的是数组。`mountChart` 要真的 DOM，不在 Node 里测——它由 Task 43 的集成测试与人工检查兜底。

- [ ] **Step 2：确认失败**

Run: `node --test web/test/chart.test.mjs`

预期：`fail 1`，报 `Error [ERR_MODULE_NOT_FOUND]: Cannot find module '…/web/chart.mjs'`。

- [ ] **Step 3：引入 uPlot，写最小实现**

先引入 uPlot。在仓库根目录执行（`mktemp -d` 建一个空目录放下载的包，用完即弃；不装 npm）：

```bash
work=$(mktemp -d)
curl -fsSL -o "$work/uplot.tgz" https://registry.npmjs.org/uplot/-/uplot-1.6.32.tgz
echo "c800a63b432bad692d6d746f44f0882aa73a49ae  $work/uplot.tgz" | shasum -a 1 -c -
```

预期最后一行是 `<临时目录>/uplot.tgz: OK`。报 `FAILED` 就停下来，不要继续：发布的包和计划核对时不是同一个了，先把新的校验值核对清楚、改过这份计划再往下做。

```bash
mkdir -p "$work/out"
tar -xzf "$work/uplot.tgz" -C "$work/out" package/dist/uPlot.iife.min.js package/dist/uPlot.min.css package/LICENSE
mkdir -p web/vendor
cp "$work/out/package/dist/uPlot.iife.min.js" "$work/out/package/dist/uPlot.min.css" web/vendor/
cp "$work/out/package/LICENSE" web/vendor/LICENSE.uplot
```

> 勘误（2026-12-16，总览 E-96）：上面这条 `cp` 原样保留了发布包里的文件名（`uPlot.iife.min.js`、`uPlot.min.css`，大写 P），落盘的名字与本任务 Create 清单及下方排错注记写明的小写名相悖；macOS 大小写不敏感的文件系统查得到，Linux（产品主平台）上页面取不到图表库与样式（GET /vendor/uplot.iife.min.js 404，CI test 与 coverage 同因）。复制时按 Create 清单改名：`cp …/uPlot.iife.min.js web/vendor/uplot.iife.min.js`（css 同理）。实现已 `git mv` 为小写（内容与 sha256 不变），并在 resguard-api 的 web 模块补了按嵌入键名逐字符比对的回归测试。

三个文件都不要打开来改。`LICENSE.uplot` 是 MIT 许可证原文，Task 49 的第三方声明会提到它。

先写 `web/dom.mjs`——造元素的小工具。整个网页只有这一个文件调用 `document.createElement`；文字一律经 `textContent` 写进去，因为事件消息来自守护进程，不能当成 HTML 来解释：

```js
// 造页面元素的小工具。整个网页只有这里调用 `document.createElement`。
// 文字一律经 `textContent` 写进去：事件消息是守护进程给的，不能当成 HTML 来解释。

/**
 * 一个元素。
 * @param string tag       标签名
 * @param string className 类名；不需要就传空字符串
 * @param string? text     文字；没有就是 `null`
 * @param Node[] children  子元素，按顺序接在后面；`null` 与 `undefined` 会被跳过
 */
export function el(tag, className, text, ...children) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  node.append(...children.filter((child) => child != null));
  return node;
}

/** 按名字取页面里的元素。名字写错了在这里就抛，比悄悄拿到一个 `null`、随后在别处报错强。 */
export function byId(id) {
  const node = document.getElementById(id);
  if (!node) throw new Error(`页面里没有 id 为 ${id} 的元素`);
  return node;
}
```

`byId` 本任务还用不上（Task 42 的 `app.mjs` 用），现在一起写下，省得回头再动这个文件。

然后 `web/chart.mjs`：

```js
// 趋势图（uPlot 1.6.32，由 index.html 当普通脚本先加载，全局是 `window.uPlot`）。
// 画布上认不了 CSS 变量，颜色和字体都由调用方传具体的值进来（app 从样式表读出来）。
// `chartOptions`、`fillBand`、`dashedLine`、`withAlpha`、`pointerInFrame`、`tooltipPosition` 只做计算，能在 Node 里测；
// 碰 DOM 的只有 `mountChart`。

import { el } from "./dom.mjs";
import { formatAxisTime, formatTime } from "./model.mjs";

/** 字体栈。与样式表里的正文相同，但画布上只能写死。 */
const FONT_STACK = `system-ui, -apple-system, "Segoe UI", sans-serif`;
/** 轴上刻度文字的字号（CSS 像素）。uPlot 的默认值是 6px，太小。 */
const AXIS_FONT = `11px ${FONT_STACK}`;
/** 横轴留出的高度、纵轴留出的宽度（CSS 像素）：放得下一行刻度文字。 */
const X_AXIS_HEIGHT = 24;
const Y_AXIS_WIDTH = 40;
/** 横轴两个刻度之间至少隔这么宽（CSS 像素）：放得下 `HH:MM:SS`，相邻的刻度文字不贴在一起。 */
const X_TICK_SPACE = 64;

/** 数据线宽、目标线线宽与虚线（CSS 像素）。 */
const LINE_WIDTH = 2;
const REFERENCE_WIDTH = 1.5;
const REFERENCE_DASH = [5, 4];
/** 死区带的不透明度。 */
const BAND_ALPHA = 0.12;
/** 指针到提示框的间距（CSS 像素）。 */
const TOOLTIP_GAP = 12;

/** 图的高（CSS 像素）。宽跟着容器走。 */
export const CHART_HEIGHT = 260;

/**
 * 横轴刻度的文字。uPlot 按整点取刻度、按本地时间对齐；自带的文字是英文格式（`Feb 29 12:56`），
 * 所以自己写。它要的是字符串数组，第 i 个对应第 i 个刻度。
 */
function timeLabels(_u, ticks, _axisIndex, _space, stepMs) {
  return ticks.map((ts) => formatAxisTime(ts, stepMs));
}

/** 纵轴刻度的文字。 */
function percentLabels(_u, ticks) {
  return ticks.map((value) => `${value}%`);
}

/** `#rrggbb` → `rgba(r, g, b, a)`：半透明的带子要用墨色的分量。 */
export function withAlpha(hex, alpha) {
  const [red, green, blue] = [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16));
  return `rgba(${red}, ${green}, ${blue}, ${alpha})`;
}

/**
 * uPlot 的配置：横轴固定在 `[from, to]`，纵轴固定 0–100%，不要 uPlot 自带的图例（页面自己画成文字）。
 *
 * @param object spec
 * @param number spec.width      画布宽（CSS 像素）
 * @param number spec.height     画布高（CSS 像素）
 * @param number spec.from       区间起点（Unix 毫秒）
 * @param number spec.to         区间终点
 * @param {{ label: string, color: string, format: (value: number) => string }[]} spec.series
 *   数据线，数组顺序就是画的先后；`format` 用在提示框里
 * @param {() => ({ target: number, low: number, high: number } | null)} spec.band
 *   目标线与死区带。每次重画时现问一次——目标是会改的
 * @param {string} spec.reference 目标线与死区带的墨色（`#rrggbb`）
 * @param {string} spec.grid     网格线颜色
 * @param {string} spec.axis     轴线与刻度文字的颜色
 * @param {string} spec.surface  图面颜色：指针落点的一圈留白
 * @param {number} spec.pxRatio  设备像素比（`uPlot.pxRatio`）
 * @param {(u: object) => void} spec.onCursor 指针移动时的回调
 */
export function chartOptions(spec) {
  const { width, height, from, to, series, band, reference, grid, axis, surface, pxRatio, onCursor } = spec;
  return {
    width,
    height,
    // 时间戳是毫秒。uPlot 默认按秒理解横轴，不注明的话刻度全错
    ms: 1,
    legend: { show: false },
    scales: { x: { min: from, max: to }, y: { range: [0, 100] } },
    axes: [
      { stroke: axis, grid: { show: false }, ticks: { show: false }, font: AXIS_FONT, size: X_AXIS_HEIGHT, space: X_TICK_SPACE, values: timeLabels },
      { stroke: axis, grid: { stroke: grid, width: 1 }, ticks: { show: false }, font: AXIS_FONT, size: Y_AXIS_WIDTH, values: percentLabels },
    ],
    // 第一项是横轴自己的说明，uPlot 的惯例
    series: [{ label: "时间" }, ...series.map(({ label, color }) => ({ label, stroke: color, width: LINE_WIDTH, points: { show: false } }))],
    cursor: {
      show: true,
      // 十字线不要：时间与读数都写在提示框里
      x: false,
      y: false,
      // 落点是一个空心的圆：停在哪个时刻、压着哪条线，一眼看得出
      points: { show: true, size: 8, width: 2, stroke: surface },
      // 拖动不缩放：区间由页面上方的预设与输入框决定
      drag: { setScale: false, x: false, y: false },
    },
    hooks: {
      // 轴画完、数据线还没画：带子垫在线的下面
      drawAxes: [(u) => fillBand(u, band(), reference)],
      // 全部画完：目标线压在最上面
      draw: [(u) => dashedLine(u, band()?.target ?? null, reference, pxRatio)],
      setCursor: [onCursor],
    },
  };
}

/** 死区带：垫在数据线下面的浅色横带。`band` 为空（还没拿到状态）就什么都不画。
 * uPlot 的画布坐标是设备像素，`bbox` 与 `valToPos(…, true)` 给的就是。 */
export function fillBand(u, band, color) {
  if (!band) return;
  const { ctx, bbox } = u;
  const top = u.valToPos(band.high, "y", true);
  const bottom = u.valToPos(band.low, "y", true);
  ctx.fillStyle = withAlpha(color, BAND_ALPHA);
  ctx.fillRect(bbox.left, top, bbox.width, bottom - top);
}

/** 目标线：横贯图区的虚线。线宽与虚线按设备像素比放大。`value` 为空就不画。 */
export function dashedLine(u, value, color, pxRatio) {
  if (value == null) return;
  const { ctx, bbox } = u;
  const y = u.valToPos(value, "y", true);
  ctx.strokeStyle = color;
  ctx.lineWidth = REFERENCE_WIDTH * pxRatio;
  ctx.setLineDash(REFERENCE_DASH.map((length) => length * pxRatio));
  ctx.beginPath();
  ctx.moveTo(bbox.left, y);
  ctx.lineTo(bbox.left + bbox.width, y);
  ctx.stroke();
  ctx.setLineDash([]);
}

/** 指针在图框里的位置（CSS 像素）。uPlot 的 `cursor.left` / `top` 是相对绘图区的，要加上绘图区在图框里的偏移。 */
export function pointerInFrame(u, pxRatio) {
  return { left: u.cursor.left + u.bbox.left / pxRatio, top: u.cursor.top + u.bbox.top / pxRatio };
}

/**
 * 提示框的位置：默认在指针右边，右边放不下就挪到左边；上下夹在图框之内。
 * 全部是相对图框的 CSS 像素。
 */
export function tooltipPosition(frame, tip, pointer) {
  const fitsRight = pointer.left + TOOLTIP_GAP + tip.width <= frame.width;
  const wanted = fitsRight ? pointer.left + TOOLTIP_GAP : pointer.left - TOOLTIP_GAP - tip.width;
  return {
    left: Math.max(0, wanted),
    top: Math.max(0, Math.min(frame.height - tip.height, pointer.top - tip.height / 2)),
  };
}

/** 提示框里的一行。`color` 有值时行首加一个小色块：文字是正文色，线的归属靠色块。 */
function tooltipLine(text, color) {
  if (!color) return el("div", "tooltip-line", text);
  const swatch = el("span", "swatch");
  swatch.style.backgroundColor = color;
  return el("div", "tooltip-line", null, swatch, text);
}

/** 指针离开绘图区就藏起来；停在上面就报出时间与每条线的读数。 */
function showTooltip(u, tooltip, series, pxRatio) {
  const index = u.cursor.idx;
  if (index == null) {
    tooltip.hidden = true;
    return;
  }
  tooltip.replaceChildren(
    tooltipLine(formatTime(u.data[0][index])),
    ...series.map((entry, i) => tooltipLine(`${entry.label}  ${entry.format(u.data[i + 1][index])}`, entry.color)),
  );
  tooltip.hidden = false;
  const frame = tooltip.parentElement;
  const { left, top } = tooltipPosition(
    { width: frame.clientWidth, height: frame.clientHeight },
    { width: tooltip.offsetWidth, height: tooltip.offsetHeight },
    pointerInFrame(u, pxRatio),
  );
  tooltip.style.left = `${left}px`;
  tooltip.style.top = `${top}px`;
}

/**
 * 在 `frame` 里建一张图，返回两个操作：`show(from, to, data)` 换区间与数据，`destroy()` 拆掉。
 *
 * @param HTMLElement frame   图的容器（宽随页面变）
 * @param HTMLElement tooltip 提示框：与 `frame` 并列，放在同一个定位容器里（位置按它算）
 * @param object spec         `chartOptions` 的参数，`width`、`height`、`pxRatio`、`onCursor` 除外
 */
export function mountChart(frame, tooltip, spec) {
  const pxRatio = window.uPlot.pxRatio;
  const options = chartOptions({
    ...spec,
    pxRatio,
    width: frame.clientWidth,
    height: CHART_HEIGHT,
    onCursor: (u) => showTooltip(u, tooltip, spec.series, pxRatio),
  });
  // 先给一份空数据：图要等几秒才有第一批，容器里得先有东西撑着
  const chart = new window.uPlot(options, spec.series.map(() => []), frame);
  return {
    show(from, to, data) {
      // 三步并成一次重画
      chart.batch((u) => {
        u.setSize({ width: frame.clientWidth, height: CHART_HEIGHT });
        u.setScale("x", { min: from, max: to });
        u.setData(data, false);
      });
    },
    destroy: () => chart.destroy(),
  };
}
```

- [ ] **Step 4：确认通过**

Run: `node --test web/test/chart.test.mjs`

预期：`tests 5`、`pass 5`、`fail 0`。

哪个失败先看：

- `the_vendored_*` 报 `ENOENT`：Step 3 的复制没做，或文件名的大小写不对（是 `uplot.iife.min.js`，发布包里叫 `uPlot.iife.min.js`）。报「不一致」：有人手改了 `web/vendor/`，重新复制。
- 报 `ERR_MODULE_NOT_FOUND`、缺的是 `web/dom.mjs`：Step 3 开头的 `dom.mjs` 没写。缺的不是它而是别的名字：多半是 `chart.mjs` 顶上 `import` 的名字与 Task 39 导出的对不上（`formatAxisTime`、`formatTime`）。

- [ ] **Step 5：提交**

```bash
git add web/dom.mjs web/chart.mjs web/vendor web/test/chart.test.mjs
git commit -m "feat: 网页趋势图"
```

- [ ] **Step 6：写失败测试（各核条）**

`web/test/chart.test.mjs`：`chart.mjs` 那行 `import` 之下加一行，文件末尾追加一个测试。

```js
import { coresTitle, meters } from "../cores.mjs";
```

```js
test("every core gets a whole-number percent inside zero to one hundred", () => {
  assert.deepEqual(
    meters([0, 12.4, 99.6, 150, -3]),
    [
      { index: 0, percent: 0 },
      { index: 1, percent: 12 },
      { index: 2, percent: 100 },
      { index: 3, percent: 100 },
      { index: 4, percent: 0 },
    ],
  );
  assert.deepEqual(meters([]), []);
  assert.equal(coresTitle([1, 2, 3]), "各核 CPU（3 个）");
});
```

- [ ] **Step 7：确认失败**

Run: `node --test web/test/chart.test.mjs`

预期：`fail 1`，报 `ERR_MODULE_NOT_FOUND`，找不到 `web/cores.mjs`。

- [ ] **Step 8：最小实现**

`web/cores.mjs`：

```js
// 各核负载：把每个核的占用变成一条进度条。算的只有 `meters` 与 `coresTitle`；碰 DOM 的只有 `renderCores`。

import { el } from "./dom.mjs";

/** 每个核的读数：整数百分比，夹在 0–100。 */
export function meters(cores) {
  return cores.map((value, index) => ({ index, percent: Math.round(Math.min(100, Math.max(0, value))) }));
}

/** 小节的标题：`各核 CPU（8 个）`。 */
export function coresTitle(cores) {
  return `各核 CPU（${cores.length} 个）`;
}

/** 一条：`核 3 [▓▓▓░░] 75%`。读数写进 ARIA 属性，读屏软件读得出读数。 */
function meter(index, percent) {
  const fill = el("span", "meter-fill");
  fill.style.width = `${percent}%`;
  const item = el("li", "meter", null, el("span", "meter-name", `核 ${index}`), el("span", "meter-track", null, fill), el("span", "meter-value", `${percent}%`));
  item.setAttribute("role", "meter");
  item.setAttribute("aria-valuemin", "0");
  item.setAttribute("aria-valuemax", "100");
  item.setAttribute("aria-valuenow", String(percent));
  item.setAttribute("aria-label", `核 ${index}：${percent}%`);
  return item;
}

/** 画到 `list` 上：每个核一条。 */
export function renderCores(list, cores) {
  list.replaceChildren(...meters(cores).map(({ index, percent }) => meter(index, percent)));
}
```

- [ ] **Step 9：确认通过**

Run: `node --test web/test/model.test.mjs web/test/csv.test.mjs web/test/chart.test.mjs`

预期：`tests 15`、`pass 15`、`fail 0`。

- [ ] **Step 10：提交**

```bash
git add web/cores.mjs web/test/chart.test.mjs
git commit -m "feat: 网页各核负载"
```

## Task 41：网页接口封装与面板文字

**Files:**
- Create: `web/api.mjs`、`web/latest.mjs`、`web/test/api.test.mjs`、`web/test/latest.test.mjs`
- Create: `web/view.mjs`、`web/test/view.test.mjs`

> 把「算」的部分先做完，Task 42 就只剩下接线。三个文件各管一件事：
>
> - `api.mjs` 只管发请求、认错误，不碰页面。守护进程的 400 里带着字段名，错误就写成 `control.target_cpu：必须在 1–99 之间`，原样给看页面的人。
> - `latest.mjs` 是一个小闸门。状态每秒取一次，上一次还没回来、下一次已经发出去了，是常有的事：晚回来的旧应答不能盖住新数据，旧请求的失败也不该盖住新请求的结果。
> - `view.mjs` 把状态、历史、事件变成面板上的文字与表格。前面全是纯函数，画到页面上的只有最后四个函数。文字与 TUI 说的是同一套话（规格 §5.4「功能与 TUI 对等」）：同一份状态，两边读出同样的句子。

本任务两轮，十个步骤：先接口与闸门，再面板文字。

- [ ] **Step 1：写失败测试（接口与闸门）**

`web/test/api.test.mjs`：

```js
import test, { afterEach } from "node:test";
import assert from "node:assert/strict";

import { ApiError, getEvents, getHistory, getStatus, setControl } from "../api.mjs";

/** 把 `fetch` 换成假的：记下每次调用，按 `reply` 应答。给回来的数组里是被调用的顺序。 */
function stubFetch(reply) {
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push({ url, init });
    return reply(url, init);
  };
  return calls;
}

const jsonResponse = (status, body) => new Response(JSON.stringify(body), { status });

afterEach(() => {
  delete globalThis.fetch;
});

test("each call hits its own route with the right method", async () => {
  const calls = stubFetch(() => jsonResponse(200, {}));
  await getStatus();
  await getHistory(1_000, 2_000);
  await getEvents(50);
  await setControl({ target_cpu: 35 });
  assert.deepEqual(
    calls.map(({ url, init }) => [init?.method ?? "GET", url]),
    [
      ["GET", "/api/status"],
      ["GET", "/api/history?from=1000&to=2000"],
      ["GET", "/api/events?limit=50"],
      ["PUT", "/api/control"],
    ],
  );
  assert.deepEqual(JSON.parse(calls[3].init.body), { target_cpu: 35 });
  assert.equal(calls[3].init.headers["Content-Type"], "application/json");
});

test("a rejection names the field the daemon named", async () => {
  stubFetch(() => jsonResponse(400, { code: "invalid_request", message: "必须在 1–99 之间", field: "control.target_cpu" }));
  await assert.rejects(
    setControl({ target_cpu: 100 }),
    (error) => {
      assert.ok(error instanceof ApiError);
      assert.equal(error.status, 400);
      assert.equal(error.message, "control.target_cpu：必须在 1–99 之间");
      return true;
    },
  );
  // 没点字段名的错误：原话转述
  stubFetch(() => jsonResponse(503, { code: "store_unavailable", message: "存储降级中" }));
  await assert.rejects(getHistory(0, 1), { message: "存储降级中" });
});

test("a port that answers something else, an empty error and a port nobody answers are told apart", async () => {
  // 别的程序占着这个端口
  stubFetch(() => new Response("<html>不是 ResGuard</html>", { status: 200 }));
  await assert.rejects(getStatus(), { message: "应答不是 JSON：这个端口上跑的不是 ResGuard？" });
  // 没有正文的错误：只剩状态码可说
  stubFetch(() => new Response("", { status: 502 }));
  await assert.rejects(getStatus(), { message: "HTTP 502" });
  // 根本连不上
  stubFetch(() => {
    throw new TypeError("Failed to fetch");
  });
  await assert.rejects(getStatus(), { message: "连不上守护进程（Failed to fetch）。HTTP 接口开着吗？" });
});
```

`web/test/latest.test.mjs`：

```js
import test from "node:test";
import assert from "node:assert/strict";

import { latestRequests } from "../latest.mjs";

/** 一个可以稍后再给结果的请求。 */
function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

test("a slow old answer never overwrites a newer one", async () => {
  const gate = latestRequests();
  const first = deferred();
  const second = deferred();
  const used = [];
  const failed = (error) => used.push(error.message);
  const running = [
    gate.send(() => first.promise, (answer) => used.push(answer), failed),
    gate.send(() => second.promise, (answer) => used.push(answer), failed),
  ];
  // 第二个请求先回来
  second.resolve("新数据");
  await running[1];
  assert.deepEqual(used, ["新数据"]);
  // 第一个这才回来：已经过时，扔掉
  first.resolve("旧数据");
  await running[0];
  assert.deepEqual(used, ["新数据"]);
});

test("only the newest request gets to report a failure", async () => {
  const gate = latestRequests();
  const first = deferred();
  const second = deferred();
  const used = [];
  const failures = [];
  const failed = (error) => failures.push(error.message);
  const running = [
    gate.send(() => first.promise, (answer) => used.push(answer), failed),
    gate.send(() => second.promise, (answer) => used.push(answer), failed),
  ];
  // 旧请求失败时新请求还在路上：什么都不说，等新请求的结果
  first.reject(new Error("旧请求的失败"));
  await running[0];
  assert.deepEqual([used, failures], [[], []]);
  second.resolve("新数据");
  await running[1];
  assert.deepEqual([used, failures], [["新数据"], []]);
  // 最新的一次失败了才报
  await gate.send(
    () => Promise.reject(new Error("最新的失败")),
    (answer) => used.push(answer),
    failed,
  );
  assert.deepEqual([used, failures], [["新数据"], ["最新的失败"]]);
});
```

- [ ] **Step 2：确认失败**

Run: `node --test web/test/api.test.mjs web/test/latest.test.mjs`

预期：`fail 2`。两个文件都是一加载就停：`Error [ERR_MODULE_NOT_FOUND]: Cannot find module '…/web/api.mjs'`、`…/web/latest.mjs`。

- [ ] **Step 3：最小实现**

`web/api.mjs`：

```js
// 调守护进程的 HTTP 接口（子计划 3 的 `/api/*`）：只管发请求、认错误，不碰页面。
// 能在 Node 里单独跑：测试把 `fetch` 换成假的。

/** 一次请求最多等多久。守护进程在本机，正常是毫秒级；等这么久还没回来就当它卡住了。 */
const TIMEOUT_MS = 5_000;

/** 应答的正文不是 JSON（别的程序占着这个端口）。 */
const NOT_JSON = Symbol("not-json");

/** 接口报的错。`message` 已经是可以直接给看页面的人读的一句话。 */
export class ApiError extends Error {
  /**
   * @param number status  HTTP 状态码；连不上时是 0
   * @param object? body   应答的 JSON；没有正文或是空正文时为 `null`
   */
  constructor(status, body) {
    super(describe(status, body));
    this.name = "ApiError";
    this.status = status;
    this.body = body;
  }
}

/** 错误应答写成一句话：守护进程点了字段名就把字段名放前面（`control.target_cpu：必须在 1–99 之间`）。 */
function describe(status, body) {
  if (body?.field) return `${body.field}：${body.message}`;
  return body?.message ?? `HTTP ${status}`;
}

/** 连不上的时候 `fetch` 只会说一句 `Failed to fetch`。原因要我们自己猜着说出来。 */
function unreachable(error) {
  if (error.name === "TimeoutError") return `等了 ${TIMEOUT_MS / 1000} 秒没有应答`;
  return `连不上守护进程（${error.message}）。HTTP 接口开着吗？`;
}

/**
 * 发一个请求，把应答的 JSON 给回来。
 *
 * @param string path  以 `/api/` 开头，查询串已经拼好
 * @param object init  `fetch` 的第二个参数：方法、请求头、正文
 * @returns 应答的 JSON；没有正文时为 `null`
 * @throws ApiError 连不上、超时、正文不是 JSON、状态码不是 2xx
 */
async function call(path, init) {
  let response;
  let text;
  try {
    response = await fetch(path, { ...init, signal: AbortSignal.timeout(TIMEOUT_MS) });
    text = await response.text();
  } catch (error) {
    throw new ApiError(0, { message: unreachable(error) });
  }
  const body = parseJson(text);
  if (body === NOT_JSON) throw new ApiError(response.status, { message: "应答不是 JSON：这个端口上跑的不是 ResGuard？" });
  if (!response.ok) throw new ApiError(response.status, body);
  return body;
}

function parseJson(text) {
  if (!text) return null;
  try {
    return JSON.parse(text);
  } catch {
    return NOT_JSON;
  }
}

/** 最近一次状态（`GET /api/status`）。 */
export const getStatus = () => call("/api/status");

/**
 * 历史数据（`GET /api/history?from=…&to=…`），按时间升序。
 * @param number from 区间起点（Unix 毫秒）
 * @param number to   区间终点
 */
export const getHistory = (from, to) => call(`/api/history?from=${from}&to=${to}`);

/**
 * 最近的事件（`GET /api/events?limit=…`），新的在前。
 * @param number limit 最多几条
 */
export const getEvents = (limit) => call(`/api/events?limit=${limit}`);

/**
 * 改 CPU 维持（`PUT /api/control`）：开关与目标，写哪个改哪个。成功时给回改后的控制状态。
 * @param {{ enabled?: boolean, target_cpu?: number }} patch
 */
export const setControl = (patch) =>
  call("/api/control", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(patch) });
```

`web/latest.mjs`：

```js
// 「只认最新一次」：定时刷新时请求会重叠——上一次还没回来，下一次已经发出去了。
// 晚回来的旧应答不能覆盖新数据，旧请求的失败也不该盖住新请求的结果。

/**
 * 一种数据一个闸门。
 *
 * @returns {{ send(pull: () => Promise, use: (answer: any) => void, fail: (error: Error) => void): Promise<void> }}
 *   `pull` 发请求。应答到手时如果它仍是最新的一次，就调 `use(应答)`；
 *   出错时如果它仍是最新的一次，就调 `fail(错误)`。`send` 自己从不拒绝。
 */
export function latestRequests() {
  let sent = 0;
  return {
    async send(pull, use, fail) {
      const current = ++sent;
      try {
        const answer = await pull();
        if (current === sent) use(answer);
      } catch (error) {
        if (current === sent) fail(error);
      }
    },
  };
}
```

- [ ] **Step 4：确认通过**

Run: `node --test web/test/api.test.mjs web/test/latest.test.mjs`

预期：`tests 5`、`pass 5`、`fail 0`。

哪个失败先看：

- `each_call_*` 停在 `getHistory` 那一行：查询串的顺序，或者数字要原样输出（`from=1000`，不是 `1_000`）。
- `a_port_that_*` 最后一个断言的句子对不上：`unreachable` 里拼的话。
- 全部报 `ReferenceError: Response is not defined`：Node 太旧，要 20 及以上。

- [ ] **Step 5：提交**

```bash
git add web/api.mjs web/latest.mjs web/test/api.test.mjs web/test/latest.test.mjs
git commit -m "feat: 网页接口封装"
```

- [ ] **Step 6：写失败测试（面板文字）**

`web/test/view.test.mjs`：

```js
import test from "node:test";
import assert from "node:assert/strict";

import { formatTime } from "../model.mjs";
import { chips, cpuBand, cpuLegend, cpuTable, eventTable, memoryBand, memoryTable, sampledLine, tiles } from "../view.mjs";

const GIB = 2 ** 30;

/** 一份正常的状态：4 核，整机 CPU 31.2%，目标 30%，worker 两个，内存持有 1 GiB。只写网页会读的字段。 */
function healthy() {
  return {
    ts: new Date(2026, 11, 15, 10, 5, 3).getTime(),
    snapshot: { cpu_total: 31.2, cpu_cores: [10, 20.4, 40, 54.8], mem_total: 8 * GIB, mem_used: 2 * GIB, load_worker: 1.9, load_holder: 0.2 },
    control: { enabled: true, target_cpu: 30, deadband: 5, max_workers: 4, zone: "inside", d: 1.5, workers: 2, saturated: false, suspended: false },
    memory: { enabled: true, target_percent: 40, deadband_percent: 3, phase: "normal", held_bytes: GIB, held_target_bytes: GIB, suspended: false },
    paused: false,
    fail_streak: 0,
    store_degraded: false,
    http: { enabled: true, listen: "127.0.0.1:7788", listening: true },
    uptime_ms: 185_000,
  };
}

/** 改状态里的某一段，给回一份新的。 */
const patched = (status, patch) => ({ ...status, ...patch });
const control = (status, patch) => patched(status, { control: { ...status.control, ...patch } });
const memory = (status, patch) => patched(status, { memory: { ...status.memory, ...patch } });

/** 一条历史线：`count` 个点，每 5 秒一个，CPU 从 10% 走到 90%，内存每个点多用 1 GiB。 */
function line(count) {
  const start = new Date(2026, 11, 15, 10).getTime();
  return Array.from({ length: count }, (_blank, index) => ({
    ts: start + index * 5_000,
    cpu_total: 10 + (80 * index) / (count - 1),
    cpu_min: 0,
    cpu_max: 100,
    mem_used: index * GIB,
    load_worker: 1,
    load_holder: 0.5,
  }));
}

test("the cpu band follows the control target and the memory band only exists while memory control is on", () => {
  const status = healthy();
  assert.deepEqual(cpuBand(status), { target: 30, low: 25, high: 35 });
  assert.deepEqual(memoryBand(status), { target: 40, low: 37, high: 43 });
  // CPU 维持关着，目标线还在：看的人要对照得上
  assert.deepEqual(cpuBand(control(status, { enabled: false })), { target: 30, low: 25, high: 35 });
  assert.equal(memoryBand(memory(status, { enabled: false })), null);
  // 还没有状态：两样都不画
  assert.equal(cpuBand(null), null);
  assert.equal(memoryBand(null), null);
});

test("chips say the state in words and always carry an icon", () => {
  assert.deepEqual(
    chips(healthy()).map(({ tone, icon, text }) => [tone, icon, text]),
    [
      ["good", "✓", "CPU 维持运行，死区内"],
      ["good", "✓", "内存维持运行"],
      ["good", "✓", "存储正常"],
      ["good", "✓", "HTTP 开 127.0.0.1:7788"],
    ],
  );
  const status = healthy();
  const first = (changed) => chips(changed)[0];
  const second = (changed) => chips(changed)[1];
  assert.equal(first(control(status, { enabled: false })).text, "CPU 维持已关闭");
  assert.equal(first(control(status, { saturated: true })).tone, "warning");
  assert.equal(first(control(status, { suspended: true })).text, "崩溃风暴：暂不增加 worker");
  // 采样失败排在最前：这时连崩溃风暴都轮不到说
  assert.equal(first(patched(control(status, { suspended: true }), { paused: true, fail_streak: 4 })).text, "采样连续失败 4 次，暂不增减");
  assert.equal(second(memory(status, { suspended: true })).tone, "critical");
  assert.equal(second(memory(status, { phase: "floor-tripped" })).tone, "warning");
  assert.equal(second(memory(status, { phase: "backoff" })).text, "内存安全底线触发后已回到恢复线，等待重填");
  assert.equal(second(memory(status, { phase: "recovering" })).tone, "warning");
  assert.equal(chips(patched(status, { store_degraded: true }))[2].tone, "critical");
  // 还没有状态：一句话，不装样子
  assert.deepEqual(chips(null), [{ tone: "neutral", icon: "…", text: "还没拿到守护进程的状态" }]);
});

test("tiles read like the TUI header and name the commanded hold when it differs from the real one", () => {
  const status = healthy();
  assert.deepEqual(tiles(status), [
    { label: "整机 CPU", value: "31.2%", note: "目标 30.0% ±5.0%" },
    { label: "ResGuard 自身", value: "2.1%", note: "worker 1.9%，holder 0.2%" },
    { label: "worker", value: "2 / 4", note: "预算 1.50" },
    { label: "已用内存", value: "25.0%", note: "目标 40.0%，持有 1.0 GiB" },
  ]);
  // M4：实际驻留只有命令的一半
  assert.equal(tiles(memory(status, { held_bytes: GIB / 2 }))[3].note, "目标 40.0%，持有 512.0 MiB（命令 1.0 GiB）");
  assert.equal(tiles(memory(status, { held_bytes: 0 }))[3].note, "目标 40.0%");
  const off = memory(control(status, { enabled: false, saturated: true }), { enabled: false });
  assert.deepEqual(
    tiles(off).map(({ note }) => note),
    ["控制已关闭（目标 30.0% ±5.0%）", "worker 1.9%，holder 0.2%", "预算 1.50，饱和：worker 已到上限", "维持已关闭"],
  );
  // 还没有采样、还没有状态：读数是破折号
  assert.deepEqual(tiles(patched(status, { snapshot: null })).map(({ value, note }) => [value, note]), Array(4).fill(["—", "还没有采样"]));
  assert.deepEqual(tiles(null), [{ label: "整机 CPU", value: "—", note: "还没拿到守护进程的状态" }]);
});

test("the table view keeps both ends, caps at fifty rows and lists the newest first", () => {
  const points = line(249);
  const { columns, rows } = cpuTable(points);
  assert.deepEqual(columns, ["时间", "整机 CPU %", "ResGuard 自身 %"]);
  const times = rows.map((row) => row[0]);
  assert.ok(rows.length <= 50, `列了 ${rows.length} 行`);
  assert.equal(times[0], formatTime(points[248].ts));
  assert.equal(times.at(-1), formatTime(points[0].ts));
  assert.ok(times.every((time, index) => index === 0 || times[index - 1] > time), "不是新的在前");
  // 点不多时一个不落
  const three = line(3);
  assert.deepEqual(cpuTable(three).rows, [
    [formatTime(three[2].ts), "90.0%", "1.5%"],
    [formatTime(three[1].ts), "50.0%", "1.5%"],
    [formatTime(three[0].ts), "10.0%", "1.5%"],
  ]);
  assert.deepEqual(cpuTable([]), { columns: ["时间", "整机 CPU %", "ResGuard 自身 %"], rows: [] });
  const four = line(4);
  assert.deepEqual(memoryTable(four, 8 * GIB), {
    columns: ["时间", "已用内存 %"],
    rows: [
      [formatTime(four[3].ts), "37.5%"],
      [formatTime(four[2].ts), "25.0%"],
      [formatTime(four[1].ts), "12.5%"],
      [formatTime(four[0].ts), "0.0%"],
    ],
  });
  // 内存总量还不知道：百分比是破折号
  assert.deepEqual(memoryTable(four.slice(0, 1), 0).rows, [[formatTime(four[0].ts), "—"]]);
});

test("events stay newest first with their kind in words", () => {
  const events = [
    { ts: new Date(2026, 11, 15, 10, 5, 3).getTime(), kind: "control", message: "CPU 维持目标改为 35%" },
    { ts: new Date(2026, 11, 15, 10, 4).getTime(), kind: "weird", message: "认不得的级别原样写" },
  ];
  assert.deepEqual(eventTable(events), {
    columns: ["时间", "级别", "内容"],
    rows: [
      ["2026-12-15 10:05:03", "控制", "CPU 维持目标改为 35%"],
      ["2026-12-15 10:04:00", "weird", "认不得的级别原样写"],
    ],
  });
});

test("the page head says when the status was taken and how long the daemon has run", () => {
  assert.equal(sampledLine(healthy()), "采样时间 2026-12-15 10:05:03   运行 3 分 05 秒");
  assert.equal(sampledLine(null), "还没拿到守护进程的状态");
  // 图例的四项与 TUI 相同；死区是虚线
  assert.deepEqual(cpuLegend({ machine: "#257de0", own: "#f47230", reference: "#666666" }), [
    { label: "整机", color: "#257de0" },
    { label: "ResGuard 自身", color: "#f47230" },
    { label: "目标", color: "#666666" },
    { label: "死区", color: "#666666", dashed: true },
  ]);
});
```

- [ ] **Step 7：确认失败**

Run: `node --test web/test/view.test.mjs`

预期：`fail 1`，报 `ERR_MODULE_NOT_FOUND`，找不到 `…/web/view.mjs`。

- [ ] **Step 8：最小实现**

`web/view.mjs`：

```js
// 面板上的文字：服务状态、读数卡、表格视图、图例。前面都是纯函数，返回普通的数组与对象，
// 能在 Node 里测；画到页面上的是最后四个函数。规矩（执行约定第六条）：文字一律用正文色，
// 归属靠前面的图标或线段。

import { el } from "./dom.mjs";
import { formatBytes, formatDuration, formatPercent, formatTime } from "./model.mjs";

/** 表格视图里最多列这么多行：再多就在图上看。 */
export const TABLE_ROWS = 50;

const ZONES = { below: "低于目标", inside: "死区内", above: "高于目标", warmup: "预热中" };
const EVENT_KINDS = { info: "信息", warn: "警告", error: "错误", control: "控制" };
const NO_STATUS = "还没拿到守护进程的状态";
const NO_SAMPLE = "还没有采样";

/** 死区：目标线上下各 `deadband` 个百分点。 */
function bandOf(target, deadband) {
  return { target, low: target - deadband, high: target + deadband };
}

/** CPU 图的目标线与死区：拿到状态就有，维持关着也画（TUI 相同）。 */
export function cpuBand(status) {
  return status ? bandOf(status.control.target_cpu, status.control.deadband) : null;
}

/** 内存图的目标线与死区：内存维持开着才有。 */
export function memoryBand(status) {
  const memory = status?.memory;
  return memory?.enabled ? bandOf(memory.target_percent, memory.deadband_percent) : null;
}

/**
 * 页首的服务状态，从要紧的到不要紧的。一条是一个图标加一句话：图标带着状态色，文字永远是正文色。
 * `tone` 是 `good` / `warning` / `critical` / `neutral`，样式表里有对应的图标颜色。
 */
export function chips(status) {
  if (!status) return [{ tone: "neutral", icon: "…", text: NO_STATUS }];
  return [controlChip(status), memoryChip(status.memory), storeChip(status), httpChip(status.http)];
}

/** CPU 维持，从坏到好：采样失败、崩溃风暴、关着、饱和、运行。 */
function controlChip(status) {
  const { control } = status;
  if (status.paused) return { tone: "critical", icon: "✕", text: `采样连续失败 ${status.fail_streak} 次，暂不增减` };
  if (control.suspended) return { tone: "critical", icon: "✕", text: "崩溃风暴：暂不增加 worker" };
  if (!control.enabled) return { tone: "neutral", icon: "⏸", text: "CPU 维持已关闭" };
  if (control.saturated) return { tone: "warning", icon: "!", text: "饱和：worker 已到上限" };
  return { tone: "good", icon: "✓", text: `CPU 维持运行，${ZONES[control.zone] ?? control.zone}` };
}

/** 内存维持，从坏到好：关着、崩溃风暴、底线触发、等待重填、恢复中、运行。 */
function memoryChip(memory) {
  if (!memory.enabled) return { tone: "neutral", icon: "⏸", text: "内存维持已关闭" };
  if (memory.suspended) return { tone: "critical", icon: "✕", text: "崩溃风暴：暂不重建 holder" };
  if (memory.phase === "floor-tripped") return { tone: "warning", icon: "!", text: "内存安全底线已触发，持有的内存已全部释放" };
  // 底线触发之后先等一段再重填（指数退避），免得立刻又触底
  if (memory.phase === "backoff") return { tone: "warning", icon: "!", text: "内存安全底线触发后已回到恢复线，等待重填" };
  if (memory.phase === "recovering") return { tone: "warning", icon: "!", text: "内存安全底线触发后回升中，半速重填" };
  return { tone: "good", icon: "✓", text: "内存维持运行" };
}

function storeChip(status) {
  return status.store_degraded
    ? { tone: "critical", icon: "✕", text: "存储降级：历史只在内存里" }
    : { tone: "good", icon: "✓", text: "存储正常" };
}

/** 与 TUI 的 `http_label` 同一套话。 */
function httpChip(http) {
  if (!http.enabled) return { tone: "neutral", icon: "⏸", text: "HTTP 关" };
  return http.listening
    ? { tone: "good", icon: "✓", text: `HTTP 开 ${http.listen}` }
    : { tone: "critical", icon: "✕", text: "HTTP 开，但没在监听" };
}

/** 页首的一行：最近一次状态是什么时候生成的，守护进程跑了多久。 */
export function sampledLine(status) {
  if (!status) return NO_STATUS;
  return `采样时间 ${formatTime(status.ts)}   运行 ${formatDuration(status.uptime_ms)}`;
}

/** 四张读数卡，与 TUI 标题行同样的读数。还没有采样时读数是破折号。 */
export function tiles(status) {
  if (!status) return [{ label: "整机 CPU", value: "—", note: NO_STATUS }];
  const { snapshot, control, memory } = status;
  if (!snapshot) {
    return ["整机 CPU", "ResGuard 自身", "worker", "已用内存"].map((label) => ({ label, value: "—", note: NO_SAMPLE }));
  }
  const target = `目标 ${formatPercent(control.target_cpu)} ±${formatPercent(control.deadband)}`;
  const budget = control.saturated ? `预算 ${control.d.toFixed(2)}，饱和：worker 已到上限` : `预算 ${control.d.toFixed(2)}`;
  return [
    { label: "整机 CPU", value: formatPercent(snapshot.cpu_total), note: control.enabled ? target : `控制已关闭（${target}）` },
    { label: "ResGuard 自身", value: formatPercent(snapshot.load_worker + snapshot.load_holder), note: `worker ${formatPercent(snapshot.load_worker)}，holder ${formatPercent(snapshot.load_holder)}` },
    { label: "worker", value: `${control.workers} / ${control.max_workers}`, note: budget },
    { label: "已用内存", value: formatPercent((100 * snapshot.mem_used) / snapshot.mem_total), note: memoryNote(status) },
  ];
}

/** 内存卡下面的一句，与 TUI 的 `memory_now` 相同。持有量与命令不一致时把命令值也写出来（M4）。 */
function memoryNote(status) {
  const { memory } = status;
  if (!memory.enabled) return "维持已关闭";
  const target = `目标 ${formatPercent(memory.target_percent)}`;
  if (memory.held_bytes === 0) return target;
  const held = `持有 ${formatBytes(memory.held_bytes)}`;
  const commanded = memory.held_bytes === memory.held_target_bytes ? "" : `（命令 ${formatBytes(memory.held_target_bytes)}）`;
  return `${target}，${held}${commanded}`;
}

/** 历史点 → CPU 图的表格视图：时间、整机、ResGuard 自身。 */
export function cpuTable(points) {
  return {
    columns: ["时间", "整机 CPU %", "ResGuard 自身 %"],
    rows: historyTable(points, (point) => [formatPercent(point.cpu_total), formatPercent(point.load_worker + point.load_holder)]),
  };
}

/** 历史点 → 内存图的表格视图：时间、已用百分比。内存总量还不知道时百分比是破折号。 */
export function memoryTable(points, memTotal) {
  const percent = (point) => (memTotal > 0 ? formatPercent((100 * point.mem_used) / memTotal) : "—");
  return { columns: ["时间", "已用内存 %"], rows: historyTable(points, (point) => [percent(point)]) };
}

/**
 * 表格的行，新的在前。点比 `TABLE_ROWS` 多时等距抽样，第一个点与最后一个点一定在。
 * `cells` 把一个点变成一行里时间之后的那几格。
 */
function historyTable(points, cells) {
  // 步长这样取，行数（含最后补上的那个点）正好不超过 TABLE_ROWS
  const step = Math.ceil(Math.max(0, points.length - 1) / (TABLE_ROWS - 1));
  const kept = points.filter((_point, index) => index % step === 0 || index === points.length - 1);
  return kept
    .slice()
    .reverse()
    .map((point) => [formatTime(point.ts), ...cells(point)]);
}

/** 事件列表：守护进程给的顺序（新的在前）。级别写成中文；认不得的级别原样写。 */
export function eventTable(events) {
  return {
    columns: ["时间", "级别", "内容"],
    rows: events.map((event) => [formatTime(event.ts), EVENT_KINDS[event.kind] ?? event.kind, event.message]),
  };
}

/** CPU 图的图例，与 TUI 相同的四项。`colors` 里有 `machine`、`own`、`reference` 三个颜色。 */
export function cpuLegend(colors) {
  return [
    { label: "整机", color: colors.machine },
    { label: "ResGuard 自身", color: colors.own },
    { label: "目标", color: colors.reference },
    { label: "死区", color: colors.reference, dashed: true },
  ];
}

/** 页首的状态条。 */
export function renderChips(list, chips) {
  list.replaceChildren(...chips.map(({ tone, icon, text }) => el("li", `chip tone-${tone}`, null, el("span", "chip-icon", icon), text)));
}

/** 读数卡。 */
export function renderTiles(tiles, cards) {
  const card = ({ label, value, note }) => el("div", "tile", null, el("div", "tile-label", label), el("div", "tile-value", value), el("div", "tile-note", note));
  tiles.replaceChildren(...cards.map(card));
}

/** 一张表，第一行是表头。 */
export function renderTable(element, { columns, rows }) {
  const row = (tag, cells) => el("tr", "", null, ...cells.map((text) => el(tag, "", text)));
  element.replaceChildren(el("table", "", null, el("thead", "", null, row("th", columns)), el("tbody", "", null, ...rows.map((cells) => row("td", cells)))));
}

/** 图例：文字是正文色，前面一段线（死区是虚线）带着序列色。 */
export function renderLegend(list, entries) {
  const key = ({ label, color, dashed }) => {
    const line = el("span", dashed ? "key-line dashed" : "key-line");
    // 虚线那条是样式表里的一道渐变，跟着 `color` 走
    if (dashed) line.style.color = color;
    else line.style.backgroundColor = color;
    return el("li", "key", null, line, label);
  };
  list.replaceChildren(...entries.map(key));
}
```

- [ ] **Step 9：确认通过**

Run: `node --test web/test/api.test.mjs web/test/latest.test.mjs web/test/view.test.mjs`

预期：`tests 11`、`pass 11`、`fail 0`。

哪个失败先看：

- `tiles_*` 的句子对不上：小数位来自 Task 39 的 `formatPercent`、`formatBytes`。那边要是改过，这边要一起改。
- `the_table_view_*` 报行数超了 50：`historyTable` 里取步长的那一行。

- [ ] **Step 10：提交**

```bash
git add web/view.mjs web/test/view.test.mjs
git commit -m "feat: 网页面板文字"
```

## Task 42：页面——`index.html`、`style.css` 与 `app.mjs`

**Files:**
- Create: `web/index.html`、`web/style.css`、`web/app.mjs`
- Create: `web/test/page.test.mjs`

> 一个静态页面，没有构建链。`app.mjs` 只做接线：定时取数、调各模块画、按钮点了就发请求；页面状态每次更新都换一份新的，不就地改。算东西的函数都在前面的模块里，所以能拿到 Node 里测的只剩一样——页面里的元素名跟代码里找的对不对得上。测试就守这一样：`byId("…")` 点到的每个元素在 `index.html` 里恰好出现一次，页面引用的文件都在，没有内联脚本与内联样式（Task 43 的响应头禁止它们，写了也不会生效）。
>
> 这个任务做完页面还打不开：要等 Task 43 把它挂到 HTTP 上。布局、配色、动画这些 Node 看不了的东西，由 Task 43 末尾的人工检查清单过一遍。

- [ ] **Step 1：写失败测试**

`web/test/page.test.mjs`：

```js
import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";

const file = (name) => readFileSync(new URL(`../${name}`, import.meta.url), "utf8");
const page = file("index.html");
const app = file("app.mjs");

/** 页面里 `id="…"` 的全部元素名。 */
const pageIds = () => [...page.matchAll(/\bid="([^"]+)"/g)].map(([, id]) => id);

/** 代码点名要找的元素：字面写的那些，加上图下面表格视图按 `cpu` / `memory` 拼出来的。 */
const wantedIds = () => [
  ...[...app.matchAll(/byId\("([^"]+)"/g)].map(([, id]) => id),
  ...["cpu", "memory"].flatMap((kind) => [`${kind}-table`, `${kind}-table-toggle`]),
];

test("every element the code looks up is in the page exactly once", () => {
  const ids = pageIds();
  assert.equal(new Set(ids).size, ids.length, "页面里有重复的 id");
  for (const id of wantedIds()) assert.ok(ids.includes(id), `页面里没有 id="${id}"`);
});

test("the page carries no inline script or style: the strict CSP would block them", () => {
  for (const [, attributes, body] of page.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)) {
    if (/\bsrc=/.test(attributes)) assert.equal(body.trim(), "", "外链脚本不该再有正文");
    else assert.fail("有内联脚本");
  }
  assert.equal(/<style[\s>]/.test(page), false, "有内联样式表");
  assert.equal(/\sstyle=/.test(page), false, "有 style 属性");
  assert.equal(/\son[a-z]+="/.test(page), false, "有内联事件处理器");
});

test("the page asks only for files that exist, with uplot ahead of the module", () => {
  const urls = [...page.matchAll(/(?:src|href)="(\/[^"]+)"/g)].map(([, url]) => url);
  assert.deepEqual(urls, ["/vendor/uplot.min.css", "/style.css", "/vendor/uplot.iife.min.js", "/app.mjs"]);
  for (const url of urls) assert.ok(existsSync(new URL(`..${url}`, import.meta.url)), `${url} 不存在`);
});
```

- [ ] **Step 2：确认失败**

Run: `node --test web/test/page.test.mjs`

预期：`fail 1`，`Error: ENOENT: no such file or directory, open '…/web/index.html'`——测试在加载时读页面，页面还不存在。

- [ ] **Step 3：最小实现**

`web/index.html`：

```html
<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <!-- 浅色与暗色都支持：输入框之类的原生控件跟着系统走 -->
  <meta name="color-scheme" content="light dark">
  <title>ResGuard</title>
  <!-- 空图标：浏览器不会再去找 /favicon.ico -->
  <link rel="icon" href="data:,">
  <link rel="stylesheet" href="/vendor/uplot.min.css">
  <link rel="stylesheet" href="/style.css">
  <!-- uPlot 是普通脚本（它没有 export），要排在模块前面：模块一启动就要用 window.uPlot -->
  <script src="/vendor/uplot.iife.min.js" defer></script>
  <script type="module" src="/app.mjs"></script>
</head>
<body>
  <header class="page-head">
    <h1>ResGuard</h1>
    <p id="sampled" class="sampled">还没拿到守护进程的状态</p>
    <ul id="chips" class="chips" aria-label="服务状态"></ul>
  </header>

  <!-- 出错与操作结果都写在这一行；读屏软件会念出来 -->
  <p id="notice" class="notice" role="status" aria-live="polite" hidden></p>

  <section class="panel" aria-labelledby="control-title">
    <h2 id="control-title">控制</h2>
    <div class="controls">
      <button id="toggle" type="button" disabled>开启维持</button>
      <span class="stepper" role="group" aria-label="目标 CPU">
        <button id="target-down" type="button" aria-label="目标调低一个百分点" disabled>−</button>
        <span id="target" class="stepper-value">目标 —</span>
        <button id="target-up" type="button" aria-label="目标调高一个百分点" disabled>+</button>
      </span>
    </div>
    <!-- 图上方的一行筛选：时间窗预设，或自己填区间 -->
    <div class="filters">
      <div id="presets" class="presets" role="group" aria-label="时间窗"></div>
      <div class="custom-range">
        <label>起始 <input id="range-from" type="datetime-local" step="60"></label>
        <label>结束 <input id="range-to" type="datetime-local" step="60"></label>
        <button id="range-apply" type="button">应用区间</button>
        <button id="export" type="button">导出 CSV</button>
      </div>
    </div>
  </section>

  <section id="tiles" class="tiles" aria-label="当前读数"></section>

  <section class="panel" aria-labelledby="cpu-title">
    <div class="panel-head">
      <h2 id="cpu-title">CPU 趋势（%）</h2>
      <ul id="cpu-legend" class="legend"></ul>
      <button id="cpu-table-toggle" type="button" aria-expanded="false" aria-controls="cpu-table">表格</button>
    </div>
    <div class="plot">
      <div id="cpu-plot"></div>
      <div id="cpu-tooltip" class="tooltip" hidden></div>
    </div>
    <div id="cpu-table" class="table-view" hidden></div>
  </section>

  <section class="panel" aria-labelledby="memory-title">
    <div class="panel-head">
      <h2 id="memory-title">内存趋势（已用 %）</h2>
      <button id="memory-table-toggle" type="button" aria-expanded="false" aria-controls="memory-table">表格</button>
    </div>
    <div class="plot">
      <div id="memory-plot"></div>
      <div id="memory-tooltip" class="tooltip" hidden></div>
    </div>
    <div id="memory-table" class="table-view" hidden></div>
  </section>

  <section class="panel" aria-labelledby="cores-title">
    <h2 id="cores-title">各核 CPU</h2>
    <ul id="cores" class="meters"></ul>
  </section>

  <section class="panel" aria-labelledby="events-title">
    <h2 id="events-title">事件（新的在前）</h2>
    <div id="events" class="table-view"></div>
  </section>

  <noscript><p class="notice">这个页面需要 JavaScript。</p></noscript>
</body>
</html>
```

`web/style.css`：

```css
/* 两套颜色：浅色，以及系统偏好为暗色时。状态色（good / warning / critical）不随主题变，
   并且永远配着图标与文字；序列色是算过的（子计划 4 执行约定第六条）。 */
:root {
  color-scheme: light dark;
  --page: #f9f9f9;
  --surface: #ffffff;
  --ink: #191919;
  --ink-secondary: #666666;
  --grid: #e7e7e7;
  --baseline: #c2c2c2;
  --border: rgba(11, 11, 11, 0.1);
  --chart-machine: #257de0;
  --chart-own: #f47230;
  --good: #0aac23;
  --warning: #fbb315;
  --critical: #dc3c3d;
  --radius: 6px;
}

@media (prefers-color-scheme: dark) {
  :root {
    --page: #0b0b0b;
    --surface: #191919;
    --ink: #efefef;
    --ink-secondary: #9c9c9c;
    --grid: #303030;
    --baseline: #474747;
    --border: rgba(255, 255, 255, 0.1);
    --chart-machine: #338ced;
    --chart-own: #e76624;
  }
}

[hidden] {
  display: none !important;
}

* {
  box-sizing: border-box;
}

body {
  margin: 0 auto;
  max-width: 1120px;
  padding: 16px;
  background: var(--page);
  color: var(--ink);
  font-family: system-ui, -apple-system, "Segoe UI", sans-serif;
  font-size: 14px;
  line-height: 1.5;
}

h1 {
  margin: 0;
  font-size: 20px;
}

h2 {
  margin: 0;
  font-size: 15px;
}

.page-head {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 4px 16px;
  margin-bottom: 12px;
}

.sampled {
  margin: 0;
  color: var(--ink-secondary);
}

.chips {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  width: 100%;
  margin: 0;
  padding: 0;
  list-style: none;
}

.chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 10px;
  border: 1px solid var(--border);
  border-radius: 999px;
  background: var(--surface);
}

.chip-icon {
  font-weight: 700;
}

.tone-good .chip-icon {
  color: var(--good);
}

.tone-warning .chip-icon {
  color: var(--warning);
}

.tone-critical .chip-icon {
  color: var(--critical);
}

.tone-neutral .chip-icon {
  color: var(--ink-secondary);
}

.notice {
  margin: 0 0 12px;
  padding: 8px 12px;
  border-left: 3px solid var(--critical);
  background: var(--surface);
}

.panel {
  margin-bottom: 12px;
  padding: 12px 16px;
  border: 1px solid var(--border);
  border-radius: var(--radius);
  background: var(--surface);
}

.panel-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 16px;
  margin-bottom: 8px;
}

.panel-head h2 {
  margin-right: auto;
}

button {
  min-height: 28px;
  padding: 4px 12px;
  border: 1px solid var(--border);
  border-radius: var(--radius);
  background: var(--surface);
  color: var(--ink);
  font: inherit;
  cursor: pointer;
}

button:hover:not(:disabled) {
  border-color: var(--ink-secondary);
}

button:disabled {
  color: var(--ink-secondary);
  cursor: not-allowed;
}

button:focus-visible,
input:focus-visible {
  outline: 2px solid var(--chart-machine);
  outline-offset: 1px;
}

/* 选中的时间窗：反色，不只是换一条边框 */
.preset[aria-pressed="true"] {
  border-color: var(--ink);
  background: var(--ink);
  color: var(--surface);
}

.controls,
.filters,
.custom-range,
.stepper {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.controls {
  margin-bottom: 8px;
}

.stepper-value {
  min-width: 7em;
  text-align: center;
  font-variant-numeric: tabular-nums;
}

.custom-range input {
  padding: 3px 6px;
  border: 1px solid var(--border);
  border-radius: var(--radius);
  background: var(--surface);
  color: var(--ink);
  font: inherit;
}

.tiles {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
  gap: 12px;
  margin-bottom: 12px;
}

.tile {
  padding: 10px 14px;
  border: 1px solid var(--border);
  border-radius: var(--radius);
  background: var(--surface);
}

.tile-label {
  color: var(--ink-secondary);
  font-size: 12px;
}

.tile-value {
  font-size: 24px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}

.tile-note {
  color: var(--ink-secondary);
  font-size: 12px;
}

/* 提示框贴着指针，位置相对 .plot */
.plot {
  position: relative;
}

.tooltip {
  position: absolute;
  z-index: 1;
  padding: 6px 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius);
  background: var(--surface);
  color: var(--ink);
  font-size: 12px;
  white-space: nowrap;
  pointer-events: none;
}

.swatch {
  display: inline-block;
  width: 10px;
  height: 3px;
  margin-right: 6px;
  border-radius: 2px;
  vertical-align: middle;
}

.legend {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 14px;
  margin: 0;
  padding: 0;
  color: var(--ink-secondary);
  font-size: 12px;
  list-style: none;
}

.key {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.key-line {
  width: 16px;
  height: 3px;
  border-radius: 2px;
}

.key-line.dashed {
  background-image: repeating-linear-gradient(90deg, currentColor 0 4px, transparent 4px 7px);
}

.table-view {
  max-height: 320px;
  margin-top: 8px;
  overflow: auto;
}

table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}

th,
td {
  padding: 3px 10px;
  border-bottom: 1px solid var(--grid);
  text-align: left;
  white-space: nowrap;
}

/* 表头留在滚动区的顶上 */
th {
  position: sticky;
  top: 0;
  background: var(--surface);
  color: var(--ink-secondary);
  font-weight: 500;
}

/* 事件内容可以换行 */
td:last-child {
  white-space: normal;
}

.meters {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
  gap: 4px 16px;
  margin: 0;
  padding: 0;
  font-size: 12px;
  font-variant-numeric: tabular-nums;
  list-style: none;
}

.meter {
  display: grid;
  grid-template-columns: 3.5em 1fr 3em;
  align-items: center;
  gap: 6px;
}

.meter-name,
.meter-value {
  color: var(--ink-secondary);
}

.meter-track {
  height: 8px;
  overflow: hidden;
  border-radius: 4px;
  background: var(--grid);
}

.meter-fill {
  display: block;
  height: 100%;
  background: var(--chart-machine);
}
```

`web/app.mjs`：

```js
// 页面的接线：定时取数据，交给各模块画；按钮点了就发请求。算东西的函数都在
// model / csv / chart / cores / view 里，这里只有定时器、页面元素与页面状态。
// 要真的浏览器，不在 Node 里测（执行约定第五条）：页面里的元素名与这里的 `byId` 对得上，
// 由 page.test.mjs 核对；其余靠守护进程的集成测试与人工检查（Task 43）。

import { getEvents, getHistory, getStatus, setControl } from "./api.mjs";
import { mountChart } from "./chart.mjs";
import { exportFileName, historyCsv } from "./csv.mjs";
import { coresTitle, renderCores } from "./cores.mjs";
import { byId, el } from "./dom.mjs";
import { latestRequests } from "./latest.mjs";
import { DEFAULT_WINDOW, WINDOWS, cpuRows, formatPercent, memoryRows, nextTarget, parseRange, windowRange } from "./model.mjs";
import {
  chips,
  cpuBand,
  cpuLegend,
  cpuTable,
  eventTable,
  memoryBand,
  memoryTable,
  renderChips,
  renderLegend,
  renderTable,
  renderTiles,
  sampledLine,
  tiles,
} from "./view.mjs";

/** 状态与事件多久取一次，历史多久取一次。与 TUI 相同。 */
const STATUS_EVERY_MS = 1_000;
const HISTORY_EVERY_MS = 5_000;
/** 事件列表最多取多少条。 */
const EVENT_LIMIT = 50;
/** 一条提示留多久：状态每秒刷新一次，一次刷新不能把刚出现的错误冲掉。 */
const NOTICE_MS = 8_000;

/** 页面的状态。每次更新都换一份新的，不就地改。 */
let state = {
  status: null,
  history: [],
  events: [],
  window: DEFAULT_WINDOW,
  /** 自己填的固定区间 `{ from, to }`；跟着时间走的时间窗下是 `null`。 */
  range: null,
  cpuAsTable: false,
  memoryAsTable: false,
};
/** 留着的提示：到 `until` 为止。 */
let notice = null;
/** 两张图；uPlot 没加载上时是 `null`。 */
let charts = null;

function set(patch) {
  state = { ...state, ...patch };
}

/** 现在画的区间：选了固定区间就是它，否则是跟着当前时间走的时间窗。 */
function currentRange(now) {
  if (state.range) return state.range;
  const [from, to] = windowRange(state.window, now);
  return { from, to };
}

/** 从样式表读画图要用的颜色。画布上认不了 CSS 变量，只能这样取具体的值；换了系统主题要重新读。 */
function theme() {
  const styles = getComputedStyle(document.documentElement);
  const token = (name) => styles.getPropertyValue(name).trim();
  return {
    machine: token("--chart-machine"),
    own: token("--chart-own"),
    reference: token("--ink-secondary"),
    grid: token("--grid"),
    axis: token("--baseline"),
    surface: token("--surface"),
  };
}

/** 建两张图，建一次，之后只换数据。颜色是建图时定的：换系统主题时拆掉重建。 */
function mountCharts() {
  const colors = theme();
  const { from, to } = currentRange(Date.now());
  // 目标线每次重画时现问一次——目标是会改的
  const frame = (plot, tooltip, label, band) =>
    mountChart(byId(plot), byId(tooltip), {
      ...colors,
      from,
      to,
      series: [{ label, color: colors.machine, format: formatPercent }],
      band: () => band(state.status),
    });
  charts = {
    cpu: mountChart(byId("cpu-plot"), byId("cpu-tooltip"), {
      ...colors,
      from,
      to,
      series: [
        { label: "整机", color: colors.machine, format: formatPercent },
        { label: "ResGuard 自身", color: colors.own, format: formatPercent },
      ],
      band: () => cpuBand(state.status),
    }),
    memory: frame("memory-plot", "memory-tooltip", "已用内存", memoryBand),
  };
  renderLegend(byId("cpu-legend"), cpuLegend(colors));
}

function renderStatus() {
  const { status } = state;
  byId("sampled").textContent = sampledLine(status);
  renderChips(byId("chips"), chips(status));
  renderTiles(byId("tiles"), tiles(status));
  renderControl(status?.control ?? null);
  const cores = status?.snapshot?.cpu_cores ?? [];
  byId("cores-title").textContent = coresTitle(cores);
  renderCores(byId("cores"), cores);
}

function renderControl(control) {
  byId("toggle").disabled = !control;
  byId("toggle").textContent = control?.enabled ? "暂停维持" : "开启维持";
  byId("target").textContent = control ? `目标 ${formatPercent(control.target_cpu)}` : "目标 —";
  // 到了上下限，对应的那一头按不动
  byId("target-down").disabled = !control || nextTarget(control.target_cpu, -1) === null;
  byId("target-up").disabled = !control || nextTarget(control.target_cpu, 1) === null;
}

function renderEvents() {
  renderTable(byId("events"), eventTable(state.events));
}

function renderHistory() {
  if (!charts) return;
  const { from, to } = currentRange(Date.now());
  const memTotal = state.status?.snapshot?.mem_total ?? 0;
  charts.cpu.show(from, to, cpuRows(state.history));
  charts.memory.show(from, to, memoryRows(state.history, memTotal));
  if (state.cpuAsTable) renderTable(byId("cpu-table"), cpuTable(state.history));
  if (state.memoryAsTable) renderTable(byId("memory-table"), memoryTable(state.history, memTotal));
}

/** 时间窗的按钮：选中的那个是按下状态。填了固定区间时哪个都不算选中。 */
function renderPresets() {
  byId("presets").replaceChildren(
    ...WINDOWS.map(({ id, label }) => {
      const button = el("button", "preset", label);
      button.type = "button";
      button.dataset.window = id;
      button.setAttribute("aria-pressed", String(state.range == null && state.window === id));
      return button;
    }),
  );
}

/** 提示行上的一句话，留 `NOTICE_MS` 这么久。 */
function show(text, now = Date.now()) {
  notice = { text, until: now + NOTICE_MS };
  renderNotice(now);
}

/** 与 TUI 相同：`取状态失败：…`。 */
function fail(what, error) {
  show(`${what}失败：${error.message}`);
}

function renderNotice(now = Date.now()) {
  if (notice && now >= notice.until) notice = null;
  byId("notice").textContent = notice?.text ?? "";
  byId("notice").hidden = notice == null;
}

/** 提示行上的话撤掉：上一步的错已经改正，就别留着它。 */
function dismissNotice() {
  notice = null;
  renderNotice();
}

/**
 * 一种数据一个「只认最新一次」的闸门，失败统一写到提示行。
 * @param string what 出错时提示行上写的名字（`取状态`、`取事件`、`取历史`）
 */
function gate(what) {
  const requests = latestRequests();
  return (pull, use) => requests.send(pull, use, (error) => fail(what, error));
}

const statusGate = gate("取状态");
const eventsGate = gate("取事件");
const historyGate = gate("取历史");

const refreshStatus = () =>
  statusGate(getStatus, (status) => {
    set({ status });
    renderStatus();
  });

const refreshEvents = () =>
  eventsGate(
    () => getEvents(EVENT_LIMIT),
    (events) => {
      set({ events });
      renderEvents();
    },
  );

const refreshHistory = () =>
  historyGate(
    async () => {
      const { from, to } = currentRange(Date.now());
      return getHistory(from, to);
    },
    (history) => {
      set({ history });
      renderHistory();
    },
  );

/** 发一个控制修改。应答直接换掉状态里的那一段（TUI 相同）：界面上的数字以守护进程说的为准。 */
async function send(patch) {
  try {
    const control = await setControl(patch);
    if (!state.status) return;
    set({ status: { ...state.status, control } });
    dismissNotice();
    renderStatus();
    // 目标线跟着动
    renderHistory();
  } catch (error) {
    fail("控制请求", error);
  }
}

function toggleControl() {
  const control = state.status?.control;
  if (control) return send({ enabled: !control.enabled });
}

function nudge(step) {
  const target = state.status && nextTarget(state.status.control.target_cpu, step);
  if (target != null) return send({ target_cpu: target });
}

/** 换时间窗：回到跟着时间走的区间。换了区间马上取一次新数据。 */
function chooseWindow(id) {
  set({ window: id, range: null });
  byId("range-from").value = "";
  byId("range-to").value = "";
  renderPresets();
  dismissNotice();
  return refreshHistory();
}

/** 自己填的区间：两个时间都填了才换图，填得不全就把原因写到提示行。 */
function applyRange() {
  const range = parseRange(byId("range-from").value, byId("range-to").value);
  if (!range.ok) {
    show(range.reason);
    return;
  }
  set({ range: { from: range.from, to: range.to } });
  renderPresets();
  dismissNotice();
  return refreshHistory();
}

/** 导出现在画的区间。数据重新取一遍：页面上的可能是五秒前的。 */
async function exportCsv() {
  const { from, to } = currentRange(Date.now());
  const button = byId("export");
  button.disabled = true;
  try {
    const points = await getHistory(from, to);
    const name = exportFileName(from, to);
    download(historyCsv(points), name);
    // 浏览器的下载提示未必看得见：这里也说一声
    show(`已导出 ${points.length} 个点：${name}`);
  } catch (error) {
    fail("导出", error);
  } finally {
    button.disabled = false;
  }
}

/** 让浏览器把一段文字存成文件。 */
function download(text, name) {
  const url = URL.createObjectURL(new Blob([text], { type: "text/csv;charset=utf-8" }));
  const link = el("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  URL.revokeObjectURL(url);
}

/** 图下面的表格视图：展开、收起。图不收：uPlot 的图藏在 `display: none` 里量不到宽度。 */
function toggleTable(kind) {
  const shown = !state[`${kind}AsTable`];
  set({ [`${kind}AsTable`]: shown });
  byId(`${kind}-table`).hidden = !shown;
  byId(`${kind}-table-toggle`).setAttribute("aria-expanded", String(shown));
  renderHistory();
}

/** 系统主题换了（浅色 ↔ 暗色）：图的颜色是建图时定的，拆掉重建。 */
function redrawInNewTheme() {
  if (!charts) return;
  charts.cpu.destroy();
  charts.memory.destroy();
  mountCharts();
  renderHistory();
}

function bind() {
  byId("toggle").addEventListener("click", toggleControl);
  byId("target-up").addEventListener("click", () => nudge(1));
  byId("target-down").addEventListener("click", () => nudge(-1));
  byId("presets").addEventListener("click", (event) => {
    const id = event.target.closest("button")?.dataset.window;
    if (id) chooseWindow(id);
  });
  byId("range-apply").addEventListener("click", applyRange);
  byId("export").addEventListener("click", exportCsv);
  byId("cpu-table-toggle").addEventListener("click", () => toggleTable("cpu"));
  byId("memory-table-toggle").addEventListener("click", () => toggleTable("memory"));
  window.addEventListener("resize", renderHistory);
  window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", redrawInNewTheme);
}

async function start() {
  if (!window.uPlot) {
    show("图表库没加载上（取不到 /vendor/uplot.iife.min.js），趋势图先不画");
  } else {
    mountCharts();
  }
  renderPresets();
  renderStatus();
  bind();
  // 等第一轮取完再起定时器。取不到不算失败：HTTP 接口还开着而守护进程已经不在时就是这样，页面要留着报错
  await Promise.all([refreshStatus(), refreshEvents(), refreshHistory()]);
  setInterval(() => {
    refreshStatus();
    refreshEvents();
  }, STATUS_EVERY_MS);
  setInterval(refreshHistory, HISTORY_EVERY_MS);
  setInterval(renderNotice, STATUS_EVERY_MS);
}

start();
```

- [ ] **Step 4：确认通过**

Run: `node --test web/test/model.test.mjs web/test/csv.test.mjs web/test/chart.test.mjs web/test/view.test.mjs web/test/api.test.mjs web/test/latest.test.mjs web/test/page.test.mjs`

预期：`tests 29`、`pass 29`、`fail 0`（网页的七个测试文件到齐）。

哪个失败先看：

- `every_element_*` 报 `页面里没有 id="…"`：`app.mjs` 里的 `byId("…")` 与 `index.html` 里的 `id` 拼写不一致。以 `index.html` 为准改 `app.mjs`，或者反过来，只能改一处。
- 同一个测试报 `页面里有重复的 id`：`index.html` 里同一个 `id` 写了两次。
- `the_page_carries_no_*`：删掉内联的脚本、样式或 `style=` 属性，挪进 `style.css` 或 `app.mjs`。
- `the_page_asks_only_*` 的顺序不对：`index.html` 里 `<link>`、`<script>` 的先后就是数组里的顺序，uPlot 必须排在模块前面。

想确认这个测试真管事：把 `index.html` 里的 `id="cpu-tooltip"` 改成别的名字再跑一遍，第一个测试应当红；改回来。

- [ ] **Step 5：提交**

```bash
git add web/index.html web/style.css web/app.mjs web/test/page.test.mjs
git commit -m "feat: ResGuard 网页"
```

## Task 43：内嵌网页与 `GET /`

**Files:**
- Create: `crates/resguard-api/src/web.rs`
- Create: `crates/resguard/tests/web.rs`
- Modify: `crates/resguard-api/src/lib.rs`（加 `pub mod web;`）
- Modify: `crates/resguard/src/daemon/launch.rs`（HTTP 换成带网页的路由）

> 规格 §5.4：网页用 `rust-embed` 内嵌。`web/` 目录在发布构建时编进二进制，调试构建不编——rust-embed 直接从磁盘上读，改完文件刷新页面就能看到（排除规则两边一样：`web/test/` 不提供）。依赖在子计划 1 Task 2 已经写进 `resguard-api` 的 `Cargo.toml`。
>
> 网页只挂在 HTTP 那一侧（架构说明 §6）：`launch.rs` 起两个路由，Unix socket 上仍是只有 API 的 `api_router`，Task 29 的测试守着这一点。
>
> 页面带一条严格的内容安全策略：脚本与样式只认本站，接口只连本站。页面因此不能有任何内联脚本与内联样式——Task 42 的测试守着这一点。

本任务两轮，十个步骤：先网页路由（单元测试），再把它接到守护进程上（集成测试）。

- [ ] **Step 1：写失败测试**

`crates/resguard-api/src/lib.rs` 的模块声明之下加 `pub mod web;`。`web.rs` 只写下面的测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::http1::Message;
    use crate::proto::{CleanupBody, CleanupView, ControlPatch, ControlView, EventDto, HistoryPointDto, HttpPatch, HttpView, StatusResponse};
    use crate::testsupport;

    /// 一个到了就该失败的后端：除了 `/api/*`，网页的请求没有谁该碰它。
    struct NoApi;

    impl Backend for NoApi {
        fn status(&self) -> StatusResponse {
            unreachable!("网页的请求不该问到后端")
        }

        fn history(&self, _from_ms: Option<i64>, _to_ms: Option<i64>) -> Result<Vec<HistoryPointDto>, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn events(&self, _limit: Option<u32>) -> Result<Vec<EventDto>, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn control(&self, _patch: &ControlPatch) -> Result<ControlView, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn set_http(&self, _patch: &HttpPatch) -> Result<HttpView, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }

        fn cleanup(&self, _body: &CleanupBody) -> Result<CleanupView, ApiError> {
            unreachable!("网页的请求不该问到后端")
        }
    }

    /// 对着网页路由发一个不带正文的请求。
    fn call(method: &str, path: &str) -> Message {
        testsupport::call(http_router(Arc::new(NoApi)), method, path, None)
    }

    #[test]
    fn the_page_is_html_with_a_strict_content_security_policy() {
        let response = call("GET", "/");
        assert_eq!(response.status, 200);
        assert_eq!(response.header("content-type"), Some("text/html; charset=utf-8"));
        assert_eq!(response.header("content-security-policy"), Some(CONTENT_SECURITY_POLICY));
        assert_eq!(response.header("cache-control"), Some("no-cache"));
        assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
        // 是页面本身，不是错误体
        assert!(response.body.starts_with(b"<!doctype html>"), "{}", String::from_utf8_lossy(&response.body));
    }

    #[test]
    fn the_scripts_and_styles_are_served_with_their_types() {
        for (path, content_type) in [
            ("/app.mjs", "application/javascript; charset=utf-8"),
            ("/vendor/uplot.iife.min.js", "text/javascript; charset=utf-8"),
            ("/style.css", "text/css; charset=utf-8"),
            ("/vendor/uplot.min.css", "text/css; charset=utf-8"),
        ] {
            let response = call("GET", path);
            assert_eq!(response.status, 200, "{path}");
            assert_eq!(response.header("content-type"), Some(content_type), "{path}");
            assert!(!response.body.is_empty(), "{path}");
            // 策略头只管文档
            assert_eq!(response.header("content-security-policy"), None, "{path}");
        }
    }

    #[test]
    fn head_is_served_like_get_and_other_methods_are_refused() {
        let response = call("HEAD", "/");
        assert_eq!(response.status, 200);
        assert!(response.body.is_empty());
        assert_eq!(response.header("content-security-policy"), Some(CONTENT_SECURITY_POLICY));
        for path in ["/", "/app.mjs"] {
            let response = call("POST", path);
            assert_eq!(response.status, 405, "{path}");
            assert_eq!(response.header("allow"), Some("GET,HEAD"), "{path}");
        }
    }

    #[test]
    fn unknown_and_unsafe_paths_are_not_found() {
        // 没有的文件、测试文件（不嵌进去）、空的一段、隐藏文件、`..`
        for path in ["/nope", "/api/nope", "/test/chart.test.mjs", "/app.mjs/", "/vendor//uplot.min.css", "/.git/config", "/../Cargo.toml"] {
            let response = call("GET", path);
            let body: serde_json::Value = serde_json::from_slice(&response.body).unwrap_or(serde_json::Value::Null);
            assert_eq!((response.status, body["code"].as_str().unwrap_or("")), (404, "not_found"), "{path}");
        }
        // 分隔线编码过的穿越：解开后同样走不出 `web/`。这里只要求「不是 200」
        for path in ["/..%2F..%2FCargo.toml", "/vendor/..%2F..%2F..%2FCargo.toml", "/%2e%2e/Cargo.toml"] {
            assert_ne!(call("GET", path).status, 200, "{path}");
        }
    }

    #[test]
    fn asset_path_accepts_only_plain_file_names() {
        assert_eq!(asset_path("/app.mjs"), Some("app.mjs"));
        assert_eq!(asset_path("/vendor/uplot.min.css"), Some("vendor/uplot.min.css"));
        for path in ["", "/", "app.mjs", "/app.mjs/", "/vendor//x.css", "/../Cargo.toml", "/vendor/../../Cargo.toml", "/.git/config", "/a b.mjs", "/a%2Fb", "/a\\b", "/图.mjs"] {
            assert_eq!(asset_path(path), None, "{path:?}");
        }
    }

    #[test]
    fn text_files_declare_a_charset() {
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(content_type("app.mjs"), "application/javascript; charset=utf-8");
        assert_eq!(content_type("vendor/uplot.iife.min.js"), "text/javascript; charset=utf-8");
        assert_eq!(content_type("style.css"), "text/css; charset=utf-8");
        // 认不出的扩展名：二进制流，不带字符集
        assert_eq!(content_type("no.something-new"), "application/octet-stream");
    }
}
```

单元测试里读的是磁盘上的 `web/`（调试构建不内嵌），所以这个任务排在 Task 39–42 之后。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-api web`

预期：构建失败，`cannot find function http_router`（后面还有 `cannot find value CONTENT_SECURITY_POLICY`）。

- [ ] **Step 3：最小实现**

在测试模块上方写入：

```rust
//! 内嵌网页（架构说明 §6、规格 §5.4）：`web/` 目录在发布构建时编进二进制，经 `GET /` 提供。
//! 只挂在 HTTP 那一侧，Unix socket 上的路由里没有它。
//!
//! 调试构建不内嵌：rust-embed 直接从磁盘上的 `web/` 读。排除规则两边一样——`web/test/` 不提供。

use std::sync::Arc;

use axum::extract::Path;
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use rust_embed::RustEmbed;

use crate::proto::{ApiError, Backend};
use crate::router::api_router;

/// 响应头 `Content-Security-Policy` 的值。页面不带内联脚本与内联样式（Task 42 的测试守着），
/// 所以可以一律禁止：脚本与样式只认本站，接口只连本站，不嵌进别人的页面，也不提交表单。
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// `web/` 目录。相对路径从本 crate 的根算起。
#[derive(RustEmbed)]
#[folder = "../../web/"]
#[exclude = "test/*"]
struct Web;

/// HTTP 那一侧的路由：六个 API 端点，加上内嵌网页。Unix socket 上用的是 `api_router`。
pub fn http_router(backend: Arc<dyn Backend>) -> Router {
    api_router(backend).route("/", get(index)).route("/{*path}", get(asset))
}

/// `GET /`：页面本身，带内容安全策略。
async fn index() -> Response {
    file("index.html", true)
}

/// `GET /<文件>`：页面引到的脚本、样式、图表库。路径不合格或文件不存在都是 404。
async fn asset(Path(path): Path<String>) -> Response {
    match asset_path(&format!("/{path}")) {
        Some(name) => file(name, false),
        None => ApiError::NotFound.into_response(),
    }
}

/// URL 里的路径 → `web/` 下的文件名。只认一层层拼起来的普通文件名：任何一段是空的、以点开头
/// （`.`、`..`、隐藏文件），或者带着字母数字与 `.` `-` `_` 以外的字符，都不收。
/// 有了这一道，交给 rust-embed 的路径走不出 `web/`。
fn asset_path(path: &str) -> Option<&str> {
    let name = path.strip_prefix('/')?;
    let plain = |segment: &str| {
        !segment.is_empty() && !segment.starts_with('.') && segment.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    };
    name.split('/').all(plain).then_some(name)
}

/// 从 `web/` 里读出 `name`，连响应头一起给出。`page` 为真的是页面本身。
fn file(name: &str, page: bool) -> Response {
    let Some(file) = Web::get(name) else {
        return ApiError::NotFound.into_response();
    };
    let mut response = file.data.into_response();
    let headers = response.headers_mut();
    // 这几个文件名的类型都是写死的，解析不会失败；万一失败了按二进制流给
    headers.insert(header::CONTENT_TYPE, content_type(name).parse().unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")));
    // 每次都来问一次有没有变：换了版本，浏览器不会抱着旧脚本不放
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // 只按 `Content-Type` 解释，不许浏览器自己嗅探
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if page {
        headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CONTENT_SECURITY_POLICY));
    }
    response
}

/// 文件名 → `Content-Type`。文字类（HTML、CSS、JavaScript）带上字符集；认不出的扩展名按二进制流。
fn content_type(name: &str) -> String {
    let mime = mime_guess::from_path(name).first_or_octet_stream().to_string();
    let textual = mime.starts_with("text/") || matches!(mime.as_str(), "application/javascript" | "application/json");
    if textual { format!("{mime}; charset=utf-8") } else { mime }
}
```

> 勘误（2026-12-16，总览 E-88/E-89）：`api_router` 定义在 `router` 模块里、未在 crate 根重导出——`use crate::{api_router, …}` 编不过，改 `use crate::router::api_router;`；axum 0.8 的 `{*path}` 通配捕获不带前导斜杠（如 `app.mjs`），而 `asset_path` 收的是带斜杠的 URL 路径——处理器里补上 `format!("/{path}")`。

写法依据（对照 rust-embed 8.14.0、mime_guess 2.0.5、axum 0.8.1 的源码核实过，执行时仍以编译器为准）：

- rust-embed 的 `#[exclude]` 要 `include-exclude` 特性（子计划 1 Task 2 已开）。调试构建下它同样生效：`get` 先查排除规则，再去磁盘上读。
- `mime_guess` 给 `.mjs` 的是 `application/javascript`，给 `.js` 的是 `text/javascript`——两个都是合法的 JavaScript 类型，浏览器都认。
- `routing::get` 顺带处理 HEAD（正文去掉），别的方法回 405 并带 `Allow: GET,HEAD`。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-api web`

预期：`6 passed`。

哪个失败先看：

- `the_scripts_*` 里 `/app.mjs` 之类报 404：调试构建是从磁盘上读的，`#[folder = "../../web/"]` 要从 `crates/resguard-api/` 往上数两级才到仓库根下的 `web/`。目录结构变了就改这里。
- `/test/chart.test.mjs` 那一条返回了 200：`#[exclude = "test/*"]` 没写，或者 `Cargo.toml` 里没开 `include-exclude`。
- `head_*` 的正文不是空的：确认测试发的是 `HEAD`（`testsupport::call` 原样转发方法名）。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-api
git commit -m "feat: 内嵌网页的路由——GET / 与静态文件"
```

- [ ] **Step 6：写失败测试（接到守护进程上）**

`crates/resguard/tests/web.rs`：

```rust
//! 内嵌网页对着真的守护进程：开了 HTTP，页面引到的每个文件都拿得到，带对了响应头。

mod support;

use std::path::Path;
use std::process::{Command, Output};

use resguard_api::http1::Message;
use resguard_api::web::CONTENT_SECURITY_POLICY;
use support::{Daemon, QUIET, free_address, http_request};

/// 跑一次 `resguard <args…>`，运行时目录是 `runtime_dir`。
fn run(runtime_dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_resguard")).args(args).env("XDG_RUNTIME_DIR", runtime_dir).output().expect("启动 resguard")
}

/// `source` 里用双引号写着的站内路径：HTML 里是 `src="/…"`、`href="/…"`，模块里是 `from "./…"`。
/// 都换成以 `/` 开头。API 的路径（`/api/…`）不是文件，跳过；不是普通路径字符的也不收——
/// 模块里会有带双引号的正则（csv.mjs 的 CSV 转义），按引号劈开会劈出 `/g, '` 这样的碎片（勘误 E-91）。
fn quoted_paths(source: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(source);
    let mut paths = Vec::new();
    for rest in text.split('"').skip(1).step_by(2) {
        let path = match rest.strip_prefix("./") {
            Some(name) => format!("/{name}"),
            None => rest.to_owned(),
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_');
        if path.starts_with('/') && !path.starts_with("/api/") && path.chars().all(plain) && !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// 这个文件里还会引到别的文件：只有页面与模块脚本会。
fn leads_somewhere(path: &str) -> bool {
    path == "/" || path.ends_with(".mjs")
}

#[test]
fn every_file_the_page_reaches_for_is_served_over_http() {
    let listen = free_address();
    let daemon = Daemon::start_with_http(QUIET, &listen);
    // HTTP 开着之前没有网页
    assert!(http_request(&listen, "GET", "/").is_none());
    let output = run(&daemon.root, &["http", "on"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

    // 从页面出发，把页面引到的文件、以及模块再引到的模块都取一遍
    let mut queue = vec!["/".to_owned()];
    let mut fetched: Vec<(String, Message)> = Vec::new();
    while let Some(path) = queue.pop() {
        if fetched.iter().any(|(done, _)| *done == path) {
            continue;
        }
        let message = http_request(&listen, "GET", &path).unwrap_or_else(|| panic!("{path} 没有应答"));
        assert_eq!(message.status, 200, "{path}");
        assert_eq!(message.header("x-content-type-options"), Some("nosniff"), "{path}");
        if leads_somewhere(&path) {
            queue.extend(quoted_paths(&message.body));
        }
        fetched.push((path, message));
    }
    let message_of = |path: &str| fetched.iter().find(|(done, _)| done == path).map(|(_, message)| message);

    let page = message_of("/").expect("取到了页面");
    assert_eq!(page.header("content-type"), Some("text/html; charset=utf-8"));
    assert_eq!(page.header("content-security-policy"), Some(CONTENT_SECURITY_POLICY));
    assert!(page.body.starts_with(b"<!doctype html>"), "{}", String::from_utf8_lossy(&page.body));

    for (path, content_type) in [
        ("/app.mjs", "application/javascript; charset=utf-8"),
        ("/vendor/uplot.iife.min.js", "text/javascript; charset=utf-8"),
        ("/style.css", "text/css; charset=utf-8"),
        ("/vendor/uplot.min.css", "text/css; charset=utf-8"),
    ] {
        let message = message_of(path).unwrap_or_else(|| panic!("页面没有引到 {path}"));
        assert_eq!(message.header("content-type"), Some(content_type), "{path}");
        assert!(!message.body.is_empty(), "{path}");
    }
    // 模块脚本一层层引到的：最底下的 model 也到了浏览器
    let mut names: Vec<&str> = fetched.iter().map(|(path, _)| path.as_str()).collect();
    names.sort_unstable();
    for name in ["/api.mjs", "/chart.mjs", "/cores.mjs", "/csv.mjs", "/dom.mjs", "/latest.mjs", "/model.mjs", "/view.mjs"] {
        assert!(names.contains(&name), "{name} 没被引到：{names:?}");
    }

    // 没有的路径是 404；API 还在原处
    let missing = http_request(&listen, "GET", "/nope").expect("有应答");
    assert_eq!(missing.status, 404);
    let api = http_request(&listen, "GET", "/api/status").expect("有应答");
    assert_eq!(api.status, 200);
}
```

> 勘误（2026-12-16，总览 E-91）：`quoted_paths` 只按引号劈开会把模块里带双引号的正则（`csv.mjs` 的 CSV 转义 `/"/g`）劈成 `/g, '` 这样的碎片去请求——加一道「普通路径字符」（字母数字与 `/` `.` `-` `_`）的过滤，断言语义不动。

- [ ] **Step 7：确认失败**

Run: `cargo test -p resguard --test web`

预期：`FAILED`，`every_file_*` 的 `left: 404` 对 `right: 200`——HTTP 上跑的还是只有 API 的路由，`GET /` 回 404。

- [ ] **Step 8：最小实现**

只改 `crates/resguard/src/daemon/launch.rs`，两处。

(a) `launch.rs` 自己的 `use resguard_api::{ … }` 列表里加上 `web`（`daemon/mod.rs` 没有 `web` 这个子模块，`use super::` 解析不到）。

(b) `serve_until_signal` 里，从 `let backend` 到 `tokio::pin!(http);` 的六行换成：

```rust
    // 两个路由（架构说明 §6）：Unix socket 上只有 API；网页连 API 一起走 HTTP
    // 计划写成 `Arc::clone(shared)`：泛型推断处不做 unsize 强转，还是得经 `shared.clone()`（勘误 E-90）
    let backend: Arc<dyn Backend> = shared.clone();
    let unix = serve::serve_unix(socket, api_router(Arc::clone(&backend)));
    tokio::pin!(unix);
    let http = serve::supervise_http(shared.http_wanted(), listen, web::http_router(backend), Arc::clone(shared), HTTP_RETRY);
    tokio::pin!(http);
```

- [ ] **Step 9：确认通过**

Run: `cargo test -p resguard --test web`

预期：`1 passed`。

哪个失败先看：

- 报「没被引到：[…]」而列出的名字里有 `…mjs`：那个模块的 `import` 路径写错了，或者 `web/` 下少了文件。页面测试（Task 42）只核对 `index.html` 引到的四个，这里才看到模块之间的引用。
- `HTTP` 开关那一步失败：看守护进程的 stderr，端口要用 `free_address()` 挑。

- [ ] **Step 10：提交**

```bash
git add crates
git commit -m "feat: 内嵌网页经 HTTP 提供"
```

**人工检查（不计入步骤，在开发机上做，CI 上做不了）。** 开发机上要是已经有实例在跑，先停掉它，或者用 `--config` 指一份把 `http_listen` 改成别的端口的配置。起一个守护进程并开 HTTP：

```bash
resguard daemon &
resguard http on
```

浏览器打开命令给出的地址，逐项看：

1. **页首**：采样时间每秒在走；四枚状态标签各带图标；四张读数卡有读数，下面一行小字说明目标。
2. **两张趋势图**：各有一条整机线（CPU 图另有 ResGuard 自身线）、一条虚线目标线、一条浅色死区带。指针停在图上，旁边的提示框写出时刻与读数；贴着左右边缘时提示框不出框。
3. **刻度**：预设选「5 分钟」时横轴刻度带秒，选「24 小时」时带日期；相邻两个刻度的文字不叠在一起。
4. **表格**：点「表格」，图下面展开一张表，最多 50 行，新的在前；再点收起。图本身一直在。
5. **时间窗**：五个预设按钮，按下的是反色；点别的，图跟着换区间。
6. **自己填区间**：只填一个时间，或者起点不早于终点，提示行说出原因；填对了图换过去，预设按钮全部弹起。
7. **导出 CSV**：浏览器存下 `resguard-<起>_<止>.csv`，提示行说导出了几个点；文件第一行是表头，每行一个点，时间是 UTC。
8. **控制**：开关与目标 `−` `+` 好用，目标到 1 或 99 时对应的那一头按不动；读数卡跟着变。
9. **亮色与暗色**：系统切到暗色再切回来，页面与两张图跟着换色，没有残留。
10. **断线**：`resguard http off` 之后提示行出现「取状态失败：…」；`resguard http on` 之后提示自己消失（最多等 8 秒）。
11. **浏览器工具**：控制台里没有内容安全策略的违规报告；网络面板里文档的响应头有 `content-security-policy`。
12. **窄窗口**：把窗口拉到 400 像素宽，没有横向滚动条，各核条自动换列。
13. **读屏软件（有的话）**：状态标签、各核条的读数、提示行的新内容都念得出来。

> 勘误（2026-12-16，总览 E-101）：第 8 项的端点半句有前提。配置校验要求 `deadband < min(target_cpu, 100 − target_cpu)`，而运行时修改只能改 target_cpu、改不了 deadband，所以默认死区 5 下目标只能到 6–94：`PUT` 95 或 5 回 400，网页上目标在 94 时 `+` 不灰，点下去提示行报「控制请求失败：control.deadband：必须小于 min(target_cpu, 100 − target_cpu)，实际 5」。要在 1 或 99 验「按不动」，先把配置文件的 deadband 调到小于 1（实测用 0.5）：98 点 `+` 到 99 后 `+` 置灰，2 点 `−` 到 1 后 `−` 置灰，再点无变化，读数卡跟着变。端点上守护进程的行为：目标 99 时 worker 升到上限、CPU 贴 100%；目标 1 时 worker 降到 1、CPU 在 1% 上下。

哪一项不对，回到对应的任务去修，修完把那个任务的测试再跑一遍。

## 子计划 4 完成标准

- [ ] `cargo test --workspace` 全绿；`cargo clippy --workspace --all-targets -- -D warnings` 无输出；`cargo fmt --check` 无输出。
- [ ] `resguard status`、`resguard status --json`、`resguard http on|off`、`resguard cleanup [--older-than DAYS]` 的行为与 README「命令」一节一致；守护进程没在运行时都以退出码 1 结束并说明原因。
- [ ] `resguard tui` 在真终端里打开：状态栏、CPU 趋势图、内存趋势图、各核条形图、事件列表都在，`s`、`+`、`-`、`1`–`5`、`q` 都好用（人工检查清单见 Task 38）。
- [ ] `node --test web/test/model.test.mjs web/test/csv.test.mjs web/test/chart.test.mjs web/test/view.test.mjs web/test/api.test.mjs web/test/latest.test.mjs web/test/page.test.mjs` 全绿（`tests 29`、`pass 29`）。
- [ ] `cargo test -p resguard-api web` 与 `cargo test -p resguard --test web` 全绿。
- [ ] 浏览器打开 `http://127.0.0.1:<端口>/`：与 TUI 对等的面板都在，区间选择、表格视图与 CSV 导出可用，亮色与暗色主题都看过（人工检查清单见 Task 43）。
- [ ] `git log --oneline` 能看到 Task 35–43 各自的提交。
