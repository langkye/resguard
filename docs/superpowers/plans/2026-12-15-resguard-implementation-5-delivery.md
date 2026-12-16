# ResGuard Phase 1 实现计划 · 子计划 5：交付（systemd 单元、e2e、静态构建、CI、覆盖率、文档）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 交付基线里「交付」一类还没落地的部分：systemd 服务单元（L6）、Linux 容器 e2e（L1）、静态构建脚本与发布产物布局、CI 工作流、覆盖率门槛 80%，以及 README 快速开始、uPlot 第三方声明，和 architecture §5、spec §6 里 `--daemon` 兜底的移除（总览 D-15）。

**Architecture:** 范围、提议与任务索引见[实现计划总览](2026-12-15-resguard-implementation.md)。前置：[子计划 1](2026-12-15-resguard-implementation-1-core.md) 至[子计划 4](2026-12-15-resguard-implementation-4-clients.md) 已完成。本子计划不给守护进程加任何行为：Task 44 只落一个单元文件，用一个解析单元文件的测试把 L6 的定案固定下来；Task 45 用真实守护进程在 Linux 上跑 10 分钟，按规格原口径验 CPU 控制；Task 46、Task 47 只写脚本与工作流，不改代码；Task 49 只改文档。设计依据：[架构说明](../../architecture.md) §5、§8、§9，[设计规格](../specs/2026-12-14-resguard-design.md) §6、§8，[README](../../../README.md)。

**Tech Stack:** bash、Rust 集成测试、GitHub Actions、cargo-zigbuild、cargo-llvm-cov、Node 20 及以上（只为跑网页测试）。

---

## 执行约定

与子计划 1 相同：每个任务按五步一组推进（写失败测试 → 确认失败 → 最小实现 → 确认通过 → 提交），任务大就再来一组；不改测试凑通过；类型与函数名是前面子计划定下的接口，不要改名；提交信息 `<type>: <描述>`，不加署名行。本子计划另有四点：

- **本子计划的 Rust 代码没有编译过，工作流没有在 GitHub 上跑过。** 写计划与三轮修订的授权都只有文档（工具链已获授权，到阶段 6 才装），CI 也还没启用：Rust 测试、构建脚本、工作流都是按前四个子计划定下的接口写的，要到实现阶段才能跑出第一条真实结果。在仓库外跑过的只有三样：`build-static.sh --dry-run`、它的测试、`check-ci.sh`（工作流文件在就通过，移走就失败）；工作流文件另验过能被 YAML 解析器读出来，四个 job 都在（见[实现计划总览](2026-12-15-resguard-implementation.md) §1）。看到与本计划写的预期对不上，先怀疑本计划。
- **Task 44、Task 45 落实的是已批准基线没有定死的细节**（总览 D-19、D-20）。实现前先看总览里这两条有没有被用户改过；改过就以用户为准，再动本计划。
- **e2e 与构建需要真 Linux 与工具链。** e2e 要跑满 10 分钟，标了 `#[ignore]`，CI 单独跑；本地 `cargo test --workspace` 不会跑到它。
- **Task 49 要改已批准基线的两处原文**（`--daemon` 兜底）。这是 L5 定案的直接后果，属于有据可查的修订；提交说明里写明依据是审查 L5 与总览 D-15。

---

## Task 44：systemd 服务单元（L6）

**Files:**
- Create: `packaging/resguard.service`
- Create: `crates/resguard/tests/packaging.rs`

> 规格 §6 定了三样：`Type=simple`、`Restart=always`、`RestartSec=2`。审查 L6 指出 `User`、`RuntimeDirectory` 与加固选项都没写，留给计划。本任务的定案是总览 D-19：**以 root 运行的系统单元**。理由只有一条——规格 §5.1 把系统实例的 socket 定在 `/run/resguard.sock`，那个目录只有 root 能建文件。换成专用账户，socket 就建不出来；改用 `RuntimeDirectory=` 把 socket 挪到 `/run/resguard/` 下面，命令行客户端（子计划 3 Task 26 的 `client_candidates`）又找不到它。
>
> 由此带出四件事。系统服务没有 `HOME`，而库文件的默认路径以 `~` 开头（子计划 1 Task 12），所以给 `HOME=/var/lib/resguard`，配 `StateDirectory=resguard`。`ProtectSystem=strict` 把整个文件系统挂成只读，所以 `ReadWritePaths=/run` 放开 socket 所在的目录。同一件事还挡着运行时修改的写回（总览 §4）：系统实例要写 `/etc/resguard/config.toml`，所以配 `ConfigurationDirectory=resguard`——单元启动时把目录建出来，并且把它从 `ProtectSystem=` 的只读范围里放出来（systemd 手册 `ProtectSystem=` 一节说目录类设置 "also exclude the specific directories from the effect of ProtectSystem="）。不设 `User`，`ConfigurationDirectory=` 就不改目录的属主。加固选项里**不能**写 `ProtectHome`、`PrivateUsers`、`ProtectProc`、`ProcSubset`：采集器要读全机进程的 `/proc`（子计划 1 Task 6），双实例探测要看 `/run/user/*`（子计划 3 Task 26）。也**不能**写 `CapabilityBoundingSet=`：worker 靠 `setpriority` 把自己降到 nice 10，设不了就拒绝启动（D-22），而 root 默认带着 `CAP_SYS_NICE`，清空能力集恰恰会把它拿掉。
>
> 代价要说在明处：socket 权限 0600（D-17），属主是 root，于是别的用户连不上，终端面板与命令行要 `sudo`；其余人看面板走网页。这一条写进 Task 49 的 README。

- [ ] **Step 1：写失败测试**

`crates/resguard/tests/packaging.rs` 只写：

