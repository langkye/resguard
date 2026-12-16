# ResGuard Phase 1 实现计划 · 子计划 1：工作区、模型、采集、控制器、配置

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 建立三 crate 工作区，并完成 `resguard-core` 中不依赖进程与 SQLite 的部分：数据模型、采集器、控制回路、配置。

**Architecture:** 范围、提议与任务索引见[实现计划总览](2026-12-15-resguard-implementation.md)。本子计划只写 `resguard-core` 的纯逻辑与采集器；`controller` 是纯函数（状态按值进、按值出），不感知平台，可仿真。设计依据：[设计规格](../specs/2026-12-14-resguard-design.md) §3、§4、§6，[架构说明](../../architecture.md) §3、§4。

**Tech Stack:** Rust stable（edition 2021）、`serde` / `serde_json`、`libc`、`toml`；macOS 采集器另用 `mach2`。

---

## 执行约定

- 每个任务按五步一组推进：写失败测试 → 确认失败 → 最小实现 → 确认通过 → 提交；任务大就再来一组，步骤编号接着往下排。Task 1 只装工具链，两步，没有提交。Rust 单元测试写在源文件末尾的 `#[cfg(test)] mod tests`。
- **RED 的写法**：「Step 1」只创建文件并写入测试模块，此时被测函数尚不存在。「Step 3」在测试模块上方写入实现。
- 每个任务结束时 `cargo test -p resguard-core` 必须全绿再提交。提交信息格式 `<type>: <描述>`，不加署名行。
- 本计划的代码**全部未经编译验证**：写计划这一轮的授权只有文档。执行时以测试为准：测试描述的行为来自设计基线，不得为了让代码通过而改测试；确需调整测试时在该任务的提交信息里写明原因。
- 浮点比较统一用各测试模块里的 `close(a, b)`（误差 < 1e-3），不用 `==`。
- 类型与函数名是后续子计划的接口，执行时不要改名。

## Task 1：准备 Rust 工具链（授权已于 2026-12-16 给出；不含代码）

**Files:** 无仓库文件改动。

> Rust 与 zig 工具链的安装是阶段 6 的进入条件之一，用户已于 2026-12-16 授权。写计划与修订计划的那几轮都不装东西；本任务在用户明确说「开始实现」之后才执行。
>
> 写计划用的这台开发机上已经有一部分：2026-12-16 核对时，`rustup` 与 `stable-aarch64-apple-darwin` 工具链（2026-12-15 装入，带 rustfmt、clippy）已经在，两个 musl target、zig、cargo-zigbuild 还没有。所以先查一遍，已经装好的那几样不用再装。

- [ ] **Step 1：查一遍，缺什么装什么**（设计规格 §10）

```bash
rustup --version && rustup target list --installed && rustup component list --installed
zig version; cargo zigbuild --version
```

预期：最后一行命令找不到（`command not found`），其余几行有输出；已装的 target 里没有 `musl`，组件里有 `rustfmt` 与 `clippy`。哪一行命令找不到、哪一项没列出来，就是缺的那一样。全缺（新机器）时照下面装；只缺几样就只跑对应的那几行：

```bash
brew install rustup zig cargo-zigbuild
rustup-init -y            # Homebrew 的 rustup 只是安装器，工具链由它装入 ~/.cargo
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
rustup component add rustfmt clippy
```

- [ ] **Step 2：确认**（新开一个 shell，使 `~/.cargo/bin` 进入 `PATH`）

```bash
rustc --version && cargo --version && cargo-zigbuild --version && zig version
```

预期：四行版本号，`rustc` 为 stable。无提交。

## Task 2：三 crate 工作区骨架

**Files:**
- Create: `Cargo.toml`
- Create: `crates/resguard-core/Cargo.toml`、`crates/resguard-core/src/lib.rs`
- Create: `crates/resguard-api/Cargo.toml`、`crates/resguard-api/src/lib.rs`
- Create: `crates/resguard/Cargo.toml`、`crates/resguard/src/lib.rs`、`crates/resguard/src/main.rs`
- Create: `crates/resguard/tests/cli.rs`
- Create: `Cargo.lock`（workspace 含二进制，锁文件入库以保证构建可复现；Task 2 提交时一并纳入）
- Modify: `.gitignore`（追加 `/target`）

- [ ] **Step 1：写失败测试**——`crates/resguard/tests/cli.rs`

```rust
use std::process::Command;

#[test]
fn version_flag_prints_name_and_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard")).arg("--version").output().expect("启动 resguard");
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).expect("stdout 是 UTF-8");
    assert_eq!(stdout.trim(), format!("resguard {}", env!("CARGO_PKG_VERSION")));
}
```

- [ ] **Step 2：确认失败**——此时没有 `src/main.rs`，整个包无法构建。

Run: `cargo test -p resguard`
预期：构建失败，报错含 `can't find` 与 `resguard`。

- [ ] **Step 3：最小实现**

`Cargo.toml`（workspace 依赖一次列全，后续子计划不再改动此文件）：

```toml
[workspace]
resolver = "2"
members = ["crates/resguard-core", "crates/resguard-api", "crates/resguard"]

[workspace.package]
version = "0.1.0"
edition = "2021"
license = "MIT"
publish = false

[workspace.dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
libc = "0.2"
rusqlite = { version = "0.32", features = ["bundled"] }
toml = "0.8"
notify = "7"
resguard-core = { path = "crates/resguard-core" }
resguard-api = { path = "crates/resguard-api" }
tokio = { version = "1", features = ["rt", "macros", "signal", "time", "sync", "net", "io-util"] }
axum = { version = "0.8", default-features = false, features = ["http1", "tokio", "json"] }
clap = { version = "4", features = ["derive"] }
ratatui = "0.29"
crossterm = "0.28"

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
panic = "abort"
strip = true
```

`crates/resguard-core/Cargo.toml`：

```toml
[package]
name = "resguard-core"
version.workspace = true
edition.workspace = true
license.workspace = true
publish.workspace = true

[dependencies]
serde = { workspace = true }
serde_json = { workspace = true }
libc = { workspace = true }
rusqlite = { workspace = true }
toml = { workspace = true }
notify = { workspace = true }

[target.'cfg(target_os = "macos")'.dependencies]
mach2 = "0.8"

[dev-dependencies]
tempfile = "3"
```

`crates/resguard-api/Cargo.toml`：

```toml
[package]
name = "resguard-api"
version.workspace = true
edition.workspace = true
license.workspace = true
publish.workspace = true

[dependencies]
resguard-core = { workspace = true }
axum = { workspace = true }
tokio = { workspace = true }
# 内嵌网页（子计划 4 Task 43）。`include-exclude` 是 `#[exclude]` 属性的前提：网页的测试文件不嵌进二进制
rust-embed = { version = "8", features = ["include-exclude"] }
mime_guess = "2"
serde = { workspace = true }
serde_json = { workspace = true }
```

`crates/resguard/Cargo.toml`：

```toml
[package]
name = "resguard"
version.workspace = true
edition.workspace = true
license.workspace = true
publish.workspace = true

[lib]
path = "src/lib.rs"

[[bin]]
name = "resguard"
path = "src/main.rs"

[dependencies]
resguard-core = { workspace = true }
resguard-api = { workspace = true }
clap = { workspace = true }
ratatui = { workspace = true }
crossterm = { workspace = true }
tokio = { workspace = true }
serde = { workspace = true }
serde_json = { workspace = true }

[dev-dependencies]
tempfile = "3"
```

三个源文件。`crates/resguard-core/src/lib.rs`：

```rust
//! ResGuard 核心库：采集、控制、负载执行、存储、配置。系统相关代码只在 `collector` 与 `load` 内。
```

`crates/resguard-api/src/lib.rs`：

```rust
//! ResGuard API：Unix socket 与 HTTP 共用的路由、JSON 端点、内嵌网页。
```

`crates/resguard/src/lib.rs` 与 `crates/resguard/src/main.rs`：

```rust
//! ResGuard 二进制的库部分：CLI、守护进程装配、TUI。
```

```rust
use clap::Parser;

#[derive(Parser)]
#[command(name = "resguard", version, about = "把 CPU 与内存利用率维持在设定水平线的轻量守护进程")]
struct Cli {}

fn main() {
    Cli::parse();
}
```

`.gitignore` 追加一行 `/target`。

- [ ] **Step 4：确认通过**

Run: `cargo test --workspace`
预期：`tests/cli.rs` 的 `test result: ok. 1 passed`；其余各段为 `running 0 tests`。

- [ ] **Step 5：提交**

```bash
git add Cargo.toml crates .gitignore
git commit -m "chore: 初始化三 crate 工作区骨架"
```

## Task 3：数据模型 `Snapshot`

**Files:**
- Create: `crates/resguard-core/src/model.rs`
- Modify: `crates/resguard-core/src/lib.rs`（加 `pub mod model;`）

- [ ] **Step 1：写失败测试**——`model.rs` 只写下面的测试模块（`lib.rs` 先加 `pub mod model;`）

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Snapshot {
        Snapshot {
            ts: 1_000,
            cpu_total: 40.0,
            cpu_iowait: 1.5,
            cpu_cores: vec![50.0, 30.0],
            mem_total: 100,
            mem_used: 40,
            mem_available: 60,
            swap_total: 10,
            swap_used: 2,
            loadavg1: 0.5,
            loadavg5: 0.4,
            loadavg15: 0.3,
            load_worker: 25.0,
            load_holder: 0.5,
        }
    }

    #[test]
    fn json_round_trip_keeps_every_field() {
        let text = serde_json::to_string(&sample()).unwrap();
        let back: Snapshot = serde_json::from_str(&text).unwrap();
        assert_eq!(back, sample());
    }

    #[test]
    fn json_uses_snake_case_column_names() {
        let text = serde_json::to_string(&sample()).unwrap();
        for key in ["cpu_total", "cpu_iowait", "cpu_cores", "mem_available", "swap_used", "loadavg15", "load_worker", "load_holder"] {
            assert!(text.contains(&format!("\"{key}\":")), "缺少字段 {key}: {text}");
        }
    }

    #[test]
    fn external_cpu_subtracts_resguard_own_contribution() {
        assert_eq!(sample().external_cpu(), 14.5);
    }

    #[test]
    fn external_cpu_never_goes_negative() {
        let mut s = sample();
        s.load_worker = 60.0;
        s.load_holder = 5.0;
        assert_eq!(s.external_cpu(), 0.0);
    }

    #[test]
    fn ncpu_comes_from_core_count_with_minimum_one() {
        assert_eq!(sample().ncpu(), 2);
        let mut s = sample();
        s.cpu_cores.clear();
        assert_eq!(s.ncpu(), 1);
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core model`
预期：构建失败，`cannot find type Snapshot`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
use serde::{Deserialize, Serialize};

/// 每秒一条的采样快照（架构说明 §3）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Unix 毫秒
    pub ts: i64,
    /// 整机 CPU 利用率 0.0–100.0（user + system + nice）
    pub cpu_total: f32,
    /// iowait 百分比，单独列，不计入 `cpu_total`
    pub cpu_iowait: f32,
    pub cpu_cores: Vec<f32>,
    pub mem_total: u64,
    /// = mem_total − MemAvailable
    pub mem_used: u64,
    pub mem_available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub loadavg1: f32,
    pub loadavg5: f32,
    pub loadavg15: f32,
    /// ResGuard 自身 CPU worker 贡献的整机百分比
    pub load_worker: f32,
    /// holder 进程贡献的整机百分比（不含在 `load_worker` 内，定案 H2）
    pub load_holder: f32,
}

impl Snapshot {
    /// 面板上的"真实"外部 CPU：cpu_total − load_worker − load_holder（架构说明 §4.1）。
    pub fn external_cpu(&self) -> f32 {
        (self.cpu_total - self.load_worker - self.load_holder).max(0.0)
    }

    /// 逻辑核数；`cpu_cores` 为空时至少按 1 计。
    pub fn ncpu(&self) -> usize {
        self.cpu_cores.len().max(1)
    }
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core model`
预期：`5 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: Snapshot 数据模型"
```

## Task 4：`/proc` 文本解析器

**Files:**
- Create: `crates/resguard-core/src/collector/mod.rs`（本任务只写 `pub mod proc;`）、`crates/resguard-core/src/collector/proc.rs`
- Modify: `crates/resguard-core/src/lib.rs`（加 `pub mod collector;`）

- [ ] **Step 1：写失败测试**——`proc.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;

    const STAT_T0: &str = "cpu  100 0 100 700 0 0 100 0 0 0\ncpu0 50 0 50 350 0 0 50 0 0 0\ncpu1 50 0 50 350 0 0 50 0 0 0\nintr 12345\nctxt 6789\n";
    const STAT_T1: &str = "cpu  250 0 250 900 0 0 100 0 0 0\ncpu0 125 0 125 450 0 0 50 0 0 0\ncpu1 125 0 125 450 0 0 50 0 0 0\n";
    const MEMINFO: &str = "MemTotal:        2048000 kB\nMemFree:          400000 kB\nMemAvailable:    1228800 kB\nBuffers:           20000 kB\nSwapCached:        10000 kB\nSwapTotal:       1048576 kB\nSwapFree:         524288 kB\n";
    const PID_STAT: &str = "4242 (resguard wor) S 1 4242 4242 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 1 0 12 0\n";

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn parse_stat_returns_aggregate_and_each_core() {
        let (total, cores) = parse_stat(STAT_T0).unwrap();
        assert_eq!(total.user, 100);
        assert_eq!(cores.len(), 2);
        assert_eq!(cores[1].idle, 350);
    }

    #[test]
    fn parse_line_rejects_lines_that_are_not_cpu_time() {
        assert_eq!(CpuTimes::parse_line("intr 12345"), None);
        assert_eq!(CpuTimes::parse_line("cpu 1 2 3"), None);
    }

    #[test]
    fn busy_counts_user_nice_system_and_excludes_iowait() {
        let (t, _) = parse_stat(STAT_T0).unwrap();
        assert_eq!(t.busy(), 200);
        assert_eq!(t.total(), 1000);
    }

    #[test]
    fn diff_percent_is_busy_over_total_delta() {
        let (prev, prev_cores) = parse_stat(STAT_T0).unwrap();
        let (cur, cur_cores) = parse_stat(STAT_T1).unwrap();
        let (busy, iowait) = diff_percent(&prev, &cur).unwrap();
        assert!(close(busy, 60.0), "{busy}"); // 忙 +300，总量 +500
        assert!(close(iowait, 0.0));
        assert!(close(diff_percent(&prev_cores[0], &cur_cores[0]).unwrap().0, 60.0));
    }

    #[test]
    fn diff_percent_is_none_when_no_time_has_passed() {
        let (t, _) = parse_stat(STAT_T0).unwrap();
        assert_eq!(diff_percent(&t, &t), None);
    }

    #[test]
    fn parse_meminfo_converts_kb_to_bytes_and_derives_swap_used() {
        let mem = parse_meminfo(MEMINFO).unwrap();
        assert_eq!(mem.mem_total, 2048000 * 1024);
        assert_eq!(mem.mem_available, 1228800 * 1024);
        assert_eq!(mem.swap_total, 1048576 * 1024);
        assert_eq!(mem.swap_used, 524288 * 1024);
    }

    #[test]
    fn parse_meminfo_requires_total_and_available_and_allows_no_swap() {
        assert_eq!(parse_meminfo("MemTotal: 1 kB\n"), None);
        let mem = parse_meminfo("MemTotal: 100 kB\nMemAvailable: 40 kB\n").unwrap();
        assert_eq!((mem.swap_total, mem.swap_used), (0, 0));
    }

    #[test]
    fn parse_loadavg_reads_three_averages() {
        let load = parse_loadavg("0.52 0.58 0.59 1/234 5678\n").unwrap();
        assert!(close(load.0, 0.52) && close(load.1, 0.58) && close(load.2, 0.59));
        assert_eq!(parse_loadavg("garbage"), None);
    }