```rust
//! `packaging/resguard.service`：规格 §6 定下的生命周期，与本计划有意挑选的加固选项。
//! 加固选项是挑过的——改它的人要同时改这里。

use std::path::PathBuf;

fn unit_text() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packaging/resguard.service");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读不到 {}：{e}", path.display()))
}

/// 单元文件里的设置项：`[小节]` 下的 `名字=值`。值两头的空白去掉，注释不算。
fn settings(text: &str) -> Vec<(String, String, String)> {
    let mut section = String::new();
    text.lines()
        .filter_map(|line| line.split('#').next())
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .filter_map(|line| match line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            Some(name) => {
                section = name.to_owned();
                None
            }
            None => line.split_once('=').map(|(name, value)| (section.clone(), name.trim().to_owned(), value.trim().to_owned())),
        })
        .collect()
}

fn value_of(text: &str, section: &str, name: &str) -> Option<String> {
    settings(text).into_iter().find(|(s, n, _)| s == section && n == name).map(|(_, _, value)| value)
}

fn service_names(text: &str) -> Vec<String> {
    settings(text).into_iter().filter(|(section, _, _)| section == "Service").map(|(_, name, _)| name).collect()
}

#[test]
fn the_lifecycle_is_what_the_spec_fixed() {
    let text = unit_text();
    assert_eq!(value_of(&text, "Service", "Type").as_deref(), Some("simple"));
    assert_eq!(value_of(&text, "Service", "Restart").as_deref(), Some("always"));
    assert_eq!(value_of(&text, "Service", "RestartSec").as_deref(), Some("2"));
    assert_eq!(value_of(&text, "Install", "WantedBy").as_deref(), Some("multi-user.target"));
}

#[test]
fn the_service_runs_the_daemon_subcommand_and_nothing_else() {
    let text = unit_text();
    assert_eq!(value_of(&text, "Service", "ExecStart").as_deref(), Some("/usr/local/bin/resguard daemon"), "L5：没有 --daemon 开关");
}

#[test]
fn the_hardening_keeps_the_collector_and_the_workers_working() {
    let names = service_names(&unit_text());
    // 这四条会把 /proc 或 /run/user 藏起来，采集与双实例探测都会瞎
    for blind in ["ProtectHome", "PrivateUsers", "ProtectProc", "ProcSubset"] {
        assert!(!names.iter().any(|name| name == blind), "{blind} 会让采集器看不见它该看的东西");
    }
    // 清空能力集会拿掉 CAP_SYS_NICE，worker 设不了 nice 10
    assert!(!names.iter().any(|name| name == "CapabilityBoundingSet"), "CapabilityBoundingSet 会让 worker 起不来");
    // 以 root 运行是 D-19 的定案：不设 User
    assert!(!names.iter().any(|name| name == "User"), "系统实例的 socket 在 /run 下，只能由 root 建");
    // RuntimeDirectory 会把 socket 挪到客户端不找的地方
    assert!(!names.iter().any(|name| name == "RuntimeDirectory"), "RuntimeDirectory 会挪走 socket");
}

#[test]
fn the_hardening_that_costs_nothing_is_switched_on() {
    let text = unit_text();
    for name in ["NoNewPrivileges", "PrivateTmp", "PrivateDevices", "ProtectKernelTunables", "ProtectKernelModules", "ProtectControlGroups", "RestrictNamespaces", "LockPersonality", "MemoryDenyWriteExecute"] {
        assert_eq!(value_of(&text, "Service", name).as_deref(), Some("yes"), "{name} 应为 yes");
    }
    assert_eq!(value_of(&text, "Service", "ProtectSystem").as_deref(), Some("strict"));
    // 只用得到 Unix socket 与回环端口上的 TCP
    assert_eq!(value_of(&text, "Service", "RestrictAddressFamilies").as_deref(), Some("AF_UNIX AF_INET"));
}

#[test]
fn the_home_and_the_writable_paths_follow_from_the_defaults() {
    let text = unit_text();
    // 系统服务没有 HOME；库文件默认路径以 ~ 开头
    assert_eq!(value_of(&text, "Service", "Environment").as_deref(), Some("HOME=/var/lib/resguard"));
    assert_eq!(value_of(&text, "Service", "StateDirectory").as_deref(), Some("resguard"));
    // socket 与锁文件直接建在 /run 下
    assert_eq!(value_of(&text, "Service", "ReadWritePaths").as_deref(), Some("/run"));
    // 运行时修改写回 /etc/resguard/config.toml：目录要在启动时建出来，并且在 strict 下可写
    assert_eq!(value_of(&text, "Service", "ConfigurationDirectory").as_deref(), Some("resguard"));
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard --test packaging`

预期：构建通过，5 个测试全部 `FAILED`，都是同一句 panic——`读不到 …/packaging/resguard.service：No such file or directory`。

- [ ] **Step 3：写单元文件**

`packaging/resguard.service` 只写：

```ini
# ResGuard 系统实例：开机自启、常驻。安装步骤见 README「快速开始」。
#
# 这个单元以 root 运行。规格 §5.1 把系统实例的 socket 定在 /run/resguard.sock，
# 那个目录只有 root 能建文件。socket 的权限是 0600，所以终端面板与命令行要用 sudo；
# 其他用户看面板走网页（sudo resguard http on，然后打开 http://127.0.0.1:7788）。

[Unit]
Description=ResGuard —— 把资源利用率维持在设定水平线
Documentation=https://github.com/langkye/resguard
# 只绑回环地址：等网络配置好再起，少一条「绑不上」的日志
After=network.target

[Service]
Type=simple
ExecStart=/usr/local/bin/resguard daemon
Restart=always
RestartSec=2
# 守护进程收到 SIGTERM 后 2 秒内退出（子计划 3 Task 33）；卡住时不让关机等太久
TimeoutStopSec=10

# 系统服务没有 HOME，而库文件的默认路径以 ~ 开头。把家指到这里，就不必为了它另写配置
Environment=HOME=/var/lib/resguard
StateDirectory=resguard
# 运行时修改（resguard http on、API 的 PUT）写回 /etc/resguard/config.toml。下面 ProtectSystem=strict
# 把整个文件系统挂成只读；这一行让单元启动时把 /etc/resguard 建出来，并把它从只读范围里放出来
ConfigurationDirectory=resguard
# 同上：放开 socket 与锁文件所在的 /run
ReadWritePaths=/run

# 加固：只留采集、拉起子进程、绑回环端口要用的东西。
# 不要加 ProtectHome、PrivateUsers、ProtectProc、ProcSubset——采集器要读全机的 /proc，
# 双实例探测要看 /run/user/*。也不要加 CapabilityBoundingSet=——worker 靠 CAP_SYS_NICE 降到 nice 10。
NoNewPrivileges=yes
ProtectSystem=strict
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_UNIX AF_INET
RestrictNamespaces=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes

[Install]
WantedBy=multi-user.target
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard --test packaging`