    #[test]
    fn parse_pid_stat_finds_cpu_fields_after_a_comm_with_spaces() {
        assert_eq!(parse_pid_stat(PID_STAT), Some((5, 3)));
        assert_eq!(parse_pid_stat("no comm here"), None);
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core collector::proc`
预期：构建失败，`cannot find function parse_stat`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! Linux `/proc` 的文本解析。纯函数，任何平台都能测。

/// `/proc/stat` 一行 CPU 时间，单位：时钟滴答。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    /// 解析 `cpu  …` 或 `cpu0 …` 行；标签不是 CPU 行或字段不足 8 个时返回 `None`。
    pub fn parse_line(line: &str) -> Option<CpuTimes> {
        let mut fields = line.split_ascii_whitespace();
        let label = fields.next()?;
        let is_cpu = label == "cpu" || label.strip_prefix("cpu").is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()));
        if !is_cpu {
            return None;
        }
        let mut v = [0u64; 8];
        for slot in &mut v {
            *slot = fields.next()?.parse().ok()?;
        }
        let [user, nice, system, idle, iowait, irq, softirq, steal] = v;
        Some(CpuTimes { user, nice, system, idle, iowait, irq, softirq, steal })
    }

    /// 规格口径的"忙"：user + nice + system。iowait 不计入。
    pub fn busy(&self) -> u64 {
        self.user + self.nice + self.system
    }

    pub fn total(&self) -> u64 {
        self.busy() + self.idle + self.iowait + self.irq + self.softirq + self.steal
    }
}

/// 两个采样点的百分比：(忙, iowait)。总增量为 0 时返回 `None`。
pub fn diff_percent(prev: &CpuTimes, cur: &CpuTimes) -> Option<(f32, f32)> {
    let total = cur.total().checked_sub(prev.total())?;
    if total == 0 {
        return None;
    }
    let share = |then: u64, now: u64| (now.saturating_sub(then) as f32 / total as f32 * 100.0).clamp(0.0, 100.0);
    Some((share(prev.busy(), cur.busy()), share(prev.iowait, cur.iowait)))
}

/// 解析 `/proc/stat`：第一行汇总 + 各核。
pub fn parse_stat(text: &str) -> Option<(CpuTimes, Vec<CpuTimes>)> {
    let mut aggregate = None;
    let mut cores = Vec::new();
    for line in text.lines() {
        let Some(times) = CpuTimes::parse_line(line) else { continue };
        if line.starts_with("cpu ") {
            aggregate = Some(times);
        } else {
            cores.push(times);
        }
    }
    aggregate.map(|a| (a, cores))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemInfo {
    pub mem_total: u64,
    pub mem_available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

/// 解析 `/proc/meminfo`（kB → 字节）。缺少 `MemTotal` 或 `MemAvailable` 返回 `None`；没有 swap 时为 0。
pub fn parse_meminfo(text: &str) -> Option<MemInfo> {
    let kb = |key: &str| -> Option<u64> {
        let line = text.lines().find(|l| l.starts_with(key))?;
        line.split_ascii_whitespace().nth(1)?.parse().ok()
    };
    let mem_total = kb("MemTotal:")?;
    let mem_available = kb("MemAvailable:")?;
    let swap_total = kb("SwapTotal:").unwrap_or(0);
    Some(MemInfo {
        mem_total: mem_total * 1024,
        mem_available: mem_available * 1024,
        swap_total: swap_total * 1024,
        swap_used: swap_total.saturating_sub(kb("SwapFree:").unwrap_or(0)) * 1024,
    })
}

/// 解析 `/proc/loadavg` 的前三个数。
pub fn parse_loadavg(text: &str) -> Option<(f32, f32, f32)> {
    let mut numbers = text.split_ascii_whitespace().map(|token| token.parse::<f32>().ok());
    let first = numbers.next()??;
    let second = numbers.next()??;
    let third = numbers.next()??;
    Some((first, second, third))
}

/// 解析 `/proc/<pid>/stat`，返回 (utime, stime)。进程名可能含空格与括号，所以从最后一个 `)` 之后取字段。
pub fn parse_pid_stat(text: &str) -> Option<(u64, u64)> {
    let after_comm = text.rsplit_once(')')?.1;
    // ')' 之后依次是 state ppid pgrp session tty_nr tpgid flags minflt cminflt majflt cmajflt utime stime
    let mut fields = after_comm.split_ascii_whitespace().skip(11);
    let utime = fields.next()?.parse().ok()?;
    let stime = fields.next()?.parse().ok()?;
    Some((utime, stime))
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core collector::proc`
预期：`9 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: /proc 文本解析器"
```

## Task 5：两点差分与首采样基线（L2）

**Files:**
- Create: `crates/resguard-core/src/collector/delta.rs`
- Modify: `crates/resguard-core/src/collector/mod.rs`（加 `pub mod delta;`）

- [ ] **Step 1：写失败测试**——`delta.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn times(user: u64, idle: u64) -> CpuTimes {
        CpuTimes { user, idle, ..Default::default() }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn first_reading_is_warmup_without_data() {
        let mut delta = CpuDelta::new();
        assert_eq!(delta.push(times(100, 900), vec![times(100, 900); 2], 0), None);
    }

    #[test]
    fn second_reading_yields_percent_over_the_interval() {
        let mut delta = CpuDelta::new();
        delta.push(times(100, 900), vec![times(100, 900); 2], 0);
        let sample = delta.push(times(200, 1800), vec![times(200, 1800); 2], 1000).unwrap();
        assert!(close(sample.busy, 10.0), "{:?}", sample.busy); // 忙 +100，总量 +1000
        assert!(close(sample.iowait, 0.0));
        assert_eq!(sample.cores.len(), 2);
        assert!(close(sample.cores[1], 10.0));
    }

    #[test]
    fn core_count_change_resets_to_warmup() {
        let mut delta = CpuDelta::new();
        delta.push(times(100, 900), vec![times(100, 900); 2], 0);
        assert_eq!(delta.push(times(100, 900), vec![times(100, 900); 4], 1000), None);
        let sample = delta.push(times(200, 1700), vec![times(200, 1700); 4], 2000).unwrap();
        assert_eq!(sample.cores.len(), 4);
    }

    #[test]
    fn reset_forces_warmup_again() {
        let mut delta = CpuDelta::new();
        delta.push(times(100, 900), vec![times(100, 900)], 0);
        delta.reset();
        assert_eq!(delta.push(times(100, 900), vec![times(100, 900)], 1000), None);
    }

    #[test]
    fn a_pid_is_measured_only_from_its_second_reading() {
        let mut delta = ProcDelta::default();
        assert_eq!(delta.push(7, 100, 10.0, 0, 2), None);
        // 10 个滴答 = 100 ms CPU；100 ms / 1000 ms × 100% / 2 核 = 5%
        let percent = delta.push(7, 110, 10.0, 1000, 2).unwrap();
        assert!(close(percent, 5.0), "{percent}");
    }

    #[test]
    fn a_forgotten_pid_starts_over_from_a_new_baseline() {
        let mut delta = ProcDelta::default();
        delta.push(7, 100, 10.0, 0, 1);
        delta.retain(std::iter::empty());
        assert_eq!(delta.push(7, 400, 10.0, 1000, 1), None);
    }

    #[test]
    fn counters_going_backwards_yield_no_data() {
        let mut delta = ProcDelta::default();
        delta.push(7, 100, 10.0, 0, 1);
        assert_eq!(delta.push(7, 90, 10.0, 1000, 1), None);
    }
}
```

> 勘误（2026-12-16）：本测试的第二次读数原写 `times(200, 1700)`。`times(user, idle)` 的总量 = user + idle，原值得忙增量 100 / 总量增量 900 ≈ 11.11%，与注释「忙 +100，总量 +1000」和断言 10.0 矛盾；已改为 `times(200, 1800)`，断言未动。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core collector::delta`
预期：构建失败，`cannot find type CpuDelta`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! 两点差分。纯逻辑：读数由调用方读入并传入。

use std::collections::HashMap;

use super::proc::{diff_percent, CpuTimes};

/// 一个采样区间的 CPU 利用率（百分比）。
#[derive(Debug, Clone, PartialEq)]
pub struct CpuSample {
    pub busy: f32,
    pub iowait: f32,
    pub cores: Vec<f32>,
}

/// `/proc/stat` 读数的两点差分状态。
#[derive(Debug, Default)]
pub struct CpuDelta {
    prev: Option<(CpuTimes, Vec<CpuTimes>, i64)>,
}

impl CpuDelta {
    pub fn new() -> Self {
        Self::default()
    }

    /// 推入一次读数。首个读数只记基线并返回 `None`（L2：首采样点不产出数据）。
    /// 核数变化、时间没有前进或总增量为 0 时同样只记基线。
    pub fn push(&mut self, aggregate: CpuTimes, cores: Vec<CpuTimes>, now_ms: i64) -> Option<CpuSample> {
        // 先把本次读数记为基线：之后的任何"不产出数据"都不会沿用旧基线
        let prev = self.prev.replace((aggregate, cores.clone(), now_ms))?;
        if prev.1.len() != cores.len() || now_ms <= prev.2 {
            return None;
        }
        let (busy, iowait) = diff_percent(&prev.0, &aggregate)?;
        let per_core = prev.1.iter().zip(&cores).map(|(p, c)| diff_percent(p, c).map(|d| d.0)).collect::<Option<Vec<_>>>()?;
        Some(CpuSample { busy, iowait, cores: per_core })
    }

    pub fn reset(&mut self) {
        self.prev = None;
    }
}

/// 自有进程 CPU 时间 → 整机百分比。首次见到的 pid 只记基线并返回 `None`（本 tick 该进程按 0 计）。
#[derive(Debug, Default)]
pub struct ProcDelta {
    prev: HashMap<u32, (u64, i64)>,
}

impl ProcDelta {
    /// `unit_ms` 是一个 `cpu_units` 对应的毫秒数（滴答按 `1000 / clk_tck`，纳秒按 `0.000001`）。
    pub fn push(&mut self, pid: u32, cpu_units: u64, unit_ms: f64, now_ms: i64, ncpu: usize) -> Option<f32> {
        let prev = self.prev.insert(pid, (cpu_units, now_ms))?;
        let elapsed_ms = now_ms - prev.1;
        let delta = cpu_units.checked_sub(prev.0)?;
        if elapsed_ms <= 0 || ncpu == 0 || unit_ms <= 0.0 {
            return None;
        }
        Some(((delta as f64 * unit_ms / elapsed_ms as f64) * 100.0 / ncpu as f64) as f32)
    }

    /// 丢掉不在 `pids` 中的 pid 的基线。
    pub fn retain(&mut self, pids: impl Iterator<Item = u32>) {
        let keep: Vec<u32> = pids.collect();
        self.prev.retain(|pid, _| keep.contains(pid));
    }
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core collector::delta`
预期：`7 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 两点差分与首采样基线"
```

## Task 6：Linux 与 macOS 采集器

**Files:**
- Modify: `crates/resguard-core/src/collector/mod.rs`（加 `Collector` trait 与平台模块声明）
- Create: `crates/resguard-core/src/collector/linux.rs`、`crates/resguard-core/src/collector/macos.rs`

- [ ] **Step 1：写失败测试**

`collector/linux.rs` 只写下面的测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    const STAT_T0: &str = "cpu  100 0 100 700 0 0 100 0 0 0\ncpu0 50 0 50 350 0 0 50 0 0 0\ncpu1 50 0 50 350 0 0 50 0 0 0\n";
    const STAT_T1: &str = "cpu  250 0 250 900 0 0 100 0 0 0\ncpu0 125 0 125 450 0 0 50 0 0 0\ncpu1 125 0 125 450 0 0 50 0 0 0\n";
    const MEMINFO: &str = "MemTotal:        2048000 kB\nMemAvailable:    1228800 kB\nSwapTotal:       1048576 kB\nSwapFree:         524288 kB\n";
    const LOADAVG: &str = "0.52 0.58 0.59 1/234 5678\n";
    const PID_T0: &str = "7 (worker) S 1 0 0 0 -1 0 0 0 0 0 100 0 0 0 20 0 1 0\n";
    const PID_T1: &str = "7 (worker) S 1 0 0 0 -1 0 0 0 0 0 110 0 0 0 20 0 1 0\n";