预期：`5 passed`。

哪个失败先看：

- `the_hardening_that_costs_nothing_is_switched_on`：某一行少写或值不是 `yes`；消息里带着那一项的名字。
- `the_home_and_the_writable_paths_follow_from_the_defaults`：`Environment` 一行多写了别的变量。要加别的环境变量就另起一行 `Environment=`，测试按整行比。少了 `ConfigurationDirectory` 的话，系统实例的运行时修改写不回 `/etc/resguard`。

- [ ] **Step 5：提交**

```bash
git add packaging/resguard.service crates/resguard/tests/packaging.rs
git commit -m "feat: systemd 服务单元与加固选项"
```

**人工检查（不计入步骤，要一台真装了 systemd 的 Linux 机器）。** 测试只能证明文件写了什么；加固选项在这台机器上到底放不放行，只有真跑过才算数。Phase 1 验收前必须做完：

```bash
sudo install -m 755 dist/resguard-linux-amd64 /usr/local/bin/resguard
sudo install -m 644 dist/resguard.service /etc/systemd/system/resguard.service
sudo systemctl daemon-reload
sudo systemctl enable --now resguard
```

1. `systemd-analyze verify /etc/systemd/system/resguard.service` 没有输出。
2. `systemctl status resguard` 是 `active (running)`；`journalctl -u resguard -n 50` 没有「无法启动」。
3. `sudo resguard status` 读得出采样；`sudo resguard http on` 之后 `curl -s http://127.0.0.1:7788/api/status` 有应答。
4. **加固选项放行了哪些操作**：在 `/etc/resguard/config.toml` 里把 CPU 与内存维持都打开，跑 5 分钟。`systemctl show resguard -p NRestarts` 仍是 `0`，`journalctl -u resguard` 里没有 worker 起不来的告警，也没有子进程被信号杀掉的记录。
5. 库文件落在 `/var/lib/resguard/.local/share/resguard/history.db`。
6. `sudo systemctl stop resguard` 两秒内停完，`/run/resguard.sock` 与 `/run/resguard.lock` 都不在了。
7. **运行时修改写得回配置文件**：`sudo resguard http on` 之后，`/etc/resguard/config.toml` 出现，里面有 `http_enabled = true`；`journalctl -u resguard` 里没有「运行时修改写回配置文件失败」。`sudo systemctl restart resguard` 之后开关还开着。这一项验的是 `ConfigurationDirectory=resguard` 真把目录从只读范围里放出来了。

第 4 项不过：逐条注释掉可疑的加固行再试，定位到哪一条就把它从单元文件与两个测试里一起去掉，并在提交说明里写明原因。

> 勘误（2026-12-16，总览 E-99、E-100）：在真装 systemd 252 的 arm64 Linux 容器（debian:bookworm 自装 systemd，--privileged）里按安装步骤装 dist 产物逐项实测，两项检查的预期与产品不符。第 6 项：`systemctl stop` 11 ms 内完成、`/run/resguard.sock` 已消失，但 `/run/resguard.lock` 保留——M3 的 flock 锁文件设计上不删除（lock.rs 没有 unlink，模块测试断言锁文件存在；删掉会造成单实例竞态），该项应只查 socket 不在、服务停止。第 7 项：全新安装没有配置文件且 HTTP 默认开，`resguard http on` 是无变化操作、不写文件；先 `resguard http off`（写回创建 `/etc/resguard/config.toml`，内容 `http_enabled = false`）再 `resguard http on`（原地改回 true）才是要验的写回路径，restart 后开关保留、journal 无写回失败。

---

## Task 45：Linux 容器 e2e（L1）

**Files:**
- Create: `crates/resguard/tests/e2e.rs`

> 规格 §8 的验收口径一个字不改：Linux 容器跑 daemon，target = 30%，10 分钟内 cpu 落在 25–35 的占比 ≥ 90%。审查 L1 指出它没固定容器核数，低核环境下可能不稳。本任务不固定核数，改成两条前提（总览 D-20）：
>
> - **worker 上限等于可见核数。** 2026-12-16 起 `max_workers = 0`（默认值）就是跟随可见核数（规格 §4.1，用户定案）。此前的 `min(核数, 4)` 在 14 核以上的机器上整机最多只有 4 ÷ 14 ≈ 28.6%，够不着 30%，控制环会一直报饱和。e2e 的配置不写上限，直接用默认值：哪台机器上目标都够得着（总览「与基线的差异」第 8 行）。
> - **开跑前机器要够闲。** 守护进程只会往上补负载，压不下别人的。机器在它启动前已经忙过 25%，这条口径量到的是环境。所以先量 5 秒：忙碌比例高于 20% 就不跑，直接报出来。
>
> 低核数本身不再需要固定环境：H1 定的是预算制占空比，子计划 1 Task 11 的仿真已经覆盖 1 核与 2 核。
>
> 窗口按字面取：从第一个采样起满 10 分钟，**调节时间也算在内**。仿真里冷启动约 30 拍进死区，占 600 秒的 5%；口径留的余量也是 5%。取样走 Unix socket 上的 `GET /api/history`，区间取 `[to − 10 分钟 + 1 毫秒, to]`：不超过 10 分钟、落在 15 分钟的原始保留窗内，读到的是每秒一个的原始采样（子计划 2 Task 20），不是分钟聚合值。

本任务两轮，十个步骤：先写「怎么数」（纯函数，哪台机器上都测），再写 e2e 本体（只在 Linux 上）。

- [ ] **Step 1：写失败测试（怎么数）**

`crates/resguard/tests/e2e.rs` 只写：

```rust
//! Linux 容器 e2e（规格 §8）：真守护进程跑 10 分钟，cpu 落在 25–35 的采样占比 ≥ 90%。
//! 验收数字一个不改。本文件补两样规格没说的东西：怎么数（纯函数，哪台机器上都测），
//! 和在什么样的机器上数（前提条件，总览 D-20）。

use resguard_api::proto::HistoryPointDto;

/// 规格 §8：目标 30%，带宽 25–35。
const BAND: (f32, f32) = (25.0, 35.0);

fn point(ts: i64, cpu_total: f32) -> HistoryPointDto {
    HistoryPointDto {
        ts,
        cpu_total,
        cpu_min: cpu_total,
        cpu_max: cpu_total,
        mem_used: 0,
        load_worker: 0.0,
        load_holder: 0.0,
    }
}

#[test]
fn only_samples_inside_25_to_35_count() {
    let points = [point(1, 25.0), point(2, 30.0), point(3, 35.0), point(4, 24.9), point(5, 35.1), point(6, 0.0)];
    assert!((in_band_share(&points) - 0.5).abs() < 1e-9);
}

#[test]
fn no_samples_is_no_share() {
    assert_eq!(in_band_share(&[]), 0.0);
}

#[test]
fn busy_fraction_ignores_the_idle_time_between_two_readings() {
    let first = "cpu  100 0 100 800 0 0 0 0 0 0";
    let second = "cpu  120 0 110 970 0 0 0 0 0 0";
    let busy = busy_between(first, second).unwrap();
    assert!((busy - 0.15).abs() < 1e-9, "{busy}");
}

#[test]
fn a_reading_without_counters_is_not_a_measurement() {
    // 字段不够
    assert_eq!(busy_between("cpu 1 2", "cpu 1 2 3 4 5 6"), None);
    // 两次读数之间时间没走：除数为 0，不当成 0%
    assert_eq!(busy_between("cpu 1 1 1 1 1", "cpu 1 1 1 1 1"), None);
}
```

- [ ] **Step 2：确认失败**

Run: `cargo test -p resguard --test e2e`

预期：构建失败，`error[E0425]: cannot find function in_band_share in this scope`（还有 `busy_between`）。

- [ ] **Step 3：最小实现（怎么数）**

`BAND` 之后加两个函数：

```rust
/// 区间内落在带宽里的采样占比。没有采样是 0——测不出东西不算通过。
fn in_band_share(points: &[HistoryPointDto]) -> f64 {
    if points.is_empty() {
        return 0.0;
    }
    let inside = points.iter().filter(|point| (BAND.0..=BAND.1).contains(&point.cpu_total)).count();
    inside as f64 / points.len() as f64
}

/// `/proc/stat` 第一行的两次读数之间，非空闲时间占全部时间的比例。
/// 读数不全、或两次之间时间没走，都是 `None`。
fn busy_between(first: &str, second: &str) -> Option<f64> {
    let counters = |line: &str| -> Option<Vec<u64>> {
        let values: Vec<u64> = line.split_whitespace().skip(1).map(|field| field.parse::<u64>().ok()).collect::<Option<Vec<u64>>>()?;
        (values.len() >= 5).then_some(values)
    };
    let idle = |values: &[u64]| values[3] + values[4]; // idle + iowait
    let total = |values: &[u64]| values.iter().sum::<u64>();
    let (before, after) = (counters(first)?, counters(second)?);
    let total = total(&after).checked_sub(total(&before))?;
    let idle = idle(&after).checked_sub(idle(&before))?;
    (total > 0).then(|| 1.0 - idle as f64 / total as f64)
}
```

- [ ] **Step 4：确认通过**

Run: `cargo test -p resguard --test e2e`

预期：`4 passed`。

- [ ] **Step 5：提交**

```bash
git add crates/resguard/tests/e2e.rs
git commit -m "test: e2e 的算法——带宽内占比与机器忙碌比例"
```

- [ ] **Step 6：写失败测试（e2e 本体）**

`crates/resguard/tests/e2e.rs` 顶部加两段。`use` 之前加：

```rust
#[cfg(target_os = "linux")]
mod support;
```

文件末尾加：

```rust
/// 真跑一遍。只要 Linux：守护进程拉起的 worker、`/proc/stat` 都只有那儿才有。
#[cfg(target_os = "linux")]
mod linux {
    use std::time::{Duration, Instant};

    use support::Daemon;

    #[test]
    #[ignore = "e2e 要跑满 10 分钟：cargo test --release -p resguard --test e2e -- --ignored --nocapture"]
    fn the_daemon_holds_the_machine_at_thirty_percent_for_ten_minutes() {
        let busy = machine_busy().expect("读得到 /proc/stat");
        assert!(busy < QUIET_MAX_BUSY, "机器太吵，量到的是环境不是控制器：开跑前 CPU 已经有 {:.1}%", busy * 100.0);

        let daemon = Daemon::start(&config_text());
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(RUN_MS as u64) {
            std::thread::sleep(Duration::from_secs(QUIET_PROBE_SECS));
            assert!(daemon.status().is_some(), "守护进程中途退出了。stderr：\n{}", daemon.stderr_text());
        }

        let client = daemon.client().expect("连得上 socket");
        let status = client.status().expect("读得到状态");
        let to = status.snapshot.expect("收尾时应有采样").ts;
        // 不超过 10 分钟、落在原始保留窗内：读到的是每秒一个的原始采样
        let points = client.history(Some(to - RUN_MS + 1), Some(to)).expect("读得到 history");
        assert!(points.len() >= MIN_SAMPLES, "10 分钟里只有 {} 个采样，库没写进去？stderr：\n{}", points.len(), daemon.stderr_text());
        let share = in_band_share(&points);
        assert!(
            share >= MIN_SHARE,
            "10 分钟内 cpu 落在 25–35 的采样占比是 {share:.3}，不到 0.90。收尾时的控制状态：{:?}。stderr：\n{}",
            status.control,
            daemon.stderr_text()
        );
    }
}
```

- [ ] **Step 7：确认失败**

Run: `cargo test -p resguard --test e2e`

预期（只在 Linux 上；macOS 上整个 `mod linux` 不编译，仍是 `4 passed`）：构建失败，`error[E0425]: cannot find value RUN_MS in this scope`——四个常量、两个函数与 `in_band_share` 的导入都还没有。