    fn fixture() -> (tempfile::TempDir, LinuxCollector) {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [("stat", STAT_T0), ("meminfo", MEMINFO), ("loadavg", LOADAVG)] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        std::fs::create_dir(dir.path().join("7")).unwrap();
        std::fs::write(dir.path().join("7").join("stat"), PID_T0).unwrap();
        let collector = LinuxCollector::with_root(dir.path().to_path_buf(), 100);
        (dir, collector)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn data(result: SampleResult) -> Snapshot {
        match result {
            SampleResult::Data(s) => *s,
            other => panic!("应产出数据，实际 {other:?}"),
        }
    }

    #[test]
    fn first_sample_is_warmup() {
        let (_dir, mut c) = fixture();
        assert_eq!(c.sample(&ProcIds::default(), 0), SampleResult::Warmup);
    }

    #[test]
    fn second_sample_produces_a_snapshot_from_the_interval() {
        let (dir, mut c) = fixture();
        c.sample(&ProcIds::default(), 0);
        std::fs::write(dir.path().join("stat"), STAT_T1).unwrap();
        let s = data(c.sample(&ProcIds::default(), 1000));
        assert!(close(s.cpu_total, 60.0));
        assert_eq!(s.cpu_cores.len(), 2);
        assert_eq!(s.ts, 1000);
        assert_eq!(s.mem_total, 2048000 * 1024);
        assert_eq!(s.mem_used, (2048000 - 1228800) * 1024);
        assert_eq!(s.swap_used, 524288 * 1024);
        assert!((s.loadavg1 - 0.52).abs() < 1e-6);
    }

    #[test]
    fn own_worker_cpu_is_reported_as_machine_percent() {
        // 10 个滴答 = 100 ms；100 ms / 1000 ms × 100% / 2 核 = 5%
        let (dir, mut c) = fixture();
        let procs = ProcIds { workers: vec![7], holder: None };
        c.sample(&procs, 0);
        std::fs::write(dir.path().join("stat"), STAT_T1).unwrap();
        std::fs::write(dir.path().join("7").join("stat"), PID_T1).unwrap();
        let s = data(c.sample(&procs, 1000));
        assert!(close(s.load_worker, 5.0), "{}", s.load_worker);
    }

    #[test]
    fn a_vanished_child_counts_as_zero_instead_of_failing_the_sample() {
        let (dir, mut c) = fixture();
        let procs = ProcIds { workers: vec![999_999], holder: None };
        c.sample(&procs, 0);
        std::fs::write(dir.path().join("stat"), STAT_T1).unwrap();
        let s = data(c.sample(&procs, 1000));
        assert!(close(s.load_worker, 0.0));
    }

    #[test]
    fn a_missing_system_file_fails_and_the_next_good_read_is_warmup() {
        let (dir, mut c) = fixture();
        c.sample(&ProcIds::default(), 0);
        std::fs::remove_file(dir.path().join("meminfo")).unwrap();
        match c.sample(&ProcIds::default(), 1000) {
            SampleResult::Failed(message) => assert!(message.contains("meminfo"), "{message}"),
            other => panic!("应报失败，实际 {other:?}"),
        }
        std::fs::write(dir.path().join("meminfo"), MEMINFO).unwrap();
        std::fs::write(dir.path().join("stat"), STAT_T1).unwrap();
        assert_eq!(c.sample(&ProcIds::default(), 2000), SampleResult::Warmup);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn real_proc_yields_a_plausible_snapshot() {
        let mut c = LinuxCollector::new();
        let procs = ProcIds { workers: vec![std::process::id()], holder: None };
        assert_eq!(c.sample(&procs, 1_000), SampleResult::Warmup);
        // 让本测试线程忙 300 ms，自采样的 load_worker 才大于 0
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(300) {
            std::hint::black_box(start.elapsed());
        }
        let s = data(c.sample(&procs, 2_100));
        assert!((0.0..=100.0).contains(&s.cpu_total));
        assert!(!s.cpu_cores.is_empty());
        assert!(s.mem_total > 0 && s.mem_used <= s.mem_total);
        assert!(s.load_worker > 0.0, "忙循环 300 ms 后自身 CPU 应被统计到");
        assert!(c.ncpu() >= 1);
    }
}
```

`collector/macos.rs` 只写下面的测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_samples_yield_a_plausible_snapshot() {
        let mut c = MacCollector::new();
        assert_eq!(c.sample(&ProcIds::default(), 1_000), SampleResult::Warmup);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let SampleResult::Data(s) = c.sample(&ProcIds::default(), 2_100) else { panic!("第二次采样应产出数据") };
        assert!((0.0..=100.0).contains(&s.cpu_total));
        assert_eq!(s.cpu_cores.len(), c.ncpu());
        assert!(s.mem_total > 0);
        assert_eq!(s.mem_used, s.mem_total - s.mem_available);
    }

    #[test]
    fn a_missing_process_counts_as_zero() {
        let mut c = MacCollector::new();
        let procs = ProcIds { workers: vec![i32::MAX as u32], holder: None };
        c.sample(&procs, 1_000);
        // 两拍之间留出真实时间：cpu_ticks 若零增量，第二拍会因差分无数据而返回 Warmup。
        std::thread::sleep(std::time::Duration::from_millis(120));
        assert!(matches!(c.sample(&procs, 2_100), SampleResult::Data(_)));
    }

> 勘误（2026-12-16，总览 E-92）：120 ms 固定间隔有并行偶发——本机实测整机滴答（HOST_CPU_LOAD_INFO）在安静时段约 1 Hz 成批推进，读数可冻结约 1 s，120 ms 窗口约 2/3 概率得到零增量使第二拍回 Warmup（同一时间窗内对照：python 侧读数每 ~3 ms 就变，Rust 侧双峰 ~3 ms 或 ~1 s）。实现改为轮询等待滴答相对第一拍基准真实变化后再采第二拍（2 ms 间隔、5 s 上限兜底，超时仍按原断言判定）；测试语义「缺失进程计零」与断言不变。

    #[test]
    fn cpu_ticks_wraparound_is_extended_in_the_32_bit_domain() {
        let mut unwrap = TickUnwrap::default();
        let first = unwrap.push([u32::MAX - 4, 10, 20, 30]);
        assert_eq!(first, [0; 4], "首个读数只建立延伸基线");
        let ext = unwrap.push([3, 10, 20, 30]);
        assert_eq!(ext, [8, 0, 0, 0], "user 从 u32::MAX-4 走到 3 跨回绕共 8 个滴答");
        let ext = unwrap.push([5, 11, 20, 30]);
        assert_eq!(ext, [10, 1, 0, 0], "延伸后的计数单调递增");
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core collector`
预期：构建失败，`cannot find type LinuxCollector`（macOS 上是 `MacCollector`）。

- [ ] **Step 3：最小实现**

`collector/mod.rs` 的完整内容：

```rust
//! 采集：每 1 秒产出一条 `Snapshot`。Linux 走 `/proc`，macOS 走 sysctl / mach。

pub mod delta;
pub mod proc;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;

use crate::model::Snapshot;

/// 需要统计自身 CPU 贡献的子进程。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcIds {
    pub workers: Vec<u32>,
    pub holder: Option<u32>,
}

#[derive(Debug, PartialEq)]
pub enum SampleResult {
    Data(Box<Snapshot>),
    /// 基线已记、尚无可差分的区间（首采样点，L2）
    Warmup,
    Failed(String),
}

pub trait Collector: Send {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult;
    /// 逻辑核数：`max_workers = 0` 的默认值与增益初值用它。
    fn ncpu(&self) -> usize;
}

/// 当前平台的采集器。
pub fn platform() -> Box<dyn Collector> {
    #[cfg(target_os = "linux")]
    { Box::new(linux::LinuxCollector::new()) }
    #[cfg(target_os = "macos")]
    { Box::new(macos::MacCollector::new()) }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    { compile_error!("ResGuard 只支持 Linux 与 macOS") }
}
```

`collector/linux.rs` 在测试模块上方写入：

```rust
//! Linux 采集器：`/proc/stat` 两点差分、`/proc/meminfo`、`/proc/loadavg`、自有进程的 `/proc/<pid>/stat`。

use std::path::PathBuf;

use super::delta::{CpuDelta, ProcDelta};
use super::proc::{parse_loadavg, parse_meminfo, parse_pid_stat, parse_stat};
use super::{Collector, ProcIds, SampleResult};
use crate::model::Snapshot;

pub struct LinuxCollector {
    cpu: CpuDelta,
    procs: ProcDelta,
    clk_tck: u64,
    root: PathBuf,
}

impl LinuxCollector {
    pub fn new() -> Self {
        // SAFETY: sysconf 只读取系统常量。
        let clk_tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
        Self::with_root(PathBuf::from("/proc"), clk_tck)
    }

    /// 测试用：指定 proc 根目录与 `clk_tck`。
    pub fn with_root(root: PathBuf, clk_tck: u64) -> Self {
        Self { cpu: CpuDelta::new(), procs: ProcDelta::default(), clk_tck, root }
    }

    fn read(&self, name: &str) -> Result<String, String> {
        std::fs::read_to_string(self.root.join(name)).map_err(|e| format!("/{name}: {e}"))
    }

    /// 自有进程的 CPU 时间（滴答）。进程刚好退出时文件已不存在：它不再贡献负载，按 0 计，不让整个采样失败。
    fn cpu_ticks(&self, pid: u32) -> u64 {
        let Ok(text) = self.read(&format!("{pid}/stat")) else { return 0 };
        parse_pid_stat(&text).map_or(0, |(utime, stime)| utime + stime)
    }
}

impl Default for LinuxCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl Collector for LinuxCollector {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult {
        match self.sample_inner(procs, now_ms) {
            Ok(result) => result,
            Err(message) => {
                // 失败后丢掉基线：下一次成功读取重新预热，不跨空档差分
                self.cpu = CpuDelta::new();
                self.procs = ProcDelta::default();
                SampleResult::Failed(message)
            }
        }
    }

    fn ncpu(&self) -> usize {
        // SAFETY: sysconf 只读取系统常量。
        unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as usize
    }
}

impl LinuxCollector {
    fn sample_inner(&mut self, procs: &ProcIds, now_ms: i64) -> Result<SampleResult, String> {
        let (aggregate, cores) = parse_stat(&self.read("stat")?).ok_or("stat: 没有 cpu 汇总行")?;
        let mem = parse_meminfo(&self.read("meminfo")?).ok_or("meminfo: 缺少 MemTotal 或 MemAvailable")?;
        let loadavg = parse_loadavg(&self.read("loadavg")?).ok_or("loadavg: 格式无法解析")?;
        let unit_ms = 1000.0 / self.clk_tck as f64;
        let ncpu = cores.len().max(1);
        self.procs.retain(procs.workers.iter().copied().chain(procs.holder));
        let mut load_worker = 0.0;
        for pid in &procs.workers {
            let used = self.cpu_ticks(*pid);
            load_worker += self.procs.push(*pid, used, unit_ms, now_ms, ncpu).unwrap_or(0.0);
        }
        let mut load_holder = 0.0;
        if let Some(pid) = procs.holder {
            let used = self.cpu_ticks(pid);
            load_holder = self.procs.push(pid, used, unit_ms, now_ms, ncpu).unwrap_or(0.0);
        }
        let Some(cpu) = self.cpu.push(aggregate, cores, now_ms) else { return Ok(SampleResult::Warmup) };
        Ok(SampleResult::Data(Box::new(Snapshot {
            ts: now_ms,
            cpu_total: cpu.busy,
            cpu_iowait: cpu.iowait,
            cpu_cores: cpu.cores,
            mem_total: mem.mem_total,
            mem_used: mem.mem_total.saturating_sub(mem.mem_available),
            mem_available: mem.mem_available,
            swap_total: mem.swap_total,
            swap_used: mem.swap_used,
            loadavg1: loadavg.0,
            loadavg5: loadavg.1,
            loadavg15: loadavg.2,
            load_worker,
            load_holder,
        })))
    }
}
```

`collector/macos.rs` 在测试模块上方写入。**macOS 只是开发环境**：没有 `MemAvailable` 与每核读数，`mem_available` 取 free + inactive + speculative，`cpu_cores` 用 ncpu 份整机值填充。`mach2` 与 `libc` 的字段名未经编译核对，以编译器为准校正，语义不得改动。

```rust
use mach2::host_info::{host_info64_t, HOST_VM_INFO64_COUNT};
use mach2::kern_return::KERN_SUCCESS;
use mach2::mach_host::host_statistics64;
use mach2::mach_init::mach_host_self;
use mach2::vm_types::integer_t;
use mach2::message::mach_msg_type_number_t;
use mach2::vm_statistics::vm_statistics64_data_t;

use super::delta::{CpuDelta, ProcDelta};
use super::proc::CpuTimes;
use super::{Collector, ProcIds, SampleResult};
use crate::model::Snapshot;

/// `proc_pid_rusage` 的时间单位是纳秒：1 ns = 0.000001 ms。
const NS_TO_MS: f64 = 0.000_001;
/// `host_statistics` 的 flavor（mach/host_info.h）。mach2 0.8 未导出，按 SDK 头文件写值。
const HOST_CPU_LOAD_INFO: libc::c_int = 3;
/// `cpu_ticks` 的槽位数（mach/machine.h 的 CPU_STATE_MAX = 4）。
const HOST_CPU_LOAD_INFO_COUNT: libc::mach_msg_type_number_t = 4;
/// `cpu_ticks` 各槽位的顺序（mach/machine.h 的 CPU_STATE_*）。
const CPU_STATE_USER: usize = 0;
const CPU_STATE_SYSTEM: usize = 1;
const CPU_STATE_IDLE: usize = 2;
const CPU_STATE_NICE: usize = 3;

unsafe extern "C" {
    /// libSystem 的 `host_statistics`。mach2 0.8 的 mach_host 只导出 64 位变体，这里自行声明。
    fn host_statistics(host: libc::mach_port_t, flavor: libc::c_int, host_info_out: *mut integer_t, host_info_outCnt: *mut mach_msg_type_number_t) -> libc::kern_return_t;
}

/// 32 位 `cpu_ticks` 的回绕延伸：按 100 Hz × 核数累计，约 35–40 天回绕一次。
/// 差分在 32 位域做（`wrapping_sub`），再转宽累计成单调递增的 u64，交给 `CpuDelta` 差分。
#[derive(Debug, Default)]
struct TickUnwrap {
    raw: [u32; 4],
    extended: [u64; 4],
    primed: bool,
}

impl TickUnwrap {
    /// 推入一次原始读数，返回延伸后的计数。首个读数只建立基线（延伸值从 0 起）。
    fn push(&mut self, raw: [u32; 4]) -> [u64; 4] {
        if self.primed {
            for (slot, (old, new)) in self.extended.iter_mut().zip(self.raw.iter().zip(raw.iter())) {
                *slot += new.wrapping_sub(*old) as u64;
            }
        }
        self.raw = raw;
        self.primed = true;
        self.extended
    }
}

pub struct MacCollector {
    cpu: CpuDelta,
    procs: ProcDelta,
    ticks: TickUnwrap,
    ncpu: usize,
    page_size: u64,
}

impl MacCollector {
    pub fn new() -> Self {
        // SAFETY: sysconf 只读取系统常量。
        let ncpu = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as usize;
        // SAFETY: 同上。
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as u64;
        Self { cpu: CpuDelta::new(), procs: ProcDelta::default(), ticks: TickUnwrap::default(), ncpu, page_size }
    }
}

impl Default for MacCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl Collector for MacCollector {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult {
        let result = self.sample_inner(procs, now_ms);
        if result.is_err() {
            // 失败后丢掉差分基线：下一次成功读取重新预热，不跨空档差分。
            // ticks 的延伸基线保留：延伸计数单调递增，与差分预热无关。
            self.cpu = CpuDelta::new();
            self.procs = ProcDelta::default();
        }
        match result {
            Ok(result) => result,
            Err(message) => SampleResult::Failed(message),
        }
    }

    fn ncpu(&self) -> usize {
        self.ncpu
    }
}

impl MacCollector {
    fn sample_inner(&mut self, procs: &ProcIds, now_ms: i64) -> Result<SampleResult, String> {
        let raw = host_cpu_load().ok_or("host_statistics(HOST_CPU_LOAD_INFO) 失败")?;
        let ext = self.ticks.push(raw);
        let aggregate = CpuTimes {
            user: ext[CPU_STATE_USER],
            nice: ext[CPU_STATE_NICE],
            system: ext[CPU_STATE_SYSTEM],
            idle: ext[CPU_STATE_IDLE],
            ..Default::default()
        };
        let vm = vm_stats().ok_or("host_statistics64(HOST_VM_INFO64) 失败")?;
        let mem_total = mem_total().ok_or("sysctl(hw.memsize) 失败")?;
        let mem_available = (vm.free_count as u64 + vm.inactive_count as u64 + vm.speculative_count as u64) * self.page_size;
        let (swap_total, swap_used) = swap_bytes().ok_or("sysctl(vm.swapusage) 失败")?;
        let (loadavg1, loadavg5, loadavg15) = load_average().ok_or("getloadavg 失败")?;

        self.procs.retain(procs.workers.iter().copied().chain(procs.holder));
        let mut load_worker = 0.0;
        for pid in &procs.workers {
            if let Some((cpu_ns, _)) = proc_rusage(*pid) {
                load_worker += self.procs.push(*pid, cpu_ns, NS_TO_MS, now_ms, self.ncpu).unwrap_or(0.0);
            }
        }
        let mut load_holder = 0.0;
        if let Some(pid) = procs.holder {
            if let Some((cpu_ns, _)) = proc_rusage(pid) {
                load_holder = self.procs.push(pid, cpu_ns, NS_TO_MS, now_ms, self.ncpu).unwrap_or(0.0);
            }
        }
        let Some(cpu) = self.cpu.push(aggregate, vec![aggregate; self.ncpu], now_ms) else { return Ok(SampleResult::Warmup) };
        Ok(SampleResult::Data(Box::new(Snapshot {
            ts: now_ms,
            cpu_total: cpu.busy,
            cpu_iowait: 0.0,
            cpu_cores: vec![cpu.busy; self.ncpu],
            mem_total,
            mem_used: mem_total.saturating_sub(mem_available),
            mem_available,
            swap_total,
            swap_used,
            loadavg1,
            loadavg5,
            loadavg15,
            load_worker,
            load_holder,
        })))
    }
}

/// 整机 CPU 滴答（user/system/idle/nice）。读失败返回 `None`，采样按 spec §3.2 跳过该点。
fn host_cpu_load() -> Option<[u32; 4]> {
    let mut ticks = [0u32; HOST_CPU_LOAD_INFO_COUNT as usize];
    let mut count = HOST_CPU_LOAD_INFO_COUNT;
    // SAFETY: host 是本进程的 host port；ticks 是 4 个 natural_t（u32）的缓冲区，count 与容量一致。
    let kr = unsafe { host_statistics(mach_host_self(), HOST_CPU_LOAD_INFO, ticks.as_mut_ptr() as *mut integer_t, &mut count) };
    (kr == KERN_SUCCESS).then_some(ticks)
}

fn vm_stats() -> Option<vm_statistics64_data_t> {
    let mut vm: vm_statistics64_data_t = unsafe { std::mem::zeroed() }; // SAFETY: 纯数据结构
    let mut count = HOST_VM_INFO64_COUNT;
    // SAFETY: 缓冲区与计数由同一类型推出；HOST_VM_INFO64 = 4（mach/host_info.h）。
    let kr = unsafe { host_statistics64(mach_host_self(), libc::HOST_VM_INFO64, &mut vm as *mut _ as host_info64_t, &mut count) };
    (kr == KERN_SUCCESS).then_some(vm)
}

fn mem_total() -> Option<u64> {
    let mut mib = [libc::CTL_HW, libc::HW_MEMSIZE];
    let mut value: u64 = 0;
    let mut len: usize = std::mem::size_of::<u64>();
    // SAFETY: 缓冲区长度与类型匹配。
    let rc = unsafe { libc::sysctl(mib.as_mut_ptr(), 2, &mut value as *mut u64 as *mut libc::c_void, &mut len, std::ptr::null_mut(), 0) };
    (rc == 0).then_some(value)
}

/// (swap 总量, swap 已用)，字节。
fn swap_bytes() -> Option<(u64, u64)> {
    let mut usage: libc::xsw_usage = unsafe { std::mem::zeroed() }; // SAFETY: 纯数据结构
    let mut size: usize = std::mem::size_of::<libc::xsw_usage>();
    // SAFETY: 缓冲区长度与类型匹配。
    let rc = unsafe { libc::sysctlbyname(c"vm.swapusage".as_ptr(), &mut usage as *mut _ as *mut libc::c_void, &mut size, std::ptr::null_mut(), 0) };
    (rc == 0).then(|| (usage.xsu_total, usage.xsu_total.saturating_sub(usage.xsu_avail)))
}

fn load_average() -> Option<(f32, f32, f32)> {
    let mut v = [0f64; 3];
    // SAFETY: 缓冲区长度与调用参数一致。
    if unsafe { libc::getloadavg(v.as_mut_ptr(), 3) } != 3 {
        return None;
    }
    Some((v[0] as f32, v[1] as f32, v[2] as f32))
}

/// (累计 CPU 纳秒, 驻留字节)。进程已退出时返回 `None`。
fn proc_rusage(pid: u32) -> Option<(u64, u64)> {
    let mut ri: libc::rusage_info_v2 = unsafe { std::mem::zeroed() }; // SAFETY: 纯数据结构
    // SAFETY: 缓冲区长度与 flavor 匹配。
    let rc = unsafe { libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V2, &mut ri as *mut _ as *mut libc::rusage_info_t) };
    (rc == 0).then(|| (ri.ri_user_time + ri.ri_system_time, ri.ri_resident_size))
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core collector`
预期：Linux 上 `22 passed`（proc 9 + delta 7 + linux 6），macOS 上 `19 passed`（proc 9 + delta 7 + macos 3）。`cargo build -p resguard-core` 无警告。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: Linux 与 macOS 采集器"
```

## Task 7：CPU 控制律

**Files:**
- Create: `crates/resguard-core/src/controller/mod.rs`（本任务只写 `pub mod cpu;`）、`crates/resguard-core/src/controller/cpu.rs`
- Modify: `crates/resguard-core/src/lib.rs`（加 `pub mod controller;`）

- [ ] **Step 1：写失败测试**——`cpu.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> CpuConfig {
        CpuConfig { enabled: true, target: 30.0, deadband: 5.0, max_workers: 4 }
    }

    fn snap(cpu: f32, load_worker: f32) -> Snapshot {
        Snapshot {
            ts: 0,
            cpu_total: cpu,
            cpu_iowait: 0.0,
            cpu_cores: vec![0.0; 4],
            mem_total: 8 << 30,
            mem_used: 0,
            mem_available: 8 << 30,
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker,
            load_holder: 0.0,
        }
    }

    fn state(d: f32, gain: f32) -> CpuState {
        CpuState { d, gain, above_ticks: 0, suspended_until: 0 }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn zone_boundaries_follow_target_and_deadband() {
        assert_eq!(classify(24.9, &cfg()), Zone::Below);
        assert_eq!(classify(25.0, &cfg()), Zone::Inside);
        assert_eq!(classify(35.0, &cfg()), Zone::Inside);
        assert_eq!(classify(35.1, &cfg()), Zone::Above);
    }

    #[test]
    fn below_adds_budget_proportional_to_the_gap() {
        let (_, action) = step(state(0.0, 25.0), &snap(20.0, 0.0), &cfg(), 0, true);
        assert!(close(action.d, 0.4), "{}", action.d); // (30 − 20) / 25
        assert_eq!(action.desired_workers, 1);
    }

    #[test]
    fn above_acts_only_after_two_consecutive_ticks() {
        let (next, action) = step(state(1.0, 25.0), &snap(40.0, 25.0), &cfg(), 0, true);
        assert_eq!(action.zone, Zone::Above);
        assert!(close(action.d, 1.0), "第一个 above tick 不动作");
        assert_eq!(next.above_ticks, 1);
        let (_, action) = step(next, &snap(40.0, 25.0), &cfg(), 1000, true);
        assert!(close(action.d, 0.6), "{}", action.d); // 1 − (40 − 30) / 25
    }

    #[test]
    fn leaving_above_resets_the_counter() {
        let (next, _) = step(state(1.0, 25.0), &snap(40.0, 25.0), &cfg(), 0, true);
        let (next, _) = step(next, &snap(30.0, 25.0), &cfg(), 1000, true);
        assert_eq!(next.above_ticks, 0);
    }

    #[test]
    fn inside_keeps_d() {
        let (next, action) = step(state(1.23, 25.0), &snap(31.0, 30.75), &cfg(), 0, true);
        assert!(close(next.d, 1.23));
        assert_eq!(action.desired_workers, 2);
    }

    #[test]
    fn d_never_goes_below_zero() {
        let (next, _) = step(state(1.0, 25.0), &snap(40.0, 25.0), &cfg(), 0, true);
        let (next, _) = step(next, &snap(90.0, 0.0), &cfg(), 1000, true);
        assert_eq!(next.d, 0.0);
    }

    #[test]
    fn disabled_means_no_budget_and_no_workers() {
        let (next, action) = step(state(2.5, 25.0), &snap(10.0, 60.0), &CpuConfig { enabled: false, ..cfg() }, 0, true);
        assert_eq!(next.d, 0.0);
        assert_eq!(action.desired_workers, 0);
        assert!(!action.saturated);
    }

    #[test]
    fn budget_is_capped_at_max_workers_and_saturation_is_reported() {
        let (next, action) = step(state(3.9, 25.0), &snap(0.0, 0.0), &cfg(), 0, true);
        assert!(close(next.d, 4.0));
        assert!(action.saturated);
        assert_eq!(action.desired_workers, 4);
    }

    #[test]
    fn paused_sampling_leaves_d_untouched() {
        let (next, _) = step(state(1.0, 25.0), &snap(5.0, 0.0), &cfg(), 0, false);
        assert!(close(next.d, 1.0));
    }

    #[test]
    fn suspension_blocks_increase_but_still_allows_decrease() {
        let mut suspended = state(1.0, 25.0);
        suspended.suspended_until = 1000;
        let (next, _) = step(suspended, &snap(5.0, 0.0), &cfg(), 500, true);
        assert!(close(next.d, 1.0));
        let (next, _) = step(suspended, &snap(40.0, 25.0), &cfg(), 500, true);
        assert_eq!(next.above_ticks, 1);
    }

    #[test]
    fn desired_workers_is_ceiling_with_integer_tolerance() {
        assert_eq!(desired_workers(0.0), 0);
        assert_eq!(desired_workers(0.4), 1);
        assert_eq!(desired_workers(1.99995), 2);
        assert_eq!(desired_workers(2.00005), 2);
        assert_eq!(desired_workers(2.4), 3);
    }

    #[test]
    fn initial_gain_is_the_theoretical_value() {
        assert!(close(CpuState::new(4).gain, 25.0));
        assert!(close(CpuState::new(1).gain, 100.0));
    }

    #[test]
    fn a_smaller_cap_from_a_config_reload_pulls_d_down_at_once() {
        // 配置重载把 max_workers 从 4 调到 2，而 D 已经是 3：此刻即使在死区里，也要立刻收到新的上限
        let smaller = CpuConfig { max_workers: 2, ..cfg() };
        let (next, action) = step(state(3.0, 25.0), &snap(30.0, 75.0), &smaller, 0, true);
        assert_eq!(next.d, 2.0);
        assert_eq!(action.desired_workers, 2);
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core controller::cpu`
预期：构建失败，`cannot find type CpuState`。

- [ ] **Step 3：最小实现**——在测试模块上方写入。本任务先不更新 `worker_gain`（Task 8 补上）。

```rust
//! CPU 控制回路：死区 + 比例步进，步进对象是占空比总预算 D（架构说明 §4.2）。

use crate::model::Snapshot;

/// 处于 above 连续多少个 tick 才下调。
pub const ABOVE_TICKS_TO_ACT: u32 = 2;
const D_EPSILON: f32 = 1e-4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Below,
    Inside,
    Above,
}

impl Zone {
    pub fn label(self) -> &'static str {
        match self {
            Zone::Below => "below",
            Zone::Inside => "inside",
            Zone::Above => "above",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuState {
    /// 占空比总预算 D，单位：满负荷 worker 当量。
    pub d: f32,
    /// 一个满负荷 worker 贡献的整机百分比（在线估计）。
    pub gain: f32,
    /// 连续处于 above 的 tick 数。
    pub above_ticks: u32,
    /// 崩溃风暴暂停增减的截止时间（Unix 毫秒）。
    pub suspended_until: i64,
}

impl CpuState {
    /// 增益初值取理论值 `100 / ncpu`。
    pub fn new(ncpu: usize) -> Self {
        Self { d: 0.0, gain: 100.0 / ncpu.max(1) as f32, above_ticks: 0, suspended_until: 0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuConfig {
    pub enabled: bool,
    pub target: f32,
    pub deadband: f32,
    pub max_workers: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuAction {
    pub zone: Zone,
    pub d: f32,
    /// ceil(D)，只在 D 跨过整数时变化。
    pub desired_workers: u32,
    /// D 已到上限仍低于目标。
    pub saturated: bool,
}

pub fn classify(cpu_total: f32, cfg: &CpuConfig) -> Zone {
    if cpu_total < cfg.target - cfg.deadband {
        Zone::Below
    } else if cpu_total > cfg.target + cfg.deadband {
        Zone::Above
    } else {
        Zone::Inside
    }
}

/// `worker_count = ceil(D)`；与整数相差不到 1e-4 的 D 按该整数计，避免浮点噪声造成 spawn/kill 抖动。
pub fn desired_workers(d: f32) -> u32 {
    if d <= D_EPSILON {
        return 0;
    }
    let near = d.round();
    let d = if (near - d).abs() < D_EPSILON { near } else { d };
    d.ceil() as u32
}

/// 一个 tick 的控制律。`allow_change = false`（采样连续失败后的暂停期）时 D 不动。
pub fn step(state: CpuState, s: &Snapshot, cfg: &CpuConfig, now_ms: i64, allow_change: bool) -> (CpuState, CpuAction) {
    if !cfg.enabled {
        let reset = CpuState { d: 0.0, above_ticks: 0, ..state };
        return (reset, CpuAction { zone: Zone::Inside, d: 0.0, desired_workers: 0, saturated: false });
    }
    let zone = classify(s.cpu_total, cfg);
    let above_ticks = if zone == Zone::Above { state.above_ticks.saturating_add(1) } else { 0 };
    // 上限可能被配置重载调小：先压到当前上限，D 不会越过它
    let mut d = state.d.min(cfg.max_workers as f32);
    if allow_change {
        let suspended = now_ms < state.suspended_until;
        d = match zone {
            Zone::Below if !suspended => (d + (cfg.target - s.cpu_total) / state.gain).min(cfg.max_workers as f32),
            Zone::Above if above_ticks >= ABOVE_TICKS_TO_ACT => (d - (s.cpu_total - cfg.target) / state.gain).max(0.0),
            _ => d,
        };
    }
    let next = CpuState { d, gain: state.gain, above_ticks, suspended_until: state.suspended_until };
    let saturated = zone == Zone::Below && (cfg.max_workers as f32 - d).abs() < D_EPSILON;
    (next, CpuAction { zone, d, desired_workers: desired_workers(d), saturated })
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core controller::cpu`
预期：`13 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: CPU 控制律"
```

## Task 8：`worker_gain` 在线估计与配对（H1 留给计划的第二点）

**Files:**
- Modify: `crates/resguard-core/src/controller/cpu.rs`

> 设计定案记录 §1 H1：「`load_worker` 反映的是上一个采样区间的 CPU，估计式要与当时生效的 `D` 配对。」实现方式：**先更新增益、再更新 D**——更新之前的状态里的 `d` 正是上一个区间生效的预算。

- [ ] **Step 1：写失败测试**——在 `cpu.rs` 的测试模块里追加

```rust
    #[test]
    fn half_life_is_ten_ticks() {
        // 从 20 出发、恒定观测 40：10 个 tick 后应走到 30（误差减半）
        let alpha = ema_alpha(GAIN_HALF_LIFE_TICKS);
        let mut gain = 20.0;
        for _ in 0..10 {
            gain += alpha * (40.0 - gain);
        }
        assert!(close(gain, 30.0), "{gain}");
    }

    #[test]
    fn gain_is_measured_against_the_d_that_was_in_effect() {
        // 外部负载 0、真实增益 25、D = 2：cpu_total = 50、load_worker = 50 → 观测 25，估计不变
        let (next, _) = step(state(2.0, 25.0), &snap(50.0, 50.0), &cfg(), 0, true);
        assert!(close(next.gain, 25.0));
    }

    #[test]
    fn gain_moves_toward_a_changed_true_gain() {
        // 真实增益掉到 15（D = 2 只带来 30）：估计应朝 15 移动，但一个 tick 不会跳到位
        let (next, _) = step(state(2.0, 25.0), &snap(30.0, 30.0), &cfg(), 0, true);
        assert!(next.gain < 25.0 && next.gain > 15.0, "{}", next.gain);
    }

    #[test]
    fn gain_is_not_updated_while_d_is_too_small_to_measure() {
        let (next, _) = step(state(0.05, 25.0), &snap(60.0, 5.0), &cfg(), 0, true);
        assert!(close(next.gain, 25.0));
    }

    #[test]
    fn gain_is_capped_at_100() {
        let (next, _) = step(state(1.0, 99.0), &snap(50.0, 500.0), &cfg(), 0, true);
        assert!(close(next.gain, 100.0), "{}", next.gain);
    }

    #[test]
    fn gain_never_reaches_zero() {
        let mut current = state(1.0, 25.0);
        for _ in 0..200 {
            current = step(current, &snap(30.0, 0.0), &cfg(), 0, true).0;
        }
        assert!(close(current.gain, GAIN_MIN), "{}", current.gain);
    }

    #[test]
    fn a_non_finite_measurement_does_not_poison_the_estimate() {
        let (next, _) = step(state(1.0, 25.0), &snap(50.0, f32::NAN), &cfg(), 0, true);
        assert!(close(next.gain, 25.0));
    }
```

> 勘误（总览 E-5）：`gain_never_reaches_zero` 的 `snap(50.0, 0.0)` 改为 `snap(30.0, 0.0)`。该测试验证增益下限，但 above 场景按计划控制律第 2 拍 d = 0.1426、第 3 拍 d = 0，此后 d < `MIN_D_FOR_GAIN_UPDATE`，增益永远冻结在 20.3063，断言不可能成立；死区内 d 恒为 1.0，第 113 拍精确到 `GAIN_MIN`。断言未动，冻结行为由 `gain_is_not_updated_while_d_is_too_small_to_measure` 覆盖。

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core controller::cpu`
预期：`gain_moves_toward_a_changed_true_gain`、`gain_is_capped_at_100`、`gain_never_reaches_zero` 三个 `FAILED`（增益尚未更新）；其余新增测试是通过性质刻画。

- [ ] **Step 3：最小实现**——`cpu.rs` 增加常量与函数，并改 `step` 的两处

```rust
/// EMA 半衰期（tick）。
pub const GAIN_HALF_LIFE_TICKS: f32 = 10.0;
/// D 低于此值时不更新增益：此时 `load_worker` 只有一两个时钟滴答（10 ms 一个），比值噪声过大。
/// 基线写的是「D > 0 时更新」，这里是计划加的鲁棒性下限（总览 D-8）。
pub const MIN_D_FOR_GAIN_UPDATE: f32 = 0.1;
pub const GAIN_MIN: f32 = 0.01;
pub const GAIN_MAX: f32 = 100.0;

/// EMA 平滑系数：`half_life_ticks` 个 tick 后误差减半。
pub fn ema_alpha(half_life_ticks: f32) -> f32 {
    1.0 - 0.5f32.powf(1.0 / half_life_ticks)
}

/// 观测值 = 上一个采样区间的 load_worker / 那个区间生效的 D，再做 EMA。
fn update_gain(d: f32, gain: f32, load_worker: f32) -> f32 {
    if d < MIN_D_FOR_GAIN_UPDATE || !load_worker.is_finite() {
        return gain;
    }
    let observed = load_worker / d;
    (gain + ema_alpha(GAIN_HALF_LIFE_TICKS) * (observed - gain)).clamp(GAIN_MIN, GAIN_MAX)
}
```

`step` 里 `let zone = classify(s.cpu_total, cfg);` 之前加一行 `let gain = update_gain(state.d, state.gain, s.load_worker);`，并把末尾的 `CpuState { d, gain: state.gain, above_ticks, suspended_until: state.suspended_until }` 改为 `CpuState { d, gain, above_ticks, suspended_until: state.suspended_until }`。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core controller::cpu`
预期：`20 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: worker_gain 在线估计，与上一个区间生效的 D 配对"
```

## Task 9：内存状态机（底线迟滞、M1 重建门控、S1 死区、M4 以驻留为准）

**Files:**
- Create: `crates/resguard-core/src/controller/memory.rs`
- Modify: `crates/resguard-core/src/controller/mod.rs`（加 `pub mod memory;`）

> 架构说明 §4.4 的算式写作 `held += clamp(gap, −128 MB, +64 MB)`，其中 `gap = target − (mem_used − held)`。按 `gap` 的定义字面执行，`held` 会每个 tick 无界上涨（外部占用不变时 `gap` 恒定）。本计划按「`held` 向 `gap` 逼近，单 tick 最多 +64 MB、−128 MB」实现；`gap` 里的 `held` 取 holder 上报的**实际驻留量**（M4），速率限幅作用在**命令量**上。见总览 C-1。

- [ ] **Step 1：写失败测试**——`memory.rs` 只写下面的测试模块

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Snapshot;

    const GIB: u64 = 1024 * MIB;
    /// 与 `pct_bytes(8 GiB, 40%)` 是同一个整数（目标字节数）。
    const TARGET: u64 = 32 * GIB / 10;

    fn cfg() -> MemConfig {
        MemConfig { enabled: true, target_percent: 40.0, deadband_percent: 3.0, safety_floor_percent: 12.0 }
    }

    /// 8 GiB 机器：目标 3277 MiB，死区 246 MiB，底线 983 MiB，恢复线 1229 MiB。
    /// `used` 含 holder 的驻留量；MemAvailable 简化为 total − used。
    fn snap(used: u64) -> Snapshot {
        Snapshot {
            ts: 0,
            cpu_total: 0.0,
            cpu_iowait: 0.0,
            cpu_cores: vec![],
            mem_total: 8 * GIB,
            mem_used: used,
            mem_available: 8 * GIB - used,
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker: 0.0,
            load_holder: 0.0,
        }
    }

    /// 持有 `held` 字节、holder 在位的常规状态。
    fn filled(held: u64) -> MemState {
        MemState { held_cmd: held, holder_expected: true, ..MemState::new() }
    }

    #[test]
    fn filling_is_limited_to_64_mib_per_tick() {
        let (next, action) = step(MemState::new(), &snap(GIB), 0, true, &cfg(), 0, true);
        assert_eq!(next.held_cmd, 64 * MIB);
        assert_eq!(action.target_bytes, 64 * MIB);
        assert!(!action.rebuild_holder);
    }

    #[test]
    fn releasing_is_limited_to_128_mib_per_tick() {
        let held = 300 * MIB;
        let (next, _) = step(filled(held), &snap(TARGET + held), held, true, &cfg(), 0, true);
        assert_eq!(next.held_cmd, held - 128 * MIB);
    }

    #[test]
    fn inside_the_memory_deadband_the_hold_does_not_change() {
        // S1：deadband_percent = 3 → 8 GiB 的 3% = 246 MiB
        let held = GIB;
        let (next, _) = step(filled(held), &snap(TARGET + 200 * MIB), held, true, &cfg(), 0, true);
        assert_eq!(next.held_cmd, held);
        let (next, _) = step(filled(held), &snap(TARGET - 200 * MIB), held, true, &cfg(), 0, true);
        assert_eq!(next.held_cmd, held);
    }

    #[test]
    fn the_command_is_rebased_on_actual_residency() {
        // M4：命令 1024 MiB，但只有 600 MiB 真正驻留（其余被换出），利用率比目标低 300 MiB。
        // 需要的驻留量 = 实际驻留 + 误差 = 900 MiB，命令量应精确落到 900 MiB（映射 1024 MiB 已够用，
        // holder 把缺的页 touch 回来即可）。若按命令量计算，会误以为还差 300 + 424 MiB 而继续加码。
        let (next, _) = step(filled(1024 * MIB), &snap(TARGET - 300 * MIB), 600 * MIB, true, &cfg(), 0, true);
        assert_eq!(next.held_cmd, 900 * MIB);
    }

    #[test]
    fn dropping_below_the_safety_floor_releases_everything_at_once() {
        let (next, action) = step(filled(GIB), &snap(8 * GIB - 900 * MIB), GIB, true, &cfg(), 0, true);
        assert_eq!(next.phase, MemPhase::FloorTripped);
        assert_eq!(next.held_cmd, 0);
        assert_eq!(action.target_bytes, 0);
    }

    #[test]
    fn the_floor_beats_the_deadband() {
        let held = GIB;
        let (next, _) = step(filled(held), &snap(TARGET + held), held, true, &cfg(), 0, true);
        assert_eq!(next.phase, MemPhase::Normal);
        let (next, _) = step(filled(held), &snap(8 * GIB - 900 * MIB), held, true, &cfg(), 0, true);
        assert_eq!(next.held_cmd, 0);
    }

    #[test]
    fn nothing_is_refilled_until_mem_available_recovers_past_the_resume_line() {
        let tripped = MemState { phase: MemPhase::FloorTripped, ..MemState::new() };
        // 高于底线（983 MiB）但还没到恢复线（1229 MiB）
        let (next, action) = step(tripped, &snap(8 * GIB - 1100 * MIB), 0, true, &cfg(), 0, true);
        assert_eq!(next.phase, MemPhase::FloorTripped);
        assert_eq!(next.held_cmd, 0);
        assert!(!action.rebuild_holder);
    }

    #[test]
    fn after_the_resume_line_the_refill_runs_at_half_rate() {
        let tripped = MemState { phase: MemPhase::FloorTripped, ..MemState::new() };
        let (recovering, _) = step(tripped, &snap(GIB), 0, true, &cfg(), 0, true);
        assert_eq!(recovering.phase, MemPhase::Recovering);
        assert_eq!(recovering.held_cmd, 32 * MIB); // 64 MiB 的一半
        let (next, _) = step(recovering, &snap(GIB + 32 * MIB), 32 * MIB, true, &cfg(), 1000, true);
        assert_eq!(next.held_cmd, 64 * MIB);
    }

    #[test]
    fn recovery_ends_once_utilization_is_back_inside_the_target_band() {
        let recovering = MemState { held_cmd: 32 * MIB, phase: MemPhase::Recovering, holder_expected: true, ..MemState::new() };
        let (next, _) = step(recovering, &snap(TARGET), 32 * MIB, true, &cfg(), 0, true);
        assert_eq!(next.phase, MemPhase::Normal);
    }

    #[test]
    fn holder_lost_outside_floor_state_is_rebuilt_next_tick_at_normal_rate() {
        let held = GIB;
        let (next, action) = step(filled(held), &snap(GIB), 0, false, &cfg(), 0, true);
        assert_eq!(next.held_cmd, 0, "定案 M1：held 立即清零");
        assert!(!action.rebuild_holder);
        let (next, action) = step(next, &snap(GIB), 0, false, &cfg(), 1000, true);
        assert_eq!(next.held_cmd, 64 * MIB);
        assert!(action.rebuild_holder);
    }

    #[test]
    fn holder_lost_while_in_floor_state_waits_for_the_resume_line() {
        let tripped = MemState { phase: MemPhase::FloorTripped, holder_expected: true, ..MemState::new() };
        // holder 被 OOM 杀，内存随之释放：下一个采样点已经在恢复线之上
        let (next, action) = step(tripped, &snap(GIB), 0, false, &cfg(), 0, true);
        assert_eq!(next.phase, MemPhase::FloorTripped);
        assert!(!action.rebuild_holder, "清账的这一个 tick 不重建");
        let (next, action) = step(next, &snap(GIB), 0, false, &cfg(), 1000, true);
        assert!(action.rebuild_holder);
        assert_eq!(next.held_cmd, 32 * MIB, "重填速率减半");
    }

    #[test]
    fn holder_killed_under_pressure_before_the_floor_was_seen_is_treated_as_a_floor_trip() {
        // 上一个采样点尚未回到恢复线（内存紧张），holder 随后被 OOM 杀：不能按"不在底线状态"立即重建
        let pressured = MemState { held_cmd: GIB, holder_expected: true, last_available: 1100 * MIB, ..MemState::new() };
        let (next, action) = step(pressured, &snap(GIB), 0, false, &cfg(), 0, true);
        assert_eq!(next.held_cmd, 0);
        assert_eq!(next.phase, MemPhase::FloorTripped);
        assert!(!action.rebuild_holder);
    }

    #[test]
    fn a_disabled_memory_section_releases_and_retires_the_holder() {
        let (next, action) = step(filled(GIB), &snap(2 * GIB), GIB, true, &MemConfig { enabled: false, ..cfg() }, 0, true);
        assert_eq!(next.held_cmd, 0);
        assert_eq!(action, MemAction { target_bytes: 0, rebuild_holder: false, holder_needed: false });
    }

    #[test]
    fn while_sampling_is_paused_the_hold_is_frozen_but_the_floor_still_releases() {
        let held = GIB;
        let (next, _) = step(filled(held), &snap(GIB), held, true, &cfg(), 0, false);
        assert_eq!(next.held_cmd, held);
        let (next, _) = step(filled(held), &snap(8 * GIB - 100 * MIB), held, true, &cfg(), 0, false);
        assert_eq!(next.held_cmd, 0);
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core controller::memory`
预期：构建失败，`cannot find type MemState`。

- [ ] **Step 3：最小实现**——在测试模块上方写入

```rust
//! 内存控制：单 holder + 安全底线（架构说明 §4.4）。状态机是纯函数，状态按值进、按值出。

pub const MIB: u64 = 1 << 20;
/// 单 tick 最多申请 / 释放的字节数（释放比申请快）。
pub const STEP_UP_BYTES: u64 = 64 * MIB;
pub const STEP_DOWN_BYTES: u64 = 128 * MIB;
/// 回到 `safety_floor + 3%` 才重新填充。
pub const FLOOR_RESUME_MARGIN_PERCENT: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemPhase {
    /// 跟踪目标。
    Normal,
    /// MemAvailable 低于底线，已全释放。
    FloorTripped,
    /// 回到恢复线后按减半速率重填，直到利用率进入目标带。
    Recovering,
}

impl MemPhase {
    pub fn label(self) -> &'static str {
        match self {
            MemPhase::Normal => "normal",
            MemPhase::FloorTripped => "floor-tripped",
            MemPhase::Recovering => "recovering",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemState {
    /// 命令持有量（字节）。实际驻留量由 holder 每秒上报，控制一律以实际驻留量为准（M4）。
    pub held_cmd: u64,
    pub phase: MemPhase,
    /// 上一个采样点的 MemAvailable：判断 holder 是不是在内存紧张时死掉的。
    pub last_available: u64,
    /// 是否要求过持有 holder（用来区分"holder 丢失"与"从未需要"）。
    pub holder_expected: bool,
}

impl MemState {
    pub fn new() -> Self {
        Self { held_cmd: 0, phase: MemPhase::Normal, last_available: u64::MAX, holder_expected: false }
    }
}

impl Default for MemState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemConfig {
    pub enabled: bool,
    pub target_percent: f32,
    pub deadband_percent: f32,
    pub safety_floor_percent: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemAction {
    pub target_bytes: u64,
    /// holder 不在而需要持有时为 true：下一 tick 重建。
    pub rebuild_holder: bool,
    /// false 表示内存维持已关闭，holder 应当结束。
    pub holder_needed: bool,
}

pub fn pct_bytes(total: u64, percent: f32) -> u64 {
    (total as f64 * percent as f64 / 100.0) as u64
}

/// 一个 tick。`held_res` 是 holder 上报的实际驻留量；`holder_alive` 为 false 表示 holder 进程不在。
pub fn step(state: MemState, s: &Snapshot, held_res: u64, holder_alive: bool, cfg: &MemConfig, now_ms: i64, allow_change: bool) -> (MemState, MemAction) {
    if !cfg.enabled {
        let off = MemState { held_cmd: 0, phase: MemPhase::Normal, holder_expected: false, ..state };
        return (off, MemAction { target_bytes: 0, rebuild_holder: false, holder_needed: false });
    }
    let total = s.mem_total;
    let floor = pct_bytes(total, cfg.safety_floor_percent);
    let resume = pct_bytes(total, cfg.safety_floor_percent + FLOOR_RESUME_MARGIN_PERCENT);

    // 定案 M1：holder 被 OOM 杀或异常退出后 held 立即清零——旧进程的内存已不存在。
    if state.holder_expected && !holder_alive {
        // 退出时处于底线状态，或上一个采样点尚未回到恢复线：转入"底线触发"，等恢复线；否则下一 tick 直接重建。
        let to_floor = state.phase == MemPhase::FloorTripped || state.last_available < resume;
        let next = MemState {
            held_cmd: 0,
            phase: if to_floor { MemPhase::FloorTripped } else { state.phase },
            last_available: s.mem_available,
            holder_expected: false,
        };
        return (next, MemAction { target_bytes: 0, rebuild_holder: false, holder_needed: true });
    }

    // 安全底线：优先级高于目标
    let phase = match state.phase {
        MemPhase::Normal | MemPhase::Recovering if s.mem_available < floor => MemPhase::FloorTripped,
        MemPhase::FloorTripped if s.mem_available >= resume => MemPhase::Recovering,
        other => other,
    };
    if phase == MemPhase::FloorTripped {
        let next = MemState { held_cmd: 0, phase, last_available: s.mem_available, holder_expected: state.holder_expected };
        return (next, MemAction { target_bytes: 0, rebuild_holder: false, holder_needed: true });
    }

    // S1：死区以实测利用率为准。误差 = 目标 − mem_used。
    let err = pct_bytes(total, cfg.target_percent) as i64 - s.mem_used as i64;
    let inside = err.unsigned_abs() <= pct_bytes(total, cfg.deadband_percent);
    let held_cmd = if allow_change && !inside {
        // 速率限幅：恢复期减半
        let (up, down) = if phase == MemPhase::Recovering { (STEP_UP_BYTES / 2, STEP_DOWN_BYTES / 2) } else { (STEP_UP_BYTES, STEP_DOWN_BYTES) };
        // M4：需要的驻留量 = 实际驻留 + 误差。命令量向它逼近，单 tick 不超过限幅。
        (err + held_res as i64).clamp(state.held_cmd as i64 - down as i64, state.held_cmd as i64 + up as i64).max(0) as u64
    } else {
        state.held_cmd
    };
    let phase = if phase == MemPhase::Recovering && inside { MemPhase::Normal } else { phase };
    let rebuild_holder = !holder_alive && held_cmd > 0;
    let holder_expected = state.holder_expected || rebuild_holder;
    let next = MemState { held_cmd, phase, last_available: s.mem_available, holder_expected };
    (next, MemAction { target_bytes: held_cmd, rebuild_holder, holder_needed: true })
}
```

`controller/memory.rs` 顶部需要 `use crate::model::Snapshot;`。

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core controller::memory`
预期：`14 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 内存状态机（底线迟滞、M1 重建门控、S1 死区、M4 以驻留为准）"
```

## Task 10：块尺寸自适应（M5）、重填前指数退避（审查事项「M1 重填前退避」，2026-12-16 用户批准）与 holder 崩溃风暴暂停

> 三件事都做，按步骤顺序来：Step 1–5 是块尺寸（M5），Step 6–10 是重填前指数退避（总览 §4 的 P-2，已批准），Step 11–15 是 holder 崩溃风暴暂停（总览 D-12）。
>
> 退避的做法：内存维持触到安全底线时 holder 全部释放（定案 M1）；回到恢复线之后不立刻重填，**先等一段**——首次 5 秒，连续触底每次翻倍，上限 2 分钟；连续 60 拍正常后清零。状态里因此多一个 `backoff` 阶段。底线优先于目标（规格 §7）；等一等让外部占用有机会回落，比立刻补回更稳；上限 2 分钟保证不会因为一次触底就长时间不工作。Task 9 里有两个测试的预期跟着变，Step 6 一并改。

**Files:**
- Modify: `crates/resguard-core/src/controller/memory.rs`

- [ ] **Step 1：写失败测试（M5）**——在测试模块里追加

```rust
    #[test]
    fn block_size_is_one_percent_of_total_memory_clamped_to_1_to_64_mib() {
        // M5：小内存机器上 64 MB 的块比内存死区还大，会造成量化振荡
        assert_eq!(block_size_for(512 * MIB), (512 * MIB / 100) as usize);
        assert_eq!(block_size_for(64 * MIB), 1024 * 1024); // 下限 1 MiB
        assert_eq!(block_size_for(8 * GIB), 64 * 1024 * 1024); // 上限 64 MiB
    }
```

- [ ] **Step 2：确认失败**——`block_size_for` 未定义。

Run: `cargo test -p resguard-core controller::memory`
预期：构建失败，`cannot find function block_size_for`。

- [ ] **Step 3：实现（M5）**——`memory.rs` 增加

```rust
/// holder 的块尺寸（M5）：总内存的 1%，限制在 1–64 MiB。
pub fn block_size_for(mem_total: u64) -> usize {
    (mem_total / 100).clamp(1024 * 1024, 64 * 1024 * 1024) as usize
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core controller::memory`
预期：`15 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 块尺寸按总内存自适应"
```

- [ ] **Step 6：写失败测试（重填退避）**——回到恢复线不再是立刻重填，Task 9 里有两个测试的预期跟着变：把 `after_the_resume_line_the_refill_runs_at_half_rate` 与 `holder_lost_while_in_floor_state_waits_for_the_resume_line` 整个替换为下面的头两个，再追加其余四个

```rust
    #[test]
    fn after_the_backoff_the_refill_runs_at_half_rate() {
        let waiting = MemState { phase: MemPhase::Backoff, trips: 1, backoff_until: 5_000, ..MemState::new() };
        let (still, _) = step(waiting, &snap(GIB), 0, false, &cfg(), 4_999, true);
        assert_eq!(still.phase, MemPhase::Backoff);
        assert_eq!(still.held_cmd, 0);
        let (refilling, action) = step(waiting, &snap(GIB), 0, false, &cfg(), 5_000, true);
        assert_eq!(refilling.phase, MemPhase::Recovering);
        assert_eq!(refilling.held_cmd, 32 * MIB, "重填速率减半");
        assert!(action.rebuild_holder);
    }

    #[test]
    fn holder_lost_while_in_floor_state_waits_for_the_resume_line() {
        let tripped = MemState { phase: MemPhase::FloorTripped, holder_expected: true, ..MemState::new() };
        // holder 被 OOM 杀，内存随之释放：下一个采样点已经在恢复线之上
        let (next, action) = step(tripped, &snap(GIB), 0, false, &cfg(), 0, true);
        assert_eq!(next.phase, MemPhase::FloorTripped);
        assert!(!action.rebuild_holder, "清账的这一个 tick 不重建");
        // 回到恢复线：先退避一段，等够了才按减半速率重填
        let (waiting, action) = step(next, &snap(GIB), 0, false, &cfg(), 1_000, true);
        assert_eq!(waiting.phase, MemPhase::Backoff);
        assert_eq!(waiting.backoff_until, 6_000, "1 秒时进入退避，等 5 秒");
        assert!(!action.rebuild_holder);
        let (next, action) = step(waiting, &snap(GIB), 0, false, &cfg(), 6_000, true);
        assert!(action.rebuild_holder);
        assert_eq!(next.held_cmd, 32 * MIB, "重填速率减半");
    }

    #[test]
    fn backoff_doubles_per_consecutive_trip_up_to_two_minutes() {
        assert_eq!(backoff_ms(1), 5_000);
        assert_eq!(backoff_ms(2), 10_000);
        assert_eq!(backoff_ms(3), 20_000);
        assert_eq!(backoff_ms(4), 40_000);
        assert_eq!(backoff_ms(5), 80_000);
        assert_eq!(backoff_ms(6), 120_000);
        assert_eq!(backoff_ms(20), 120_000);
    }

    #[test]
    fn refill_waits_out_the_backoff_after_the_resume_line() {
        let tripped = MemState { phase: MemPhase::FloorTripped, trips: 1, ..MemState::new() };
        let (waiting, action) = step(tripped, &snap(GIB), 0, false, &cfg(), 10_000, true);
        assert_eq!(waiting.phase, MemPhase::Backoff);
        assert_eq!(waiting.held_cmd, 0);
        assert!(!action.rebuild_holder);
        let (still, _) = step(waiting, &snap(GIB), 0, false, &cfg(), 14_999, true);
        assert_eq!(still.phase, MemPhase::Backoff);
        let (refilling, action) = step(waiting, &snap(GIB), 0, false, &cfg(), 15_000, true);
        assert_eq!(refilling.phase, MemPhase::Recovering);
        assert!(action.rebuild_holder);
    }

    #[test]
    fn a_second_trip_waits_longer_than_the_first() {
        let (first, _) = step(MemState::new(), &snap(8 * GIB - 100 * MIB), 0, true, &cfg(), 0, true);
        assert_eq!(first.trips, 1);
        let (waiting, _) = step(first, &snap(GIB), 0, true, &cfg(), 1_000, true);
        assert_eq!(waiting.backoff_until, 6_000);
        let (tripped_again, _) = step(waiting, &snap(8 * GIB - 100 * MIB), 0, true, &cfg(), 2_000, true);
        assert_eq!(tripped_again.trips, 2);
        let (waiting, _) = step(tripped_again, &snap(GIB), 0, true, &cfg(), 3_000, true);
        assert_eq!(waiting.backoff_until, 13_000);
    }

    #[test]
    fn trips_reset_after_a_minute_of_normal_operation() {
        let mut state = MemState { trips: 4, ..MemState::new() };
        for tick in 0..59 {
            state = step(state, &snap(TARGET + state.held_cmd), state.held_cmd, true, &cfg(), tick * 1000, true).0;
        }
        assert_eq!(state.trips, 4);
        state = step(state, &snap(TARGET + state.held_cmd), state.held_cmd, true, &cfg(), 59_000, true).0;
        assert_eq!(state.trips, 0);
    }
```

- [ ] **Step 7：确认失败（重填退避）**

Run: `cargo test -p resguard-core controller::memory`
预期：构建失败，`cannot find` `backoff_ms` / `Backoff` / `trips`。

- [ ] **Step 8：实现（重填退避）**——四处改动

(a) 常量与退避时长：

```rust
/// 重填前指数退避：首次 5 秒，连续触底每次翻倍，上限 2 分钟。
pub const BACKOFF_INITIAL_MS: i64 = 5_000;
pub const BACKOFF_MAX_MS: i64 = 120_000;
/// Normal 状态连续满这么多 tick 后，退避指数复位。
pub const BACKOFF_RESET_NORMAL_TICKS: u32 = 60;

/// 第 `trips` 次连续触底后的等待时长。
pub fn backoff_ms(trips: u32) -> i64 {
    (BACKOFF_INITIAL_MS << trips.saturating_sub(1).min(10)).min(BACKOFF_MAX_MS)
}
```

(b) `MemPhase` 增加变体，`label` 增加对应的一行（面板按这个字符串显示阶段，子计划 4 Task 35、Task 41）：

```rust
    /// 已回到恢复线，等待退避结束再重填。
    Backoff,
```

```rust
            MemPhase::Backoff => "backoff",
```

(c) `MemState` 增加三个字段，`new()` 里都填 0：

```rust
    /// 连续触底次数（退避指数）。
    pub trips: u32,
    /// 退避截止时间（Unix 毫秒）。
    pub backoff_until: i64,
    /// Normal 状态连续 tick 数（退避复位用）。
    pub normal_ticks: u32,
```

(d) 用下面的函数整体替换 Task 9 的 `step`：

```rust
pub fn step(state: MemState, s: &Snapshot, held_res: u64, holder_alive: bool, cfg: &MemConfig, now_ms: i64, allow_change: bool) -> (MemState, MemAction) {
    if !cfg.enabled {
        let off = MemState { held_cmd: 0, phase: MemPhase::Normal, holder_expected: false, ..state };
        return (off, MemAction { target_bytes: 0, rebuild_holder: false, holder_needed: false });
    }
    let total = s.mem_total;
    let floor = pct_bytes(total, cfg.safety_floor_percent);
    let resume = pct_bytes(total, cfg.safety_floor_percent + FLOOR_RESUME_MARGIN_PERCENT);

    // 定案 M1：holder 被 OOM 杀或异常退出后 held 立即清零——旧进程的内存已不存在。
    if state.holder_expected && !holder_alive {
        // 退出时处于底线状态，或上一个采样点尚未回到恢复线：转入"底线触发"，等恢复线；否则下一 tick 直接重建。
        let to_floor = matches!(state.phase, MemPhase::FloorTripped | MemPhase::Backoff) || state.last_available < resume;
        let entered_floor = to_floor && state.phase != MemPhase::FloorTripped;
        let next = MemState {
            held_cmd: 0,
            phase: if to_floor { MemPhase::FloorTripped } else { state.phase },
            trips: state.trips.saturating_add(u32::from(entered_floor)),
            normal_ticks: 0,
            last_available: s.mem_available,
            holder_expected: false,
            ..state
        };
        return (next, MemAction { target_bytes: 0, rebuild_holder: false, holder_needed: true });
    }

    // 安全底线优先于目标；回到恢复线之后先退避一段，等待结束才按减半速率重填。
    let (phase, backoff_until) = match state.phase {
        MemPhase::Normal | MemPhase::Recovering if s.mem_available < floor => (MemPhase::FloorTripped, state.backoff_until),
        MemPhase::FloorTripped if s.mem_available >= resume => (MemPhase::Backoff, now_ms + backoff_ms(state.trips)),
        // 等待期内内存又吃紧：回到触发态，重新等恢复线
        MemPhase::Backoff if s.mem_available < resume => (MemPhase::FloorTripped, state.backoff_until),
        MemPhase::Backoff if now_ms >= state.backoff_until => (MemPhase::Recovering, state.backoff_until),
        other => (other, state.backoff_until),
    };
    let entered_floor = phase == MemPhase::FloorTripped && state.phase != MemPhase::FloorTripped;
    let trips = if entered_floor { state.trips.saturating_add(1) } else { state.trips };
    if matches!(phase, MemPhase::FloorTripped | MemPhase::Backoff) {
        let next = MemState { held_cmd: 0, phase, trips, backoff_until, normal_ticks: 0, last_available: s.mem_available, holder_expected: state.holder_expected };
        return (next, MemAction { target_bytes: 0, rebuild_holder: false, holder_needed: true });
    }

    // S1：死区以实测利用率为准。误差 = 目标 − mem_used。
    let err = pct_bytes(total, cfg.target_percent) as i64 - s.mem_used as i64;
    let inside = err.unsigned_abs() <= pct_bytes(total, cfg.deadband_percent);
    let held_cmd = if allow_change && !inside {
        // 速率限幅：恢复期减半
        let (up, down) = if phase == MemPhase::Recovering { (STEP_UP_BYTES / 2, STEP_DOWN_BYTES / 2) } else { (STEP_UP_BYTES, STEP_DOWN_BYTES) };
        // M4：需要的驻留量 = 实际驻留 + 误差。命令量向它逼近，单 tick 不超过限幅。
        (err + held_res as i64).clamp(state.held_cmd as i64 - down as i64, state.held_cmd as i64 + up as i64).max(0) as u64
    } else {
        state.held_cmd
    };
    let phase = if phase == MemPhase::Recovering && inside { MemPhase::Normal } else { phase };
    // 退避复位：Normal 连续满 60 tick
    let normal_ticks = if phase == MemPhase::Normal { state.normal_ticks.saturating_add(1) } else { 0 };
    let trips = if normal_ticks >= BACKOFF_RESET_NORMAL_TICKS { 0 } else { state.trips };
    let rebuild_holder = !holder_alive && held_cmd > 0;
    let holder_expected = state.holder_expected || rebuild_holder;
    let next = MemState { held_cmd, phase, trips, backoff_until, normal_ticks, last_available: s.mem_available, holder_expected };
    (next, MemAction { target_bytes: held_cmd, rebuild_holder, holder_needed: true })
}
```

- [ ] **Step 9：确认通过（重填退避）**

Run: `cargo test -p resguard-core controller::memory`
预期：`19 passed`。

- [ ] **Step 10：提交（重填退避）**

```bash
git add crates/resguard-core
git commit -m "feat: 重填前指数退避（5 秒起、上限 2 分钟，退避指数 60 秒复位）"
```

- [ ] **Step 11：写失败测试（holder 崩溃风暴暂停）**——在 `memory.rs` 的测试模块末尾追加

```rust
    #[test]
    fn while_suspended_the_holder_is_not_rebuilt_and_the_hold_does_not_move() {
        // holder 在常规状态下退出并清账之后，进入崩溃风暴暂停（子计划 3 Task 25）：不重建、持有量不动
        let suspended = MemState { suspended_until: 60_000, ..MemState::new() };
        let (next, action) = step(suspended, &snap(GIB), 0, false, &cfg(), 5_000, true);
        assert!(!action.rebuild_holder);
        assert_eq!(next.held_cmd, 0);
        // 暂停结束：按常规控制律重填
        let (next, action) = step(suspended, &snap(GIB), 0, false, &cfg(), 60_000, true);
        assert!(action.rebuild_holder);
        assert_eq!(next.held_cmd, 64 * MIB);
    }

    #[test]
    fn suspension_keeps_the_floor_logic_and_the_half_rate_refill() {
        // 恢复期内进入暂停：底线迟滞照常，减半速率不丢
        let suspended = MemState { phase: MemPhase::Recovering, suspended_until: 60_000, ..MemState::new() };
        let (next, action) = step(suspended, &snap(GIB), 0, false, &cfg(), 5_000, true);
        assert_eq!(next.phase, MemPhase::Recovering);
        assert_eq!(next.held_cmd, 0);
        assert!(!action.rebuild_holder);
        let (next, action) = step(suspended, &snap(GIB), 0, false, &cfg(), 60_000, true);
        assert!(action.rebuild_holder);
        assert_eq!(next.held_cmd, 32 * MIB, "重填速率仍减半");
        let (next, _) = step(suspended, &snap(8 * GIB - 900 * MIB), 0, false, &cfg(), 5_000, true);
        assert_eq!(next.phase, MemPhase::FloorTripped, "暂停期内跌破底线照常处理");
    }
```

- [ ] **Step 12：确认失败**

Run: `cargo test -p resguard-core controller::memory`
预期：构建失败，`no field` `suspended_until`。

- [ ] **Step 13：实现**——两处改动

(a) `MemState` 增加字段，`new()` 里填 0：

```rust
    /// holder 崩溃风暴暂停的截止时间（Unix 毫秒）。期间不重建、持有量不动；底线迟滞照常（子计划 3 Task 25）。
    pub suspended_until: i64,
```

(b) `step` 四处：

- `let resume = …;` 之后加一行 `let suspended = now_ms < state.suspended_until;`
- `let held_cmd = if allow_change && !inside {` 改为 `let held_cmd = if allow_change && !suspended && !inside {`
- `let rebuild_holder = !holder_alive && held_cmd > 0;` 改为 `let rebuild_holder = !holder_alive && held_cmd > 0 && !suspended;`
- 函数里不带 `..state` 的 `MemState { … }` 字面量都补上 `..state`，让 `suspended_until` 原样带过去（M1 清账那一处已经带了；底线与退避分支、函数末尾两处要补）。

- [ ] **Step 14：确认通过**

Run: `cargo test -p resguard-core controller::memory`
预期：`21 passed`。

- [ ] **Step 15：提交**

```bash
git add crates/resguard-core
git commit -m "feat: holder 崩溃风暴暂停——不重建、持有量不动"
```

## Task 11：`Controller` 整合与仿真（规格 §8）

**Files:**
- Modify: `crates/resguard-core/src/controller/mod.rs`
- Create: `crates/resguard-core/tests/sim_controller.rs`

- [ ] **Step 1：写失败测试**

`controller/mod.rs` 追加测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_failures_do_not_pause_and_the_tenth_does() {
        let mut pause = PauseState::default();
        for _ in 0..9 {
            let (next, just_paused) = pause.on_failure();
            assert!(!just_paused);
            pause = next;
        }
        assert!(!pause.paused);
        let (next, just_paused) = pause.on_failure();
        assert!(just_paused && next.paused);
    }

    #[test]
    fn a_good_sample_resets_the_failure_count() {
        let pause = PauseState { fail_streak: 9, ..PauseState::default() };
        assert_eq!(pause.on_success().0, PauseState::default());
    }

    #[test]
    fn pausing_again_while_paused_is_not_a_new_event() {
        let pause = PauseState { fail_streak: 10, paused: true, ..PauseState::default() };
        assert!(!pause.on_failure().1);
    }
}
```

`crates/resguard-core/tests/sim_controller.rs`：

```rust
//! controller 仿真（设计规格 §8）：喂合成的 snapshot 序列，断言 CPU 收敛进死区。
//! 不依赖进程、SQLite 与真实时钟。

use resguard_core::controller::{cpu, memory, ControlDecision, Controller, WorkerState};
use resguard_core::model::Snapshot;

const GIB: u64 = 1024 * 1024 * 1024;

fn cpu_off() -> cpu::CpuConfig {
    cpu::CpuConfig { enabled: false, target: 0.0, deadband: 0.0, max_workers: 0 }
}

fn memory_off() -> memory::MemConfig {
    memory::MemConfig { enabled: false, target_percent: 0.0, deadband_percent: 0.0, safety_floor_percent: 0.0 }
}

/// 被控对象：整机 CPU = 外部负载 + 真实增益 × 本区间生效的 D，带一阶滞后与 ±0.2 个百分点的测量噪声。
struct Plant {
    ncpu: usize,
    external: f32,
    true_gain: f32,
    measured: f32,
    seed: u64,
}

impl Plant {
    fn new(ncpu: usize, external: f32) -> Self {
        Self { ncpu, external, true_gain: 100.0 / ncpu as f32, measured: external, seed: 0x2545_F491_4F6C_DD1D }
    }

    fn noise(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.seed >> 33) as f32 / (1u64 << 31) as f32 - 0.5) * 0.4
    }

    fn observe(&mut self, d: f32) -> Snapshot {
        let load_worker = self.true_gain * d;
        self.measured += 0.5 * (self.external + load_worker - self.measured);
        Snapshot {
            ts: 0,
            cpu_total: (self.measured + self.noise()).clamp(0.0, 100.0),
            cpu_iowait: 0.0,
            cpu_cores: vec![0.0; self.ncpu],
            mem_total: 8 * GIB,
            mem_used: 2 * GIB,
            mem_available: 6 * GIB,
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker,
            load_holder: 0.0,
        }
    }
}

struct CpuSim {
    plant: Plant,
    controller: Controller,
    cpu_cfg: cpu::CpuConfig,
    /// 下一个采样区间内生效的 D。
    current_d: f32,
}

impl CpuSim {
    fn new(ncpu: usize, target: f32) -> Self {
        Self {
            plant: Plant::new(ncpu, 0.0),
            controller: Controller::new(ncpu),
            cpu_cfg: cpu::CpuConfig { enabled: true, target, deadband: 5.0, max_workers: ncpu as u32 },
            current_d: 0.0,
        }
    }

    fn run(&mut self, ticks: usize) -> Vec<(Snapshot, ControlDecision)> {
        (0..ticks)
            .map(|_| {
                // 测得的是"当前生效的 D"带来的负载；决策算出的新 D 从下一个区间开始生效（H1 第二点）
                let snapshot = self.plant.observe(self.current_d);
                let decision = self.controller.on_sample(&snapshot, &WorkerState::NONE, &self.cpu_cfg, &memory_off(), 0);
                self.current_d = decision.cpu.d;
                (snapshot, decision)
            })
            .collect()
    }
}

fn inside_fraction(rows: &[(Snapshot, ControlDecision)], target: f32, deadband: f32) -> f32 {
    let inside = rows.iter().filter(|(s, _)| (s.cpu_total - target).abs() <= deadband).count();
    inside as f32 / rows.len().max(1) as f32
}

#[test]
fn target_steps_converge_into_the_deadband_on_four_cores() {
    let mut sim = CpuSim::new(4, 30.0);
    for target in [30.0, 60.0, 20.0, 45.0] {
        sim.cpu_cfg.target = target;
        let rows = sim.run(150);
        let fraction = inside_fraction(&rows[30..], target, 5.0);
        assert!(fraction >= 0.95, "目标 {target}：调节时间后死区内占比 {fraction}");
    }
}

#[test]
fn an_external_load_jump_is_absorbed_by_reducing_d() {
    let mut sim = CpuSim::new(4, 30.0);
    sim.run(60);
    sim.plant.external = 20.0; // 外部负载抬高 20 个百分点
    let rows = sim.run(60);
    assert!(inside_fraction(&rows[30..], 30.0, 5.0) >= 0.95);
    assert!(rows.last().unwrap().1.cpu.d < 0.6, "外部负载升高后 D 应下调");
    sim.plant.external = 0.0;
    let rows = sim.run(60);
    assert!(inside_fraction(&rows[30..], 30.0, 5.0) >= 0.95);
}

#[test]
fn gain_drift_is_tracked_by_the_online_estimate() {
    let mut sim = CpuSim::new(4, 30.0);
    sim.run(60);
    sim.plant.true_gain *= 0.5; // 例如频率变化或被限幅：同样的 D 只带来一半负载
    let rows = sim.run(150);
    assert!(inside_fraction(&rows[60..], 30.0, 5.0) >= 0.95);
    let gain = sim.controller.cpu.gain;
    assert!((12.0..=13.0).contains(&gain), "增益估计应跟到 12.5 附近，实际 {gain}");
}

#[test]
fn low_core_machines_do_not_oscillate_between_worker_counts() {
    // H1 的出发点：1–2 核机器上单个 worker 的贡献大于死区
    for ncpu in [1usize, 2] {
        let mut sim = CpuSim::new(ncpu, 30.0);
        sim.run(80);
        let rows = sim.run(300);
        let counts: std::collections::BTreeSet<u32> = rows.iter().map(|(_, d)| d.cpu.desired_workers).collect();
        assert_eq!(counts.len(), 1, "{ncpu} 核：worker 数在稳定后仍在变化 {counts:?}");
        assert!(inside_fraction(&rows, 30.0, 5.0) >= 0.95, "{ncpu} 核");
    }
}

#[test]
fn saturation_holds_the_cap_and_reports_it() {
    let mut sim = CpuSim::new(4, 95.0);
    sim.cpu_cfg.max_workers = 1; // 最多只能贡献 25%
    let rows = sim.run(60);
    let last = rows.last().unwrap().1.cpu;
    assert!((last.d - 1.0).abs() < 1e-4);
    assert!(rows[20..].iter().all(|(_, d)| d.cpu.saturated));
    assert_eq!(last.desired_workers, 1);
}

#[test]
fn ten_failed_samples_pause_the_loop_and_three_good_ones_resume_it() {
    let mut controller = Controller::new(4);
    let cfg = cpu::CpuConfig { enabled: true, target: 30.0, deadband: 5.0, max_workers: 4 };
    let low = Plant::new(4, 0.0).observe(0.0);
    let first = controller.on_sample(&low, &WorkerState::NONE, &cfg, &memory_off(), 0).cpu.d;
    for i in 1..10 {
        assert!(!controller.on_failure(), "第 {i} 次失败不应触发暂停");
    }
    assert!(controller.on_failure());
    let mut paused = Vec::new();
    for _ in 0..3 {
        paused.push(controller.on_sample(&low, &WorkerState::NONE, &cfg, &memory_off(), 0));
    }
    assert!(paused[0].paused && paused[1].paused);
    assert!((paused[0].cpu.d - first).abs() < 1e-6 && (paused[1].cpu.d - first).abs() < 1e-6, "暂停期 D 不动");
    assert!(paused[2].resumed && !paused[2].paused);
    assert!(paused[2].cpu.d > first, "恢复后的第一个样本应继续调节");
}

/// 内存被控对象：释放立即生效，增长每 tick 最多 512 MiB（touch 需要时间）。
struct MemPlant {
    external: u64,
    resident: u64,
}

impl MemPlant {
    fn observe(&mut self, target: u64) -> Snapshot {
        let step = (target as i64 - self.resident as i64).clamp(-(512 << 20), 512 << 20);
        self.resident = if target < self.resident { target } else { (self.resident as i64 + step) as u64 };
        let used = self.external + self.resident;
        Snapshot {
            ts: 0,
            cpu_total: 0.0,
            cpu_iowait: 0.0,
            cpu_cores: vec![],
            mem_total: 8 * GIB,
            mem_used: used.min(8 * GIB),
            mem_available: (8 * GIB).saturating_sub(used),
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker: 0.0,
            load_holder: 0.0,
        }
    }
}

struct MemSim {
    plant: MemPlant,
    controller: Controller,
    cfg: memory::MemConfig,
    now_ms: i64,
}

impl MemSim {
    fn new() -> Self {
        Self {
            plant: MemPlant { external: GIB, resident: 0 },
            controller: Controller::new(4),
            cfg: memory::MemConfig { enabled: true, target_percent: 40.0, deadband_percent: 3.0, safety_floor_percent: 12.0 },
            now_ms: 0,
        }
    }

    /// 上一个 tick 的命令量就是 holder 本 tick 的目标。
    fn tick(&mut self) -> ControlDecision {
        self.now_ms += 1000;
        let snapshot = self.plant.observe(self.controller.mem.held_cmd);
        let load = WorkerState { holder_resident: self.plant.resident, holder_alive: true };
        self.controller.on_sample(&snapshot, &load, &cpu_off(), &self.cfg, self.now_ms)
    }
}

#[test]
fn memory_converges_to_the_target_and_stays_inside_the_deadband() {
    let mut sim = MemSim::new();
    let mut largest_step = 0;
    for _ in 0..200 {
        let before = sim.controller.mem.held_cmd;
        sim.tick();
        largest_step = largest_step.max(sim.controller.mem.held_cmd.abs_diff(before));
    }
    assert!(largest_step <= 64 * 1024 * 1024, "单 tick 变化 {largest_step}");
    let used = sim.plant.external + sim.plant.resident;
    assert!((used as i64 - 32 * GIB as i64 / 10).abs() <= (3 * 8 * GIB / 100) as i64, "used {used}");
}

#[test]
fn the_safety_floor_releases_and_refill_resumes_at_half_rate() {
    let mut sim = MemSim::new();
    for _ in 0..200 {
        sim.tick();
    }
    assert!(sim.controller.mem.held_cmd > 1024 * 1024 * 1024);
    // 外部进程一下子占用 6.5 GiB：MemAvailable 跌破底线
    sim.plant.external = 65 * GIB / 10;
    let tripped = sim.tick();
    assert_eq!(tripped.mem.target_bytes, 0);
    assert_eq!(sim.controller.mem.phase, memory::MemPhase::FloorTripped);
    // 外部占用回落到原来的水平
    sim.plant.external = GIB;
    let mut largest_step = 0;
    for _ in 0..400 {
        let before = sim.controller.mem.held_cmd;
        sim.tick();
        largest_step = largest_step.max(sim.controller.mem.held_cmd.abs_diff(before));
    }
    assert!(largest_step <= 32 * 1024 * 1024, "恢复期每 tick 不超过 32 MiB，实际 {largest_step}");
    assert_eq!(sim.controller.mem.phase, memory::MemPhase::Normal);
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core`
预期：构建失败，`cannot find type PauseState` 与 `cannot find struct Controller`。

- [ ] **Step 3：最小实现**——`controller/mod.rs` 在 `pub mod cpu; pub mod memory;` 之后、测试模块之前写入

```rust
use crate::model::Snapshot;

/// 连续采样失败多少次后暂停控制回路增减（规格 §3.2、架构说明 §7）。
pub const MAX_CONSECUTIVE_FAILURES: u32 = 10;
/// 暂停后连续成功多少次才恢复。基线没有规定，计划取 3（总览 D-9）。
pub const RESUME_AFTER_OK_SAMPLES: u32 = 3;

/// 采样失败的暂停状态。纯函数：`self` 按值进，新状态按值出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PauseState {
    pub fail_streak: u32,
    pub ok_streak: u32,
    pub paused: bool,
}

impl PauseState {
    /// 采样成功。第二个返回值：本 tick 是否刚从暂停恢复。
    pub fn on_success(self) -> (PauseState, bool) {
        if !self.paused {
            return (PauseState::default(), false);
        }
        let ok_streak = self.ok_streak + 1;
        let resumed = ok_streak >= RESUME_AFTER_OK_SAMPLES;
        let next = PauseState { fail_streak: 0, ok_streak: if resumed { 0 } else { ok_streak }, paused: !resumed };
        (next, resumed)
    }

    /// 采样失败。第二个返回值：本 tick 是否刚进入暂停（调用方据此记 error 事件）。
    pub fn on_failure(self) -> (PauseState, bool) {
        let fail_streak = self.fail_streak.saturating_add(1);
        let paused = self.paused || fail_streak >= MAX_CONSECUTIVE_FAILURES;
        let next = PauseState { fail_streak, ok_streak: 0, paused };
        (next, paused && !self.paused)
    }
}

/// load 模块回传给 controller 的执行状态（架构说明 §1 的 `WorkerState`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerState {
    /// holder 上报的实际驻留量（字节）。
    pub holder_resident: u64,
    pub holder_alive: bool,
}

impl WorkerState {
    /// 没有 holder 也没有驻留量。
    pub const NONE: WorkerState = WorkerState { holder_resident: 0, holder_alive: false };
}

/// 一个 tick 的控制输出（架构说明 §1 的 `ControlDecision`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlDecision {
    pub cpu: cpu::CpuAction,
    pub mem: memory::MemAction,
    pub paused: bool,
    /// 本 tick 刚从暂停恢复。
    pub resumed: bool,
}

/// CPU 与内存两个状态机的持有者。控制律本身是 `cpu::step` 与 `memory::step` 两个纯函数。
#[derive(Debug, Clone)]
pub struct Controller {
    pub cpu: cpu::CpuState,
    pub mem: memory::MemState,
    pub pause: PauseState,
}

impl Controller {
    pub fn new(ncpu: usize) -> Self {
        Self { cpu: cpu::CpuState::new(ncpu), mem: memory::MemState::new(), pause: PauseState::default() }
    }

    /// 采样成功：先推进暂停状态，再各走一步控制律。
    pub fn on_sample(&mut self, s: &Snapshot, load: &WorkerState, cpu_cfg: &cpu::CpuConfig, mem_cfg: &memory::MemConfig, now_ms: i64) -> ControlDecision {
        let (pause, resumed) = self.pause.on_success();
        self.pause = pause;
        // 暂停期只允许"立即让位"类动作（内存触底全释放）；D 与持有量不动
        let allow_change = !pause.paused;
        let (cpu_state, cpu_action) = cpu::step(self.cpu, s, cpu_cfg, now_ms, allow_change);
        let (mem_state, mem_action) = memory::step(self.mem, s, load.holder_resident, load.holder_alive, mem_cfg, now_ms, allow_change);
        self.cpu = cpu_state;
        self.mem = mem_state;
        ControlDecision { cpu: cpu_action, mem: mem_action, paused: pause.paused, resumed }
    }

    /// 采样失败。返回 true 表示本 tick 刚进入暂停。
    pub fn on_failure(&mut self) -> bool {
        let (pause, just_paused) = self.pause.on_failure();
        self.pause = pause;
        just_paused
    }
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core`
预期：单元测试全绿，`tests/sim_controller.rs` 为 `8 passed`。

如果 `low_core_machines…` 或收敛类测试失败：先核对 `Plant::observe` 与 `CpuSim::run` 是否按注释实现（测得的负载对应上一个区间生效的 D），再核对 Task 7、Task 8 的 `step`。**不要用放宽断言的方式通过。** 实现确认无误后仍失败的，停下来报告——那是控制律本身的缺陷，要回到设计层面处理。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "test: Controller 整合、暂停恢复与仿真"
```

## Task 12：配置加载与校验（L9）、重载去重（L3）

**Files:**
- Create: `crates/resguard-core/src/config/mod.rs`、`crates/resguard-core/src/config/reload.rs`
- Modify: `crates/resguard-core/src/lib.rs`（加 `pub mod config;`）

- [ ] **Step 1：写失败测试**

`config/mod.rs` 先写一行 `pub mod reload;`（声明子模块），再写下面的测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// 与仓库首页「配置」一节的示例逐项一致（去掉注释）。
    const README: &str = r#"
[control]
enabled = true
target_cpu = 30.0
deadband = 5.0
max_workers = 0
max_cpu_share = 0.0

[memory]
enabled = true
target_percent = 40.0
deadband_percent = 3.0
safety_floor_percent = 12.0

[store]
path = "~/.local/share/resguard/history.db"
retention_days = 7
auto_cleanup = true

[api]
http_enabled = true
http_listen = "127.0.0.1:7788"
"#;

    fn err(text: &str) -> ConfigError {
        parse(text).expect_err("应被拒绝")
    }

    #[test]
    fn an_empty_file_gives_the_readme_defaults() {
        assert_eq!(parse("").unwrap(), Config::default());
    }

    #[test]
    fn the_readme_example_parses_to_the_same_defaults() {
        assert_eq!(parse(README).unwrap(), Config::default());
    }

    #[test]
    fn an_unknown_key_is_rejected() {
        let e = err("[control]\ntarget = 30.0\n");
        assert!(e.message.contains("unknown field"), "{e}");
    }

    #[test]
    fn out_of_range_values_name_the_offending_field() {
        for (text, field) in [
            ("[control]\ntarget_cpu = 0.5\n", "control.target_cpu"),
            ("[control]\ntarget_cpu = 100.0\n", "control.target_cpu"),
            ("[control]\ndeadband = 25.0\n", "control.deadband"),
            ("[control]\nmax_workers = 5000\n", "control.max_workers"),
            ("[control]\nmax_cpu_share = 150.0\n", "control.max_cpu_share"),
            ("[memory]\ntarget_percent = 0.0\n", "memory.target_percent"),
            ("[memory]\ndeadband_percent = -1.0\n", "memory.deadband_percent"),
            ("[memory]\nsafety_floor_percent = 0.0\n", "memory.safety_floor_percent"),
            ("[store]\nretention_days = 0\n", "store.retention_days"),
            ("[store]\nretention_days = 4000\n", "store.retention_days"),
        ] {
            assert_eq!(err(text).field, field, "{text}");
        }
    }

    #[test]
    fn deadband_must_fit_inside_the_scale_on_both_sides() {
        // 死区上下界都要落在 0–100 内
        assert_eq!(err("[control]\ntarget_cpu = 4.0\n").field, "control.deadband");
        assert_eq!(err("[control]\ntarget_cpu = 96.0\n").field, "control.deadband");
        parse("[control]\ntarget_cpu = 6.0\n").unwrap();
    }

    #[test]
    fn memory_target_must_leave_headroom_above_the_safety_floor() {
        // 85 + 12 + 8 > 100：内存到达目标时 MemAvailable 会贴着底线
        assert_eq!(err("[memory]\ntarget_percent = 85.0\n").field, "memory.target_percent");
        parse("[memory]\ntarget_percent = 80.0\n").unwrap();
    }

    #[test]
    fn nan_and_infinity_are_rejected() {
        assert_eq!(err("[control]\ntarget_cpu = nan\n").field, "control.target_cpu");
        assert_eq!(err("[control]\ndeadband = inf\n").field, "control.deadband");
    }

    #[test]
    fn http_must_listen_on_loopback_with_a_real_port() {
        // 「配置 0.0.0.0 直接拒绝启动」（设计规格 §5.1）
        assert_eq!(err("[api]\nhttp_listen = \"0.0.0.0:7788\"\n").field, "api.http_listen");
        assert_eq!(err("[api]\nhttp_listen = \"192.168.1.2:7788\"\n").field, "api.http_listen");
        assert_eq!(err("[api]\nhttp_listen = \"127.0.0.1:0\"\n").field, "api.http_listen");
        assert_eq!(err("[api]\nhttp_listen = \"localhost:7788\"\n").field, "api.http_listen");
        parse("[api]\nhttp_listen = \"[::1]:7788\"\n").unwrap();
    }

    #[test]
    fn store_path_must_be_absolute_or_start_with_a_tilde() {
        assert_eq!(err("[store]\npath = \"history.db\"\n").field, "store.path");
        assert_eq!(err("[store]\npath = \"\"\n").field, "store.path");
        parse("[store]\npath = \"/var/lib/resguard/history.db\"\n").unwrap();
    }

    #[test]
    fn expand_path_uses_the_given_home() {
        let home = std::ffi::OsStr::new("/home/alice");
        assert_eq!(expand_path("~/.local/x.db", Some(home)), Some(PathBuf::from("/home/alice/.local/x.db")));
        assert_eq!(expand_path("/etc/x", None), Some(PathBuf::from("/etc/x")));
        assert_eq!(expand_path("~/x.db", None), None);
    }

    #[test]
    fn load_reports_an_unreadable_file() {
        let e = load(Path::new("/nonexistent/resguard.toml")).expect_err("应失败");
        assert!(e.message.contains("读取"), "{e}");
    }

    #[test]
    fn max_workers_zero_means_the_visible_core_count() {
        assert_eq!(max_workers_or_default(0, 2), 2);
        assert_eq!(max_workers_or_default(0, 16), 16, "不再压到 4：大机器上 4 个 worker 够不着 30% 的目标");
        assert_eq!(max_workers_or_default(0, 0), 1, "数不出核数时至少 1 个");
        assert_eq!(max_workers_or_default(3, 16), 3, "显式配置优先");
    }
}
```

`config/reload.rs` 只写下面的测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_content_is_admitted_only_once() {
        let mut gate = ReloadGate::default();
        assert!(gate.admit(b"target = 1").is_some());
        assert!(gate.admit(b"target = 1").is_none(), "SIGHUP 与文件监听对同一内容只重载一次");
        assert!(gate.admit(b"target = 2").is_some());
    }

    #[test]
    fn a_failed_attempt_is_not_retried_for_identical_content() {
        let mut gate = ReloadGate::default();
        assert!(gate.admit(b"broken").is_some());
        assert!(gate.admit(b"broken").is_none());
    }

    #[test]
    fn changing_the_listen_address_or_database_path_needs_a_restart() {
        let base = crate::config::parse("").unwrap();
        assert!(restart_required(&base, &base).is_empty());
        let mut moved = base.clone();
        moved.api.http_listen = "127.0.0.1:7789".into();
        assert_eq!(restart_required(&base, &moved), vec!["api.http_listen"]);
        moved.store.path = "/var/lib/resguard/history.db".into();
        assert_eq!(restart_required(&base, &moved), vec!["store.path", "api.http_listen"]);
    }
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard-core config`
预期：构建失败，`cannot find function parse`。

- [ ] **Step 3：最小实现**

`config/mod.rs` 在测试模块上方写入：

```rust
//! 配置：TOML 加载、校验（L9）、默认值。加载与热重载共用同一套校验。热重载的去重在 `reload`，
//! 文件监听在 `watch`（子计划 3 追加）。

pub mod reload;

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// 内存到达目标时，MemAvailable 必须离恢复线还留有余量：底线 + 3% 迟滞，再留 5% 给内核与不可归类的占用。
pub const MEMORY_HEADROOM_PERCENT: f32 = 8.0;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub control: ControlSection,
    pub memory: MemorySection,
    pub store: StoreSection,
    pub api: ApiSection,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ControlSection {
    pub enabled: bool,
    pub target_cpu: f32,
    pub deadband: f32,
    /// 0 = 跟随可见核数。
    pub max_workers: u32,
    /// Phase 1 忽略（可选 cgroup 硬上限推迟到 Phase 2，定案 1b）。
    pub max_cpu_share: f32,
}

impl Default for ControlSection {
    fn default() -> Self {
        Self { enabled: true, target_cpu: 30.0, deadband: 5.0, max_workers: 0, max_cpu_share: 0.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemorySection {
    pub enabled: bool,
    pub target_percent: f32,
    pub deadband_percent: f32,
    pub safety_floor_percent: f32,
}

impl Default for MemorySection {
    fn default() -> Self {
        Self { enabled: true, target_percent: 40.0, deadband_percent: 3.0, safety_floor_percent: 12.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StoreSection {
    pub path: String,
    pub retention_days: u32,
    pub auto_cleanup: bool,
}

impl Default for StoreSection {
    fn default() -> Self {
        Self { path: "~/.local/share/resguard/history.db".into(), retention_days: 7, auto_cleanup: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiSection {
    pub http_enabled: bool,
    pub http_listen: String,
}

impl Default for ApiSection {
    fn default() -> Self {
        Self { http_enabled: true, http_listen: "127.0.0.1:7788".into() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigError {
    /// 出错字段的 TOML 路径，如 `control.target_cpu`；解析错误时为空串。
    pub field: String,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() { write!(f, "{}", self.message) } else { write!(f, "{}: {}", self.field, self.message) }
    }
}

/// 基线没有给出的取值范围（L9）集中在这里。
pub mod limits {
    pub const TARGET_CPU: (f32, f32) = (1.0, 99.0);
    pub const DEADBAND: (f32, f32) = (0.0, 20.0);
    pub const MAX_WORKERS: u32 = 1024;
    pub const MAX_CPU_SHARE: (f32, f32) = (0.0, 100.0);
    pub const TARGET_PERCENT: (f32, f32) = (1.0, 99.0);
    pub const DEADBAND_PERCENT: (f32, f32) = (0.0, 20.0);
    pub const SAFETY_FLOOR_PERCENT: (f32, f32) = (1.0, 50.0);
    pub const RETENTION_DAYS: (u32, u32) = (1, 3650);
}

/// 解析并校验一段 TOML 文本。
pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let cfg: Config = toml::from_str(text).map_err(|e| ConfigError { field: String::new(), message: format!("TOML 解析失败：{e}") })?;
    validate(&cfg)?;
    Ok(cfg)
}

pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|e| ConfigError { field: String::new(), message: format!("读取配置失败：{e}") })?;
    parse(&text)
}

pub fn validate(cfg: &Config) -> Result<(), ConfigError> {
    let c = &cfg.control;
    in_range("control.target_cpu", c.target_cpu, limits::TARGET_CPU)?;
    in_range("control.deadband", c.deadband, limits::DEADBAND)?;
    // 跨字段：死区上下界必须落在 0–100 内
    if c.deadband >= c.target_cpu.min(100.0 - c.target_cpu) {
        return Err(ConfigError { field: "control.deadband".into(), message: format!("必须小于 min(target_cpu, 100 − target_cpu)，实际 {}", c.deadband) });
    }
    if c.max_workers > limits::MAX_WORKERS {
        return Err(ConfigError { field: "control.max_workers".into(), message: format!("必须不超过 {}", limits::MAX_WORKERS) });
    }
    in_range("control.max_cpu_share", c.max_cpu_share, limits::MAX_CPU_SHARE)?;

    let m = &cfg.memory;
    in_range("memory.target_percent", m.target_percent, limits::TARGET_PERCENT)?;
    in_range("memory.deadband_percent", m.deadband_percent, limits::DEADBAND_PERCENT)?;
    in_range("memory.safety_floor_percent", m.safety_floor_percent, limits::SAFETY_FLOOR_PERCENT)?;
    // 跨字段：内存到达目标时不能贴近安全底线
    if m.target_percent + m.safety_floor_percent + MEMORY_HEADROOM_PERCENT > 100.0 {
        return Err(ConfigError { field: "memory.target_percent".into(), message: format!("target_percent + safety_floor_percent 须不超过 {}", 100.0 - MEMORY_HEADROOM_PERCENT) });
    }

    let s = &cfg.store;
    if !(limits::RETENTION_DAYS.0..=limits::RETENTION_DAYS.1).contains(&s.retention_days) {
        return Err(ConfigError { field: "store.retention_days".into(), message: format!("必须在 {}–{} 之间", limits::RETENTION_DAYS.0, limits::RETENTION_DAYS.1) });
    }
    if s.path.is_empty() || !(s.path.starts_with('/') || s.path.starts_with("~/") || s.path == "~") {
        return Err(ConfigError { field: "store.path".into(), message: "必须是绝对路径，或以 ~ 开头".into() });
    }

    let a = &cfg.api;
    let addr = std::net::SocketAddr::from_str(&a.http_listen)
        .map_err(|_| ConfigError { field: "api.http_listen".into(), message: format!("必须是 IP:端口，实际 {}", a.http_listen) })?;
    if !addr.ip().is_loopback() {
        return Err(ConfigError { field: "api.http_listen".into(), message: format!("只允许绑定回环地址，实际 {}", a.http_listen) });
    }
    if addr.port() == 0 {
        return Err(ConfigError { field: "api.http_listen".into(), message: "端口不能为 0".into() });
    }
    Ok(())
}

fn in_range(field: &str, value: f32, (low, high): (f32, f32)) -> Result<(), ConfigError> {
    if !value.is_finite() || value < low || value > high {
        return Err(ConfigError { field: field.into(), message: format!("必须在 {low}–{high} 之间，实际 {value}") });
    }
    Ok(())
}

/// `max_workers = 0` 表示跟随可见核数（规格 §4.1，2026-12-16 起；此前是 `min(核数, 4)`）。
pub fn max_workers_or_default(configured: u32, ncpu: usize) -> u32 {
    if configured == 0 { (ncpu as u32).max(1) } else { configured }
}

/// 把 `~` 展开成 `home`；其他路径原样返回。`~` 开头而没有 `home` 时返回 `None`。
pub fn expand_path(raw: &str, home: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let Some(rest) = raw.strip_prefix('~') else { return Some(PathBuf::from(raw)) };
    let mut path = PathBuf::from(home?);
    path.push(rest.trim_start_matches('/'));
    Some(path)
}
```

`config/reload.rs` 在测试模块上方写入：

```rust
//! 热重载的去重与"哪些字段需要重启"的判定（L3）。文件监听本身在子计划 3 的 `config/watch.rs`。

use std::hash::{Hash, Hasher};

use super::Config;

/// 文件监听事件的去抖窗口。编辑器保存会产生多个事件，合并成一次重载。
pub const WATCH_DEBOUNCE_MS: i64 = 500;

/// L3：SIGHUP 与文件监听可能对同一份内容重复触发。
#[derive(Debug, Default)]
pub struct ReloadGate {
    last_attempt_hash: Option<u64>,
}

impl ReloadGate {
    /// 与最近一次尝试（无论成败）内容相同则不重载。返回 `Some(hash)` 表示应当加载。
    pub fn admit(&mut self, bytes: &[u8]) -> Option<u64> {
        let hash = content_hash(bytes);
        if self.last_attempt_hash == Some(hash) {
            return None;
        }
        self.last_attempt_hash = Some(hash);
        Some(hash)
    }
}

pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// 热重载时不能在线切换的字段：变了也不生效，只记告警。
pub fn restart_required(old: &Config, new: &Config) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if old.store.path != new.store.path {
        fields.push("store.path");
    }
    if old.api.http_listen != new.api.http_listen {
        fields.push("api.http_listen");
    }
    fields
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard-core config`
预期：`config::mod::tests` 为 `12 passed`，`config::reload::tests` 为 `3 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard-core
git commit -m "feat: 配置加载、范围与跨字段校验、重载去重"
```

## 子计划 1 完成标准

- [ ] `cargo test -p resguard-core` 全绿；`cargo clippy -p resguard-core --all-targets -- -D warnings` 无输出。
- [ ] 仿真覆盖：目标阶跃、外部负载突变、增益漂移、1–2 核不振荡、饱和、暂停恢复、内存收敛与底线恢复。
- [ ] `git log --oneline` 能看到 Task 2–12 各自的提交。