- [ ] **Step 8：最小实现**

`mod linux` 的 `use support::Daemon;` 换成 `use super::{busy_between, in_band_share};` 与 `use support::Daemon;` 两行，并在测试之前加：

```rust
    /// 规格 §8：跑多久。
    const RUN_MS: i64 = 600_000;
    /// 规格 §8：带宽内的采样占比至少这么高。
    const MIN_SHARE: f64 = 0.90;
    /// 10 分钟里至少要有这么多采样：库写不进去时，不能靠几个点蒙混过去。
    const MIN_SAMPLES: usize = 500;
    /// 开跑前机器自己的忙碌比例不能高于这个数：目标减带宽是 25%，留 5% 余量。
    const QUIET_MAX_BUSY: f64 = 0.20;
    /// 量机器有多忙时，两次读 `/proc/stat` 隔多久。
    const QUIET_PROBE_SECS: u64 = 5;

    /// 只开 CPU 维持：目标 30%、死区 5%。不写 `max_workers`：默认值就是跟随可见核数（总览 D-20），目标在哪台机器上都够得着。
    fn config_text() -> String {
        "[control]\nenabled = true\ntarget_cpu = 30\ndeadband = 5\n[memory]\nenabled = false\n".to_owned()
    }

    /// 机器现在有多忙：隔几秒读两次 `/proc/stat`。读不到是 `None`。
    fn machine_busy() -> Option<f64> {
        let read = || std::fs::read_to_string("/proc/stat").ok()?.lines().next().map(str::to_owned);
        let first = read()?;
        std::thread::sleep(Duration::from_secs(QUIET_PROBE_SECS));
        busy_between(&first, &read()?)
    }
```

> 勘误（2026-12-16，总览 E-93）：Step 8 给出的 `use support::Daemon;` 在嵌套的 `mod linux` 里编不过（E0432：uniform path 不从嵌套模块解析 crate 根的模块名，容器内 rustc 1.100 建议 `use crate::support::Daemon;`）。实现用后者；其余照计划。Step 7 的 Linux RED 除预期的 E0425 外也含这一条 E0432。

- [ ] **Step 9：确认通过**

先跑不带 `--ignored` 的：

Run: `cargo test -p resguard --test e2e`

预期：macOS 上 `4 passed`；Linux 上 `4 passed; 1 ignored`。

再在 Linux 上跑 e2e 本体（约 10 分 15 秒；用 `--release` 是因为发布出去的是优化过的二进制）：

Run: `cargo test --release -p resguard --test e2e -- --ignored --nocapture`

预期：`1 passed`。开发机上先停掉真的在跑的 ResGuard——两个一起补负载，量出来的不是被测的那个。

哪个失败先看：

- **「机器太吵」**：开跑前 CPU 已经高于 20%。换一台闲着的机器或等一会儿再跑；不要调 `QUIET_MAX_BUSY` 凑过去。
- **「守护进程中途退出了」**：消息里带着它的 stderr。
- **采样数不足 500**：库没写进去，看 stderr 里的存储降级告警（子计划 2 Task 21）。
- **占比不到 0.90**，看消息里的控制状态：`saturated: true` 是 worker 加不够（目标够不着），`workers` 的数在收尾时还很大、`zone` 不在死区内，是控制环没收住。把 `client.history` 的点打出来看曲线，回到子计划 1 的仿真里补一个能复现的用例，修控制器，不改这里的目标与带宽。

- [ ] **Step 10：提交**

```bash
git add crates/resguard/tests/e2e.rs
git commit -m "test: Linux 容器 e2e——10 分钟内 cpu 落在 25–35 的占比不低于 90%"
```

---

## Task 46：静态构建与发布产物布局

**Files:**
- Create: `scripts/build-static.sh`
- Create: `scripts/build-static.test.sh`

> 架构说明 §9 要求 `x86_64-unknown-linux-musl` 与 `aarch64-unknown-linux-musl` 两个 target、`cargo zigbuild` 全静态产物。产物布局是总览 D-21：`dist/` 下三个文件——`resguard-linux-amd64`、`resguard-linux-arm64`、`resguard.service`。前两个的名字对上 README 里的下载链接，第三个从 `packaging/resguard.service` 原样复制，发布时三个一起当附件传上去。
>
> 脚本带一个 `--dry-run`：只打印要执行的命令。测试靠它——不需要 zig 与 Rust 工具链就能验脚本编排对了没有。

- [ ] **Step 1：写失败测试**

`scripts/build-static.test.sh` 只写：

```bash
#!/usr/bin/env bash
# build-static.sh 的试跑测试：--dry-run 只打印命令，不需要工具链。
set -euo pipefail
cd "$(dirname "$0")/.."

expected=$(cat <<'PLAN'
+ rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
+ mkdir -p dist
+ cargo zigbuild --release --target x86_64-unknown-linux-musl
+ install -m 755 target/x86_64-unknown-linux-musl/release/resguard dist/resguard-linux-amd64
+ cargo zigbuild --release --target aarch64-unknown-linux-musl
+ install -m 755 target/aarch64-unknown-linux-musl/release/resguard dist/resguard-linux-arm64
+ install -m 644 packaging/resguard.service dist/resguard.service
PLAN
)
actual="$(bash scripts/build-static.sh --dry-run)"
if [ "$actual" != "$expected" ]; then
  echo "试跑输出与预期不符（< 预期，> 实际）："
  diff <(echo "$expected") <(echo "$actual") || true
  exit 1
fi

# 试跑不留痕迹
[ ! -e dist ]
# 不认识的参数：退出码 2
if bash scripts/build-static.sh --nonsense >/dev/null 2>&1; then
  echo "不认识的参数应该以退出码 2 结束"
  exit 1
fi
echo "build-static.sh：通过"
```

> 勘误（2026-12-16，总览 E-95）：Step 1 测试里的 `[ ! -e dist ]` 是 `set -e` 下的裸断言——真跑过构建之后 `dist/` 本来就在，这条必然为假并静默退出（退出码 1、没有输出；全新 checkout 的 CI 不会撞上，本机先真跑再复验必挂）。实现改为与 `dist/` 预先存在兼容的不变量：试跑前记下它的存在性与内容指纹（条目清单加每个文件的校验和与大小），试跑后断言原本没有的仍没有、原本有的内容不变；每条失败路径都打印原因。Step 2 与 Step 4 的预期不变。

- [ ] **Step 2：确认失败**

Run: `bash scripts/build-static.test.sh`

预期：`bash: scripts/build-static.sh: No such file or directory`，退出码 127。

- [ ] **Step 3：最小实现**

`scripts/build-static.sh` 只写：

```bash
#!/usr/bin/env bash
# 静态构建（架构说明 §9）：两个 musl target，cargo zigbuild 出全静态二进制。
# 产物放 dist/：resguard-linux-amd64、resguard-linux-arm64、resguard.service（总览 D-21）。
set -euo pipefail

cd "$(dirname "$0")/.."

targets=(x86_64-unknown-linux-musl aarch64-unknown-linux-musl)
names=(resguard-linux-amd64 resguard-linux-arm64)

dry_run=false
case "${1:-}" in
  --dry-run) dry_run=true ;;
  "") ;;
  *) echo "用法：$0 [--dry-run]（--dry-run 只打印命令）" >&2; exit 2 ;;
esac

# 试跑时只打印命令；真跑时执行。
run() {
  echo "+ $*"
  "$dry_run" || "$@"
}

run rustup target add "${targets[@]}"
run mkdir -p dist
for i in "${!targets[@]}"; do
  run cargo zigbuild --release --target "${targets[$i]}"
  run install -m 755 "target/${targets[$i]}/release/resguard" "dist/${names[$i]}"
done
run install -m 644 packaging/resguard.service dist/resguard.service
```

`dist/` 加进 `.gitignore`（产物不入库）。

- [ ] **Step 4：确认通过**

Run: `bash scripts/build-static.test.sh`

预期：`build-static.sh：通过`。

真跑一次要等 zig 与 cargo-zigbuild 装好（工具安装属于阶段 6 的授权范围）。真跑的预期是 `dist/` 下出现三个文件，`file dist/resguard-linux-amd64` 里有 `statically linked`。

- [ ] **Step 5：提交**

```bash
git add scripts/build-static.sh scripts/build-static.test.sh .gitignore
git commit -m "chore: 静态构建脚本与发布产物布局"
```

---

## Task 47：CI 工作流

**Files:**
- Create: `scripts/check-ci.sh`
- Create: `.github/workflows/ci.yml`

> 架构说明 §8 的目录树里列了 `.github/workflows/ci.yml`，仓库里还没有。工作流跑的就是各子计划「完成标准」里本地要跑的那几条命令，外加两样只在 CI 上做的：静态构建（Task 46）与 Linux 容器 e2e（Task 45）。`scripts/check-ci.sh` 把这份清单固定下来：工作流里少一条就红。
>
> 四个作业：`lint`（格式与 clippy）、`test`（Rust 测试、网页的 Node 测试、构建脚本的试跑测试）、`build`（两个 musl target 的静态构建，产物存成附件）、`e2e`（在 Linux 容器里跑满 10 分钟）。覆盖率作业在 Task 48 加。

- [ ] **Step 1：写失败测试**

`scripts/check-ci.sh` 只写：

```bash
#!/usr/bin/env bash
# CI 必须跑到的命令，一样都不能少。清单与各子计划「完成标准」里本地要跑的检查是同一份。
set -euo pipefail
cd "$(dirname "$0")/.."
workflow=.github/workflows/ci.yml

while IFS= read -r command; do
  if ! grep -qF -- "$command" "$workflow"; then
    echo "CI 里缺这一条：$command"
    exit 1
  fi
done <<'PLAN'
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
node --test web/test/model.test.mjs web/test/csv.test.mjs web/test/chart.test.mjs web/test/view.test.mjs web/test/api.test.mjs web/test/latest.test.mjs web/test/page.test.mjs
bash scripts/build-static.test.sh
bash scripts/build-static.sh
cargo test --release -p resguard --test e2e -- --ignored --nocapture
PLAN
echo "CI 工作流该有的步骤都在"
```

- [ ] **Step 2：确认失败**

Run: `bash scripts/check-ci.sh`

预期：`CI 里缺这一条：cargo fmt --check`，退出码 1。

- [ ] **Step 3：最小实现**

`.github/workflows/ci.yml` 只写：

```yaml
name: CI

on:
  push:
  pull_request:

# 同一分支上有新推送时，取消还在跑的旧一轮
concurrency:
  group: ci-${{ github.ref }}
  cancel-in-progress: true

jobs:
  lint:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: rustfmt, clippy
      - run: cargo fmt --check
      - run: cargo clippy --workspace --all-targets -- -D warnings

  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: actions/setup-node@v4
        with:
          node-version: "20"
      - run: cargo test --workspace
      - run: node --test web/test/model.test.mjs web/test/csv.test.mjs web/test/chart.test.mjs web/test/view.test.mjs web/test/api.test.mjs web/test/latest.test.mjs web/test/page.test.mjs
      - run: bash scripts/build-static.test.sh

  build:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          targets: x86_64-unknown-linux-musl,aarch64-unknown-linux-musl
      - uses: mlugg/setup-zig@v1
      - uses: taiki-e/install-action@cargo-zigbuild
      - run: bash scripts/build-static.sh
      - uses: actions/upload-artifact@v4
        with:
          name: resguard
          path: dist/

  # 规格 §8 的 e2e：在 Linux 容器里跑真守护进程，满 10 分钟
  e2e:
    runs-on: ubuntu-latest
    container: rust:1-slim-bookworm
    steps:
      # 精简镜像里没有 git，checkout 要用
      - run: apt-get update && apt-get install -y --no-install-recommends git
      - uses: actions/checkout@v4
      - run: cargo test --release -p resguard --test e2e -- --ignored --nocapture
```

> 勘误（2026-12-16，总览 E-97）：步骤里的 `mlugg/setup-zig@v1` 没钉版本，默认解析到开发快照（master），镜像逐个 404／503 之后 zig 装不上，build 作业红（CI run 49783856577 实证）。实现钉 `version: 0.17.1`——与本机开发同一版本，cargo-zigbuild 0.25.0 + zig 0.17.1 在每个提交的 musl 交叉编译里实测可用；上游 latest cargo-zigbuild 也是 0.25.0，与本机一致，不必另钉。

> 勘误（2026-12-16，总览 E-98）：上一条的版本钉得没错，但 `mlugg/setup-zig@v1` 本身取不到 0.17.1——它不查 index.json，按旧规则 `zig-<os>-<arch>-<版本>` 自己拼文件名，官方兜底源又是 `ziglang.org/builds`；0.17.x 的发行包叫 `zig-<arch>-<os>-<版本>`、放在 `/download/<版本>/` 下，所以它取哪个源都是 404（CI run 49801988133 实证；把 `mirror` 指向官方目录也不行，拼出来的仍是旧文件名）。实现去掉这一步，改为 `bash scripts/ci-install-zig.sh 0.17.1 "$RUNNER_TEMP/zig"`：从官方 index.json 取发行包地址与 sha256，校验后解包进 PATH；Files 清单相应多一个 `scripts/ci-install-zig.sh`。

- [ ] **Step 4：确认通过**

Run: `bash scripts/check-ci.sh`

预期：`CI 工作流该有的步骤都在`。

- [ ] **Step 5：提交**

```bash
git add .github/workflows/ci.yml scripts/check-ci.sh
git commit -m "ci: 格式、静态检查、测试、静态构建与 Linux 容器 e2e"
```

**人工检查（不计入步骤；本计划写就时工作流没在 GitHub 上跑过）。** 推送分支后打开仓库的 Actions 页，逐个作业看：

1. 四个作业都是绿的。第一次推送大概率有红：各 action 的版本号、`rust:1-slim-bookworm` 这个镜像标签、容器里缺的包，都以当时 GitHub 上实际的报错为准来修，改完把 `scripts/check-ci.sh` 再跑一遍（命令一个字没动才不用改）。
2. `build` 作业的附件里有三个文件；下载 `resguard-linux-amd64`，`ldd` 报「不是动态可执行文件」。
3. `e2e` 作业跑了 10 分钟以上才结束。
4. **网页在发布版里也在**：拿附件里的二进制在一台 Linux 上 `resguard daemon`、`resguard http on`，浏览器打开 `http://127.0.0.1:7788` 看得到页面。调试构建里 `rust-embed` 是从磁盘读 `web/` 的，发布构建才是真的嵌进二进制（子计划 4 Task 43）。

---

## Task 48：覆盖率门槛 80%

**Files:**
- Modify: `scripts/check-ci.sh`（清单加一行）
- Modify: `.github/workflows/ci.yml`（加 `coverage` 作业）

> 门槛是行覆盖率 80%，整个工作区合起来算，用 `cargo llvm-cov` 的 `--fail-under-lines`：不到 80% 命令以非零退出，作业就红。只在 CI 上卡；本地想看明细用同一条命令去掉 `--fail-under-lines`。
>
> 门槛只量 Rust。网页的 `.mjs` 没有覆盖率工具（不引 npm），它们靠 29 个测试与两个人工检查清单兜底。

- [ ] **Step 1：写失败测试**

`scripts/check-ci.sh` 的清单末尾（`PLAN` 那一行之前）加一行：

```bash
cargo llvm-cov --workspace --fail-under-lines 80
```

- [ ] **Step 2：确认失败**

Run: `bash scripts/check-ci.sh`

预期：`CI 里缺这一条：cargo llvm-cov --workspace --fail-under-lines 80`，退出码 1。

- [ ] **Step 3：最小实现**

`.github/workflows/ci.yml` 末尾加第五个作业：

```yaml
  # 行覆盖率门槛 80%：不够就红
  coverage:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: llvm-tools-preview
      - uses: taiki-e/install-action@cargo-llvm-cov
      - run: cargo llvm-cov --workspace --fail-under-lines 80
```

- [ ] **Step 4：确认通过**

Run: `bash scripts/check-ci.sh`

预期：`CI 工作流该有的步骤都在`。

- [ ] **Step 5：把覆盖率真的做到 80%**

CI 卡的是数字，数字要本地先看。`cargo install cargo-llvm-cov --locked` 是装工具：2026-12-16 的授权点名的是 Rust 与 zig 工具链，没有点名它，装之前先向用户确认一句（总览 §2）。装好后：

```bash
cargo llvm-cov --workspace
```

看末尾的 `TOTAL` 行。不到 80%：按文件找最大的几块没测到的代码，回到对应的子计划补测试——补在那些任务自己的测试文件里，并在提交说明里写明是为门槛补的。**不要**用 `#[cfg_attr(coverage, coverage(off))]` 或从统计里排除文件来凑数；也不要为了覆盖去测 getter 一类没有分支的代码。做完把 `scripts/check-ci.sh` 再跑一遍。

- [ ] **Step 6：提交**

```bash
git add .github/workflows/ci.yml scripts/check-ci.sh
git commit -m "ci: 行覆盖率门槛 80%"
```

---

## Task 49：文档同步

**Files:**
- Modify: `README.md`（「快速开始」去掉占位说明；末尾加「第三方声明」）
- Modify: `docs/architecture.md`（§5 生命周期第一条）
- Modify: `docs/superpowers/specs/2026-12-14-resguard-design.md`（文首状态一行、§6 生命周期第一条、§11 决策记录）
- Modify: `docs/README.md`（文档导航里规格一行的状态说明）

> 三件事。README 的「快速开始」自设计阶段起是一句占位，现在按实际命令补全。architecture §5 与 spec §6 都写着「另有 `--daemon` 兜底」：L5 定案去掉这个开关（总览 D-15），守护进程只有 `resguard daemon` 一个子命令、前台运行，常驻交给 systemd 或 `nohup` 一类工具——这两处是**已批准基线的原文**，改它们是 L5 的直接后果，按定案记录照实修订并留痕。uPlot 是 MIT，发布包里的 `LICENSE` 已经原样放在 `web/vendor/LICENSE.uplot`（子计划 4 Task 40），README 里指过去。
>
> README 里顺带写明系统单元以 root 运行带来的用法（Task 44）：命令行与终端面板要 `sudo`。

- [ ] **Step 1：确认现在不对**

Run:

```bash
grep -n '本节将在 Phase 1 实现后补全' README.md; grep -c -- '--daemon' docs/architecture.md docs/superpowers/specs/2026-12-14-resguard-design.md
```

预期：README 第 30 行是那句占位；两个文档各命中 1 处。

- [ ] **Step 2：改 README**

「快速开始」整节（从占位那行到那段代码块）换成：

````markdown
**1. 安装**（构建产物为全静态 musl 二进制，不依赖系统库）：

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard-linux-amd64 -o resguard
chmod +x resguard
sudo mv resguard /usr/local/bin/
```

ARM64 机器把文件名换成 `resguard-linux-arm64`。

**2. 装成系统服务**（推荐）：

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard.service -o resguard.service
sudo install -m 644 resguard.service /etc/systemd/system/resguard.service
sudo systemctl daemon-reload
sudo systemctl enable --now resguard
```

系统服务以 root 运行，它的 socket 文件只有 root 能连：命令行与终端面板都要加 `sudo`。也可以不装系统服务，在用户会话里直接跑前台命令；系统实例与用户实例并存时，Phase 1 只探测并告警。

**3. 看面板**：

```bash
sudo resguard tui          # 终端面板
sudo resguard http on      # 打开网页，然后访问 http://127.0.0.1:7788
sudo resguard status       # 一次性查询，适合脚本
```

没有 systemd 的环境直接跑前台命令，用 `nohup`、`tmux` 一类工具挂着：

```bash
resguard daemon
```
````

「不做什么」一节之后加：

```markdown
## 第三方声明

网页面板引带的 uPlot 1.6.32（`web/vendor/`）以 MIT 许可发布，许可原文见 [web/vendor/LICENSE.uplot](web/vendor/LICENSE.uplot)。本项目自身的许可见 [LICENSE](LICENSE)。
```

- [ ] **Step 3：改架构说明与设计规格**

`docs/architecture.md` §5 生命周期第一条（「守护进程以前台模式运行…」那一行）换成：

```markdown
- 守护进程以前台模式运行，由 systemd 管理（`Type=simple`，`Restart=always`）。系统单元以 root 运行，见 `packaging/resguard.service`；没有 systemd 的环境用 `nohup`、`tmux` 一类工具把前台进程挂着。不设 `--daemon` 开关（2026-12-15 审查 L5）。
```

`docs/superpowers/specs/2026-12-14-resguard-design.md` 三处：

(a) §6 生命周期第一条换成：

```markdown
- systemd `Type=simple`，`Restart=always`，`RestartSec=2`；没有 systemd 的环境把前台进程挂在 `nohup`、`tmux` 一类工具下。不设 `--daemon` 开关。
```

(b) §11 决策记录表末尾加一行：

```markdown
| 守护方式 | `resguard daemon` 前台运行，常驻交给 systemd（以 root 运行的系统单元）或 `nohup` 一类工具；去掉 `--daemon` | 2026-12-15 审查 L5：开关与子命令重复。系统实例的 socket 在 `/run` 下，只有 root 能建 |
```

(c) 文首「状态」一行里，「同日第二轮定案 1b——可选 cgroup 硬上限推迟到 Phase 2——已落入本文」之后加「；审查 L5（去掉 `--daemon`）已按定案记录落入 §6 与 §11」。

`docs/README.md` 文档导航里规格一行的括号说明同步成同样的措辞。

- [ ] **Step 4：确认通过**

Run:

```bash
grep -n '本节将在 Phase 1 实现后补全' README.md; grep -n -- '--daemon' README.md docs/architecture.md docs/superpowers/specs/2026-12-14-resguard-design.md; grep -n 'daemon 兜底' README.md docs/architecture.md docs/superpowers/specs/2026-12-14-resguard-design.md; git diff --check
```

预期：第一条没有输出；`--daemon` 恰好三处命中，都是新写的「去掉／不设 `--daemon` 开关」；`daemon 兜底` 没有输出；`git diff --check` 无输出。再把 README 里新加的两个相对链接、架构说明里的 `packaging/resguard.service` 各点一遍，都指得到。

> 勘误（2026-12-16，总览 E-94）：「恰好三处命中」预期写少了——本任务自己的三处修订（§6 第一条、§11 决策行、文首状态行）之外，架构说明 §5 的替换句也含「不设 `--daemon` 开关」，共四处；README 零处。四处都是新写的「去掉／不设」措辞，核验本意不变。

- [ ] **Step 5：提交**

```bash
git add README.md docs/architecture.md docs/superpowers/specs/2026-12-14-resguard-design.md docs/README.md
git commit -m "docs: 补全快速开始，按 L5 去掉 --daemon，加第三方声明"
```

---

## 子计划 5 完成标准

- [ ] `cargo test -p resguard --test packaging` 是 `5 passed`；`cargo test -p resguard --test e2e` 是 `4 passed; 1 ignored`；Linux 上带 `--ignored --nocapture` 跑过一次 `1 passed`。
- [ ] `bash scripts/build-static.test.sh` 输出 `build-static.sh：通过`；真跑过一次 `bash scripts/build-static.sh`，`dist/` 下三个文件齐全。
- [ ] `bash scripts/check-ci.sh` 输出 `CI 工作流该有的步骤都在`。
- [ ] GitHub 上四个作业与覆盖率作业都是绿的；`cargo llvm-cov --workspace` 的 `TOTAL` 行不低于 80%。
- [ ] README 没有「本节将在 Phase 1 实现后补全」，有「第三方声明」；「`--daemon` 兜底」的说法在 README、架构说明、设计规格里都不再出现，取而代之的是注明「去掉／不设」的三句。
- [ ] Task 44 的人工检查在一台真装了 systemd 的 Linux 机器上做完，七项都过。
- [ ] `git log --oneline` 能看到 Task 44–49 各自的提交。
