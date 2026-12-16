# ResGuard Phase 1 实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 从零实现 ResGuard Phase 1——一个 Rust 守护进程，把机器的 CPU 与内存利用率维持在设定水平线上，带终端面板、内嵌网页、SQLite 历史与 systemd 单元，产出两个 musl 目标的全静态二进制。

**Architecture:** 三个 crate 的 workspace。`resguard-core` 是纯逻辑：采集器、控制回路（`controller` 是按值进、按值出的纯函数，可以仿真）、配置、存储。`resguard-api` 是传输：HTTP/1.1 编解码、六个 JSON 端点的路由、Unix socket 与可开关的 HTTP 监听、内嵌网页。`resguard` 是二进制：守护进程装配、命令行、终端面板。面板都是纯客户端，经 Unix socket 或 HTTP 与守护进程对话，守护进程不知道有没有人在看。

**Tech Stack:** Rust stable（edition 2021）、tokio（`current_thread`）、axum 0.8（只开 `http1` / `tokio` / `json`）、rusqlite（bundled）、notify 7、clap 4、ratatui 0.29、crossterm 0.28、rust-embed 8、`mime_guess` 2、toml_edit 0.22（运行时修改写回配置文件，按原文改值）；网页是原生 ES modules 加 vendored 的 uPlot 1.6.32；构建与发布靠 cargo-zigbuild 与 zig。

---

## 1. 怎么用这份计划

设计依据是 `main` @ `48bdc5f` 上的[设计规格](../specs/2026-12-14-resguard-design.md)、[架构说明](../../architecture.md)与 [README](../../../README.md)——已批准基线；外加 2026-12-16 计划评审的三项定案（规格 §11 同日的三行）：运行时修改写回配置文件、底线恢复后重填前指数退避、`max_workers` 默认跟随可见核数。三项定案对基线的修订与本计划在同一条分支上。仓库里没有实现代码，计划从零开始。

计划拆成五个子计划、49 个任务，**按编号顺序做**：后面的任务把前面的任务定下的类型与函数名当接口用，不要改名，也不要跳着做。每个任务按五步一组推进（写失败测试 → 确认失败 → 最小实现 → 确认通过 → 提交），任务大就再来一组，步骤编号接着往下排；Task 48 多一步「把覆盖率真的做到 80%」，Task 1 只装工具链、两步、没有提交。每个子计划开头有它的执行约定与完成标准。

| 子计划 | 任务 | 产出 |
|---|---|---|
| [1 · 核心逻辑](2026-12-15-resguard-implementation-1-core.md) | 1–12 | 工具链准备、工作区骨架、`Snapshot`、`/proc` 解析、两点差分、Linux 与 macOS 采集器、CPU 控制律、增益在线估计、内存状态机、块尺寸与风暴暂停、`Controller` 仿真、配置校验与重载去重 |
| [2 · 负载与存储](2026-12-15-resguard-implementation-2-load-store.md) | 13–21 | 占空比预算、CPU worker、持有区、holder、孤儿保护、`LoadManager`、存储打开与损坏恢复、降采样与清理、批量提交与写失败降级 |
| [3 · 守护进程与 API](2026-12-15-resguard-implementation-3-daemon-api.md) | 22–34 | API 协议类型、配置文件监听、运行时修改写回、崩溃风暴、运行时目录与单实例锁、`resguard worker`、HTTP/1.1 与客户端、路由、`DaemonCore`、控制命令、监听、`resguard daemon`、热重载 |
| [4 · 客户端](2026-12-15-resguard-implementation-4-clients.md) | 35–43 | 命令行（`status`、`http`、`cleanup`）、TUI 四层、网页数据逻辑与 CSV、趋势图与 uPlot、接口封装与面板文字、页面、内嵌网页与 `GET /` |
| [5 · 交付](2026-12-15-resguard-implementation-5-delivery.md) | 44–49 | systemd 服务单元、Linux 容器 e2e、静态构建脚本、CI 工作流、覆盖率门槛、文档同步 |

本文是总览，只在需要时查：审查事项落在了哪（§3）、两条提议用户怎么批的、批完之后怎么做（§4）、计划自己定了哪些基线没写的数（§5、§6）。任务正文里的「见总览 D-8」「总览 C-1」指的都是 §6。

**这份计划验证到了什么程度。**

- **Rust 代码一行都没有编译过。** 写计划与三轮修订的授权都只有文档（不写实现代码；工具链已获授权，到阶段 6 才装），所以没有编译，也没有拿工具链试跑任何片段。计划里的 Rust 代码、报错原文、`passed` 的个数，都是照着文档推出来的预期，不是跑出来的结果。实现时以测试为准：测试红了先怀疑计划，再看代码。
- **网页的 JavaScript 跑过。** 29 个测试是从计划文本里原样抽出来跑的，在 `UTC`、`Asia/Shanghai`、`America/New_York`、`Pacific/Kiritimati`、`Asia/Kolkata` 五个时区下全绿；页面在一个浏览器里对着假接口打开看过（亮色、暗色、窄窗口各一次）。
- **两个 shell 脚本的试跑跑过**（构建脚本的 `--dry-run` 与它的测试、CI 清单检查）；CI 工作流只验过它能被 YAML 解析器读出来，没有在 GitHub 上跑过。
- **用到的库的行为查过源码**（axum 0.8.1、rust-embed 8.14.0、mime_guess 2.0.5、uPlot 1.6.32 的发布包；写回配置文件用到的 toml_edit 0.22.27、它依赖的 toml_write 0.1.2，以及 `toml` 0.8.23 对 toml_edit 的依赖声明），出处写在对应的任务里。没查到的地方任务里注明了。

没验证到的东西集中列在 §10.3。

---

## 2. 动手之前

- **工具链：安装已获授权（2026-12-16），到阶段 6 再装。** Rust、两个 musl target、zig、cargo-zigbuild 的安装是[子计划 1 的 Task 1](2026-12-15-resguard-implementation-1-core.md)，不含代码；修订计划这几轮不装任何东西。2026-12-16 核对：写计划用的这台开发机上已经有 rustup 与 `stable-aarch64-apple-darwin`（2026-12-15 装入，带 rustfmt、clippy），早于计划文档落盘；两个 musl target、zig、cargo-zigbuild 还没有。所以 Task 1 开工前先照它的 Step 2 查一遍，已经装好的那几样可以跳过。cargo-llvm-cov（Task 48）是另一个 cargo 工具，上面的授权没有点名它：装之前确认一句。
- **Node 只为跑测试。** 网页的 29 个测试用 Node 20 及以上自带的 `node --test`，要写全文件路径（不同版本对「给目录」的处理不一样）。它不是构建链，发布物里没有它。
- **uPlot 不走 npm。** `web/vendor/` 下的三个文件从 uPlot 1.6.32 的发布包原样复制，SHA-256 写在子计划 4 Task 40 的测试里；手改了测试就红。发布包里的 `LICENSE` 一并带上。
- **开发机是 macOS，部署目标是 Linux。** 采集器、worker、holder 都要在 Linux 上才算数：macOS 上 `cargo test --workspace` 全绿只说明纯逻辑没问题，负载与 e2e 要等 CI（子计划 5 Task 45、Task 47）。

---

## 3. 审查事项的落点

设计审查（[审查摘要](../../reviews/2026-12-15-design-review.md)）把下面这些事项「并入实现计划」。逐项对照，没有遗漏：

| 事项 | 审查指出的问题 | 计划怎么落 | 任务 |
|---|---|---|---|
| **M2** | events 表的保留策略没定 | 两道闸：超过 `retention_days` 的删掉；另有行数上限 `EVENTS_MAX_ROWS = 10_000`，每次维护压到上限内。查询端不带 `limit` 给最近 100 条，最多 1000 条（D-7、D-13） | 子计划 2 Task 19、Task 20；子计划 3 Task 29 |
| **M4** | `held` 的账面量与实际驻留不一致（被换出时对不上） | 控制一律以 holder 上报的**实际驻留量**为准，命令量另记；面板上两者不一致时都写出来（D-3） | 子计划 1 Task 9；子计划 2 Task 16；子计划 3 Task 30、Task 31；子计划 4 Task 36、Task 41 |
| **M5** | 固定 64 MB 的块在小内存机器上比死区还大 | 块尺寸随总内存走：1%，夹在 1–64 MiB；只影响之后拉起的 holder（D-2） | 子计划 1 Task 10（Step 1–5）；子计划 2 Task 15、Task 18；子计划 3 Task 30、Task 31 |
| **S1** | `deadband_percent` 配置项存在，却没进内存控制律 | 内存死区 = `deadband_percent × 总内存`，以实测利用率判断是否动作（D-4） | 子计划 1 Task 9 |
| **L1** | e2e 没固定容器核数 | 不固定核数，改成两条前提：worker 上限等于可见核数（2026-12-16 起这就是默认值，e2e 不再另外写上限）、开跑前机器要够闲。验收数字不动（D-20） | 子计划 5 Task 45 |
| **L2** | `/proc/stat` 的首采样点没有可差分的区间 | 首次成功读取只记基线、不产出数据，不决策；读取失败后丢掉基线，下一次成功重新预热（D-10） | 子计划 1 Task 5；子计划 3 Task 30 |
| **L3** | SIGHUP 与文件监听会对同一份内容重复触发 | 去重按内容：原文没变不算一次重载；文件监听另有 500 毫秒的去抖（D-11）。运行时修改写回之后的重载也靠它，不会重载两次 | 子计划 1 Task 12；子计划 3 Task 23、Task 31、Task 34 |
| **L4** | `PUT /api/control` 的运行时修改要不要写回配置文件 | **写回**：先写回配置文件，再走一次配置重载；写不进去时修改只在内存里生效并记 error（2026-12-16 用户否决了「不写回」的提议 P-1，见 §4、D-24）。系统单元为此配 `ConfigurationDirectory=resguard`，`/etc/resguard` 在只读加固下仍可写 | 子计划 3 Task 24、Task 31、Task 33、Task 34；子计划 4 Task 35；子计划 5 Task 44 |
| **L5** | `--daemon` 开关与 `daemon` 子命令重复 | 去掉开关，守护进程只有 `resguard daemon`（D-15）；基线里两处原文在实现时修订并留痕 | 子计划 3 Task 33；子计划 5 Task 44、Task 49 |
| **L6** | systemd 单元的 `User`、`RuntimeDirectory`、加固选项都没写 | 以 root 运行的系统单元，不设 `RuntimeDirectory`，加固选项逐条挑过（D-19） | 子计划 5 Task 44 |
| **L9** | 配置只有示例，没有取值范围与跨字段校验 | 每个字段一个范围，另有两条跨字段规则；配置文件与运行时修改共用同一套校验，写回之前再过一遍（D-6） | 子计划 1 Task 12；子计划 3 Task 24；子计划 4 Task 35 |
| **M1 重填前退避** | 底线触发后立刻重填，会来回触底 | 回到恢复线之后先等一段再重填，5 秒起、每次触底翻倍、上限 2 分钟、60 拍正常后清零（2026-12-16 用户批准了提议 P-2） | 子计划 1 Task 10（Step 6–10）；子计划 4 Task 35、Task 41 |
| **H1 第一点** | 预算周期取多少没定 | 100 毫秒；未用完的预算最多结转一个周期（D-1） | 子计划 2 Task 13 |
| **H1 第二点** | `load_worker` 要与当时生效的 `D` 配对 | 先更新增益、再更新 `D`：更新之前状态里的 `D` 正是上一个区间生效的预算（D-5） | 子计划 1 Task 8 |

---

## 4. 用户对两条提议的批复

两条提议在审查里是「给出提议并标注待用户批准」。**2026-12-16 用户批复：P-1 否决，P-2 批准。** 批复与由此定下的做法如下，实现时照此执行，没有前置条件。两项都已写回基线：规格 §11 各有一行决策记录，规格 §5.2、§6 补了写回的语义。

### P-1 · 运行时修改写回配置文件——否决了「不写回」

原提议：`PUT /api/control`（CPU 开关、目标）与 `PUT /api/http`（HTTP 开关）只改守护进程**内存里**的生效配置，不写配置文件，重启就回到文件里的值。

**用户否决。** 运行时修改必须写回配置文件，再走一次重载。原提议不写回的四个理由，现在都是要满足的需求。设计如下，落点在子计划 3 Task 24（写回与生效配置）、Task 31（两个命令与重载）、Task 33（写到哪里，以及重启之后还在的集成测试）、Task 34（与文件监听的集成测试）：

- **权限——写到哪里。** 写回的目标是启动时读到的那个文件（`--config` 指定的，或按查找顺序找到的，D-16）。启动时没有配置文件的，按实例分：系统实例（以 root 运行，如 systemd 单元）写 `/etc/resguard/config.toml`，root 可写；用户实例写 `~/.config/resguard/config.toml`（设了 `XDG_CONFIG_HOME` 就在它下面）。系统实例不照查找顺序取第一个位置：单元里 `HOME` 指向状态目录 `/var/lib/resguard`，那样会把配置建到那儿去。目录不存在就建；新建的文件权限 `0644`，已有的文件保持它原来的权限。两个环境变量都没有的用户实例没有地方可写：按写回失败处理，错误里说明是这个原因。系统单元是只读加固的（`ProtectSystem=strict`），所以配了 `ConfigurationDirectory=resguard`：`/etc/resguard` 在启动时建出来，并且不在只读范围里（子计划 5 Task 44，真机检查第 7 项）。
- **并发写。** 守护进程里的写回都在同一把锁下面，是串行的；与外部编辑器之间是「后写覆盖先写」，窗口只有读—改—写之间的那一下。替换是原子的：先写同目录下的 `<文件名>.<pid>.tmp`，再改名盖掉原文件——读文件的人不会读到写了一半的配置，两个实例共用同一个文件时临时文件也互不干扰。配置文件是指向别处的符号链接时，改它指向的那个文件，不把链接换成普通文件。
- **注释与格式保留。** 用 toml_edit 按原文改值，不走 `toml` 的序列化：注释、空行、键的顺序、`=` 两侧的间距原样保留。已有的键只换值，行尾注释挪到新值上；键或表不存在就建出来，追加在文件末尾（标准的 `[control]`、`[api]` 表）。写成行内表（`control = { … }`）的在里面改。小数按最短写法落盘（`33.3`，不是 `33.29999923706055`）。`toml` 0.8 自己就依赖 toml_edit 0.22，不多出第二份。
- **与热重载互相触发。** 写回成功之后，守护进程把写进去的内容交给 `reload_config`——SIGHUP 与文件监听走的是同一个函数。所以运行时修改立即生效，并记一条 info「配置已重载」（与 SIGHUP 同义：这次重载里碰到了要重启才生效的字段，照常提示）。文件监听稍后也会为这次保存触发一次：内容没变，被 L3 的按内容去重（子计划 1 Task 12 的 `ReloadGate`，D-11）拦下，不算第二次重载。
- **先校验、后落盘。** 请求先按配置文件的规则校验（L9），越界就是 400，什么都不改。改完的文本再过一遍同一套校验，通不过就不写——写进文件的一定是一份能用的配置，不会把一个坏文件留在磁盘上。
- **写失败时。** 没有权限、文件系统只读、文件读不了或已经不是合法 TOML、没有地方可写：修改照样在内存里生效，记一条 error（「运行时修改写回配置文件失败，只在内存里生效，重启后回到文件里的值」加上原因），状态里 `overridden` 为真，`resguard status` 据此显示「修改未写回：是」。这份修改不丢：下一次任何写回成功时一并落盘。重启之后回到文件里的值。
- **`null` 的意思跟着变。** 原提议里是「清除运行时覆盖」；现在是「放弃这个字段上写回失败的修改」，回到文件里的值，不写文件。
- **配置重载时以文件为准。** 写回失败的修改只在一种情况下保留：这次重载没有动它那个键（文件里的值与写回失败那一刻相同）。别人在文件里改了同一个键，就以文件为准。

状态里 `overridden` 的意思也跟着变：不再是「这个值只改了内存」，而是「内存与配置文件不一致」。显示它的只有 `resguard status`（子计划 4 Task 35）：文字由「运行时修改：是」换成「修改未写回：是」。TUI 与网页这一版不显示这个字段，不用动。

没做的两件事：写回失败不自动重试，靠下一次运行时修改或手动编辑；启动时没有配置文件、后来由运行时修改建出来的，文件监听与 SIGHUP 仍按「启动时没有配置文件」处理，重启之后才有。

### P-2 · 安全底线恢复后、重填之前指数退避——批准

内存维持触到安全底线时 holder 全部释放（定案 M1）。回到恢复线之后**先等一段**再重填——首次 5 秒，连续触底每次翻倍，上限 2 分钟；连续 60 拍正常后清零。

- **为什么这么定**：底线优先于目标（规格 §7）。等一等让外部占用有机会回落，比立刻补回更稳；退避上限 2 分钟保证不会因为一次触底就长时间不工作。
- **落点**：子计划 1 Task 10 的 Step 6–10（常数 `BACKOFF_INITIAL_MS`、`BACKOFF_MAX_MS`、`BACKOFF_RESET_NORMAL_TICKS`），照做即可；做完 Task 10 末尾是 `21 passed`。
- **状态里多了 `backoff` 阶段**（`GET /api/status` 的 `memory.phase`）：命令行与 TUI 的阶段文字（`phase_label`）、网页的告警文字各补一条（子计划 4 Task 35、Task 41）。

---

## 5. 与已批准基线的差异

计划尽量照基线写。下面几处是计划改了、补了，或者读法与字面不同——实现时都会落到代码或文档上，列在这里备查。

| # | 基线怎么写 | 计划怎么做 | 依据 |
|---|---|---|---|
| 1 | 规格 §6、架构说明 §5：「另有 `--daemon` 兜底」 | 没有这个开关。`resguard daemon` 前台运行，常驻交给 systemd 或 `nohup` 一类工具。两处原文在 Task 49 修订，规格 §11 加一行决策记录 | 审查 L5 |
| 2 | 规格 §6 只给了 `Type=simple`、`Restart=always`、`RestartSec=2` | 系统单元以 **root** 运行，不设 `User`、`RuntimeDirectory`；`HOME=/var/lib/resguard`、`StateDirectory=resguard`、`ConfigurationDirectory=resguard`（运行时修改写回 `/etc/resguard` 要用）、`ReadWritePaths=/run` 与十一条加固选项。后果：别的用户连不上系统实例的 socket，命令行与 TUI 要 `sudo` | 审查 L6；见 D-19 |
| 3 | 架构说明 §4.4：`held += clamp(gap, −128 MB, +64 MB)`，`gap = target − (mem_used − held)` | 按 `gap` 的字面执行，`held` 会每拍无界上涨。计划按「命令量向 `gap` 逼近，单拍不超过限幅」实现，`gap` 里的 `held` 取实际驻留量 | 见 C-1 |
| 4 | 规格 §8：「e2e：Linux 容器跑 daemon，target = 30%，10 分钟内 cpu 落在 25–35 的占比 ≥ 90%」 | 数字一个不改。没写的部分由计划补：不固定容器核数，改用两条前提；窗口从第一个采样起算，调节时间算在内 | 审查 L1；见 D-20 |
| 5 | 配置项只有示例值 | 每个字段补了取值范围与两条跨字段规则 | 审查 L9；见 D-6 |
| 6 | 规格 §5.1：socket 在 `$XDG_RUNTIME_DIR/resguard.sock`，回退 `/run/resguard.sock` | 照做。补了 socket 权限 `0600`、退出时删文件，以及配置文件的查找顺序 | 见 D-16、D-17 |
| 7 | 规格 §5.4：网页用 vendored 的 uPlot，无构建链 | 照做。补了内容安全策略、静态文件的路径校验与响应头 | 子计划 4 Task 43 |
| 8 | 第三轮修订前的基线：README 配置示例与规格 §4.1 里 `max_workers = 0` 表示 `min(核数, 4)` | **基线已改**（2026-12-16）：默认跟随可见核数，可显式配置覆盖。计划与改后的基线一致 | 计划评审定案；规格 §11 |

**`max_workers` 默认值的来历。** 第三轮修订之前，README 的配置示例里 `max_workers = 0` 表示 `min(核数, 4)`。4 个 worker 各跑满一个核，在 14 核及以上的机器上整机最多只有 4 ÷ 14 ≈ 28.6%，够不着默认的 30% 目标，控制环会一直报「饱和」。这是基线数值本身的性质，不是实现问题。用户 2026-12-16 决定放弃这个保守上限，默认改成跟随可见核数，理由写在规格 §4.1；基线随本分支修订，所以它记在上表第 8 行，不算差异。计划这边跟着改的是：子计划 1 Task 12 的 `max_workers_or_default` 与它的测试、Task 11 仿真用的默认值、子计划 5 Task 45 的 e2e（直接用默认值，不再显式写上限）。

---

## 6. 计划定下的取舍

基线没有写到的地方，计划自己定了。分三类：**解读**（C，基线写了但有两种读法）、**定值与做法**（D，基线没写）、**常数**（都在代码里有名字）。

### 6.1 解读

- **C-1 · 内存算式的读法。** 架构说明 §4.4 的 `gap` 定义里含着 `held`，字面执行会每拍把 `held` 推高同一个量。计划读作「需要的驻留量与当前实际驻留之差」，命令量向它逼近，单拍最多 +64 MiB、−128 MiB，限幅作用在**命令量**上。子计划 1 Task 9。
- **C-2 · 历史查询的默认窗口。** `GET /api/history` 不带 `from` / `to` 时取最近一小时（`HISTORY_WINDOW_MS = 3_600_000`）。子计划 3 Task 22、Task 30。

### 6.2 定值与做法

| 编号 | 定了什么 | 落点 |
|---|---|---|
| D-1 | 预算周期 100 毫秒（`BUDGET_PERIOD_US = 100_000`）；未用完的预算最多结转一个周期 | 子计划 2 Task 13 |
| D-2 | holder 块尺寸 = 总内存 × 1%，夹在 1–64 MiB（M5） | 子计划 1 Task 10 |
| D-3 | 账面以实际驻留为准：`held_bytes` 是 holder 上报的驻留量，命令量 `held_cmd` 另记（M4） | 子计划 1 Task 9 |
| D-4 | `deadband_percent` 进内存控制律（S1） | 子计划 1 Task 9 |
| D-5 | 每拍先更新增益、再更新 `D`，样本与产生它的预算配对（H1 第二点） | 子计划 1 Task 8 |
| D-6 | 配置范围：`target_cpu` 1–99、`deadband` 0–20、`max_workers` ≤ 1024、`max_cpu_share` 0–100、`target_percent` 1–99、`deadband_percent` 0–20、`safety_floor_percent` 1–50、`retention_days` 1–3650。跨字段：`deadband` 必须小于 `min(target_cpu, 100 − target_cpu)`；`target_percent + safety_floor_percent + 8` 不得超过 100（L9） | 子计划 1 Task 12 |
| D-7 | events 表行数上限 10 000，与保留期并用（M2） | 子计划 2 Task 19、Task 20 |
| D-8 | `D` 低于 0.1 时不更新增益（负载太轻，测不准）；增益估计夹在 0.01–100 | 子计划 1 Task 8 |
| D-9 | 采集连续失败 10 次暂停控制环，连续成功 3 次恢复 | 子计划 1 Task 11 |
| D-10 | 首次成功采样只记基线；失败后丢基线、重新预热（L2） | 子计划 1 Task 5 |
| D-11 | 重载按原文去重；文件监听去抖 500 毫秒（L3） | 子计划 1 Task 12；子计划 3 Task 23 |
| D-12 | 子进程崩溃风暴：60 秒内退出 3 次就暂停拉起 60 秒；worker 与 holder 各算各的 | 子计划 3 Task 25 |
| D-13 | `/api/events` 不带 `limit` 给 100 条，最多 1000 条 | 子计划 3 Task 29 |
| D-14 | 打开库、装配守护进程**不失败**：库打不开就降级运行（采样只在内存里，事件只留环形缓冲），面板上看得出来 | 子计划 2 Task 19；子计划 3 Task 30 |
| D-15 | 没有 `--daemon` 开关（L5） | 子计划 3 Task 33；子计划 5 Task 49 |
| D-16 | 配置文件查找：`--config PATH` 最优先，其次 `$XDG_CONFIG_HOME/resguard/config.toml`、`~/.config/resguard/config.toml`、`/etc/resguard/config.toml`。排在前面的文件读不了或不合法，直接报错退出，不往下找 | 子计划 3 Task 33 |
| D-17 | socket 文件权限 `0600`，退出时删掉 | 子计划 3 Task 32 |
| D-18 | 守护进程用 tokio 的单线程运行时（`current_thread`）：每秒一拍的时序由一处驱动，阻塞的活儿挪出主循环 | 子计划 3 Task 33 |
| D-19 | systemd：以 root 运行的系统单元；不设 `User`、`RuntimeDirectory`、`CapabilityBoundingSet`、`ProtectHome`、`PrivateUsers`、`ProtectProc`、`ProcSubset`（L6）；`ConfigurationDirectory=resguard`，让 `/etc/resguard` 在 `ProtectSystem=strict` 下建得出来、写得进（L4） | 子计划 5 Task 44 |
| D-20 | e2e 的前提：worker 上限等于可见核数——2026-12-16 起这就是默认值，不另外配置；开跑前机器忙碌比例低于 20%（L1） | 子计划 5 Task 45 |
| D-21 | 发布物三个：`resguard-linux-amd64`、`resguard-linux-arm64`、`resguard.service` | 子计划 5 Task 46 |
| D-22 | worker 设不了 nice 10 或 `oom_score_adj` 就拒绝启动、不产生负载，退出码 2 | 子计划 2 Task 14；子计划 3 Task 27 |
| D-23 | 同一条告警至少隔 60 秒才重复（`ERROR_REPEAT_MS`） | 子计划 3 Task 30 |
| D-24 | 运行时修改写回配置文件，再走一次配置重载；写不进去时修改只在内存里生效并记 error，下一次写回成功时一并落盘，`null` 放弃。写回目标：启动时读到的文件；启动时没有配置文件的，系统实例写 `/etc/resguard/config.toml`，用户实例写用户配置目录的第一个位置。全文见 §4（L4） | 子计划 3 Task 24、Task 31、Task 33、Task 34；子计划 4 Task 35 |

D-19、D-20、D-24 落实的是审查点名「并入实现计划」的 L6、L1 与 L4，基线里没有可对照的原文。D-20 与 D-24 按用户 2026-12-16 的批复定下；D-19 实现前请先看一眼合不合意。

### 6.3 其余常数

| 常数 | 值 | 在哪 |
|---|---|---|
| `TICK` | 1 秒（采样与控制周期） | 子计划 3 Task 33 |
| `GAIN_HALF_LIFE_TICKS` | 10 拍 | 子计划 1 Task 8 |
| `MIN_D_FOR_GAIN_UPDATE`、`GAIN_MIN`、`GAIN_MAX` | 0.1、0.01、100.0 | 子计划 1 Task 8 |
| `MAX_CONSECUTIVE_FAILURES`、`RESUME_AFTER_OK_SAMPLES` | 10、3 | 子计划 1 Task 11 |
| `STEP_UP_BYTES`、`STEP_DOWN_BYTES` | 64 MiB、128 MiB（命令量单拍限幅） | 子计划 1 Task 9 |
| `FLOOR_RESUME_MARGIN_PERCENT` | 3.0（高出底线多少才恢复重填） | 子计划 1 Task 9 |
| `MEMORY_HEADROOM_PERCENT` | 8.0（目标 + 底线 + 余量 ≤ 100） | 子计划 1 Task 12 |
| `ABOVE_TICKS_TO_ACT` | 2（高于死区连续几拍才回收） | 子计划 1 Task 7 |
| `BACKOFF_INITIAL_MS`、`BACKOFF_MAX_MS`、`BACKOFF_RESET_NORMAL_TICKS` | 5 秒、2 分钟、60 拍（重填前指数退避） | 子计划 1 Task 10 |
| `STORM_EXITS`、`STORM_WINDOW_MS`、`STORM_HOLD_MS` | 3 次、60 秒、60 秒 | 子计划 3 Task 25 |
| `WORKER_NICE`、`HEARTBEAT_TIMEOUT_US` | 10（worker 的 nice）、10 秒（收不到心跳自退） | 子计划 2 Task 14 |
| `OOM_SCORE_ADJ` | 1000（holder 被换出或杀死时优先） | 子计划 2 Task 16 |
| `RAW_RETENTION_MS`、`RAW_QUERY_MAX_MS` | 15 分钟（原始采样保留）、10 分钟（不超过它就读原始表） | 子计划 2 Task 20 |
| `FLUSH_INTERVAL_MS`、`RETRY_INTERVAL_MS`、`MAINTENANCE_INTERVAL_MS` | 5 秒（多久写一次库）、60 秒（写失败后隔多久再试）、60 秒（降采样与清理的间隔） | 子计划 2 Task 21 |
| `RING_CAPACITY` | 3600（降级时内存里留的采样数） | 子计划 2 Task 21 |
| `WATCH_DEBOUNCE_MS` | 500 毫秒 | 子计划 3 Task 23 |
| `EVENTS_DEFAULT`、`EVENTS_MAX` | 100、1000（`/api/events` 的默认条数与上限） | 子计划 3 Task 29 |
| `HISTORY_WINDOW_MS` | 1 小时（`/api/history` 的默认窗口） | 子计划 3 Task 30 |
| `EVENTS_MAX_ROWS` | 10 000（events 表行数上限） | 子计划 2 Task 19 |
| `SOCKET_MODE` | `0o600` | 子计划 3 Task 32 |
| `HTTP_RETRY` | 10 秒（HTTP 想开但绑不上端口时的重试间隔） | 子计划 3 Task 32 |
| `ERROR_REPEAT_MS` | 60 秒 | 子计划 3 Task 30 |
| `MAX_BODY_BYTES` | 64 MiB（请求体上限） | 子计划 3 Task 28 |
| `POLL_INTERVAL` | 100 毫秒（文件监听的轮询间隔） | 子计划 3 Task 23 |
| `EXIT_OK`、`EXIT_HOLD_FAILED`、`EXIT_SETUP_FAILED` | 0、1、2（负载子进程的退出码） | 子计划 3 Task 27 |
| `NOTICE_MS` | 8 秒（提示行保留多久） | 子计划 4 Task 36、Task 42 |
| `NEW_FILE_MODE` | `0o644`（运行时修改第一次把配置文件建出来时的权限） | 子计划 3 Task 24 |

### 6.4 客户端上由计划定下的选择

规格 §5.3、§5.4 只说了面板要有哪些东西，没说细节。下面这些是计划定的，都在子计划 4，没有编号：

- **时间窗**：五个预设——5 分钟、15 分钟、1 小时、6 小时、24 小时，默认 15 分钟；也能自己填起止时间。
- **CSV 导出**：时间是 UTC，数值保留原值，带 UTF-8 BOM，文件名 `resguard-<起>_<止>.csv`；区间里没有点时只导出表头。
- **两张趋势图各看各的**：指针不联动，各有一个提示框。
- **表格视图**：图下面可展开一张最多 50 行的表，新的在前；图本身一直在。
- **横轴刻度**：相邻两个刻度至少隔 64 像素；刻度间隔大时带上日期，用的是本地时间。
- **配色**：整机 CPU 与 ResGuard 自身两条线，亮暗两套；颜色只给线条，不给文字。
- **内容安全策略**：网页只允许加载自己这份里的脚本与样式，不连别的源，不许被嵌进框架。
- **断线提示**：接口取状态失败时提示行说明原因，恢复后自己消失（最多 8 秒）。
- **测试夹具**：API 的应答类型与 `Snapshot` 派生 `Default`，测试里只写关心的字段。

---

## 7. 文件结构

架构说明 §8 的布局，加上计划细化出来的文件：

```
resguard/
├── Cargo.toml                        # workspace
├── .gitignore                        # 含 dist/
├── crates/
│   ├── resguard-core/                # 纯逻辑：不碰网络与进程
│   │   └── src/
│   │       ├── model.rs              # Snapshot
│   │       ├── proc/                 # /proc 读取与解析
│   │       ├── collector/            # Linux 与 macOS 采集器
│   │       ├── controller/           # cpu、memory、整合
│   │       ├── config/               # 解析、校验、重载去重
│   │       ├── load/                 # 预算、行通道等纯逻辑部分
│   │       └── store/                # SQLite、降采样与清理
│   ├── resguard-api/                 # 传输：协议、编解码、路由、监听、网页
│   │   └── src/
│   │       ├── proto.rs              # DTO、Backend trait、错误体
│   │       ├── http1.rs              # HTTP/1.1 编解码
│   │       ├── router.rs             # 六个 /api/* 端点
│   │       ├── serve.rs              # Unix socket 与 HTTP 监听
│   │       ├── web.rs                # 内嵌网页、GET / 与静态文件
│   │       └── testsupport.rs        # 测试夹具：起一个路由、发一个请求
│   └── resguard/                     # 二进制
│       ├── src/
│       │   ├── main.rs、cli.rs、fmt.rs
│       │   ├── client.rs             # Unix socket 上的 API 客户端
│       │   ├── commands/             # status、http、cleanup
│       │   ├── daemon/               # 装配、每秒一拍、锁、监听、热重载、运行时修改写回
│       │   └── tui/                  # model、view、console、事件循环
│       └── tests/                    # 集成测试 + support/mod.rs（拉起真守护进程）
├── web/                              # 内嵌网页：index.html、style.css、*.mjs、vendor/、test/
├── packaging/resguard.service
├── scripts/                          # build-static.sh、build-static.test.sh、check-ci.sh
├── .github/workflows/ci.yml
├── docs/
└── README.md
```

以各任务「Files」一节列出的路径为准；上面没列全的文件（测试、模块声明）在任务里。

---

## 8. 执行约定

- **先写测试。** 每一步的测试代码在任务里，照着写；红了再看实现。不改测试凑通过。
- **提交信息 `<type>: <描述>`**，中文，一个任务一个提交；不加署名行。
- **类型与函数名是接口。** 后面的任务按名字引用前面的；要改名就把所有引用一起改。
- **测试不碰机器上真实的东西**：运行时目录、配置、库文件都在临时目录里；HTTP 用内核挑的空闲端口，不开默认的 7788。
- **controller 保持纯函数**：按值进、按值出，不读时钟、不碰 IO，所以能用合成的采样序列仿真（子计划 1 Task 11）。
- **对外行为靠集成测试**：拉起真的二进制，经 Unix socket 与 HTTP 对话。
- **错误要看得见**：存储写不进去、子进程拉不起来、HTTP 绑不上端口，都记事件、上面板，不静默吞掉。

---

## 9. 验收

全部做完之后：

- [ ] `cargo test --workspace` 全绿；`cargo clippy --workspace --all-targets -- -D warnings` 无输出；`cargo fmt --check` 无输出。
- [ ] `node --test` 七个网页测试文件：`tests 29`、`pass 29`。
- [ ] Linux 容器 e2e：target 30%，10 分钟内 cpu 落在 25–35 的采样占比 ≥ 90%（子计划 5 Task 45）。
- [ ] `cargo llvm-cov --workspace` 的 `TOTAL` 行不低于 80%。
- [ ] `bash scripts/build-static.sh` 产出 `resguard-linux-amd64`、`resguard-linux-arm64`、`resguard.service`，两个二进制都是全静态。
- [ ] README「命令」一节的六条命令行为一致；TUI 与网页的人工检查清单（子计划 4 Task 38、Task 43）逐项看过。
- [ ] systemd 单元在一台真装了 systemd 的 Linux 上按人工检查跑过（子计划 5 Task 44）。
- [ ] 运行时修改写回了配置文件，重启之后还在（子计划 3 Task 33、Task 34 的集成测试）；写回失败时修改只在内存里生效并记 error（子计划 3 Task 31）。

---

## 10. 写完计划后的自检

### 10.1 规格覆盖

| 规格 | 落点 |
|---|---|
| §2 总体架构、§3 采集与数据模型 | Task 2–6、Task 19–21 |
| §4.1 CPU 控制（死区、比例步进、预算制占空比、增益估计、饱和） | Task 7、Task 8、Task 13、Task 14 |
| §4.2 内存控制（单 holder、安全底线、底线迟滞、重建门控） | Task 9、Task 10、Task 15–18 |
| §4.3 可选硬上限 | 不在本期：2026-12-15 定案推迟到 Phase 2，配置项保留、Phase 1 忽略 |
| §5.1 传输、§5.2 API | Task 22、Task 24、Task 28–32 |
| §5.3 TUI、§5.4 网页 | Task 36–38、Task 39–43 |
| §6 配置与生命周期 | Task 12、Task 23、Task 24、Task 31、Task 33、Task 34、Task 44 |
| §7 安全边界与降级 | Task 17、Task 21、Task 25、Task 26、Task 30 |
| §8 测试策略 | 仿真 Task 11；存储 Task 19–21；真实拉起 Task 18、Task 33；e2e Task 45；CI Task 47 |
| §9 分期 Phase 1 清单 | Task 1–49；Phase 2、Phase 3 不做 |
| §10 环境前置 | Task 1 |

### 10.2 占位与一致性

- 五个子计划里没有留空的步骤：要写代码的步骤都带着代码，要跑的命令都带着预期输出。
- 后面的任务引用的类型、方法、常量名，逐个对过前面的定义；对不上的已经在计划里改正。
- 任务编号 1–49 连续，每个任务都有自己的提交步骤（Task 1 不含代码，没有提交）。

### 10.3 没有验证到的

- **全部 Rust 代码**：没有编译、没有运行。报错原文与测试个数是预期。
- **写回配置文件的几个字节**（Task 24、Task 33）：改完的文件长什么样，是按 toml_edit 0.22.27 与 toml_write 0.1.2 的源码推出来的——已有的键只换值、新键追加在表尾、新建的表前面空一行、小数 `45.0` 与 `33.3` 的写法。没在那个库里真跑过；断言整份文件原文的测试要是红了，先对照库的实际输出，再判断是计划错了还是代码错了。
- **Task 1 的安装命令在已经装有 rustup 的机器上怎么表现**：没有试，见 §2。
- **systemd 加固选项**在这台机器上放不放行（Task 44 的人工检查）。`ConfigurationDirectory=resguard` 把 `/etc/resguard` 从 `ProtectSystem=strict` 的只读范围里放出来，是照 systemd 手册写的，没有在真机上试过（人工检查第 7 项）。
- **GitHub 上的工作流**：各 action 的版本、容器镜像的标签，都要第一次推送后才知道。
- **e2e 在真机器上的占比**：仿真是 95% 以上，真机器上有采样噪声。
- **网页的真实下载**（CSV）、亮暗主题与窄窗口的最终观感、读屏软件的朗读：靠 Task 43 的人工检查。
- **经编码的路径穿越**（`/%2e%2e/` 一类）：测试只断言「不是 200」，没有逐一验证 `Path` 提取器的解码行为。
- **Task 6 的 macOS 采集器**（2026-12-16 起已实现并核对）：CPU ticks 走 Mach `host_statistics(HOST_CPU_LOAD_INFO=3)` 直接 FFI（mach2 0.8 未导出该常量与结构、本机无 `kern.cp_time`），内存走 mach2 0.8 的 `host_statistics64`，32 位回绕在 32 位域差分后转宽。真机冒烟：ncpu=14、1 秒 ticks 增量 1401≈1400、cpu_total 9.42%、mem_total 68.7 GB、mem_available 18.6 GB。

---

## 11. 实现期勘误（2026-12-16）

实现期间以真实编译与测试为准的更正。都不改语义；每条在子计划里就地改过，这里逐条对应。

| 编号 | 更正 | 落点 |
|---|---|---|
| E-1 | `mach2` 的版本：`"0.1"`（crates.io 上不存在）改为 `"0.8"`（解析到 0.8.1） | 子计划 1 Task 2 的 `crates/resguard-core/Cargo.toml` 块 |
| E-2 | `Cargo.lock` 入库：workspace 含二进制，锁文件入库以保证构建可复现；Task 2 提交时一并纳入 | 子计划 1 Task 2 的文件清单 |
| E-3 | Task 5 测试夹具：`times(200, 1700)` 改为 `times(200, 1800)`——`times(user, idle)` 的总量 = user + idle，原值得 100 / 900 ≈ 11.11%，与注释「忙 +100，总量 +1000」和断言 10.0 矛盾；断言未动 | 子计划 1 Task 5 Step 1 的测试块 |
| E-4 | 版本命令：`cargo zigbuild --version`（0.25.0 上报 `unexpected argument '--version' found`）改为 `cargo-zigbuild --version` | 子计划 1 Task 1 Step 2 |
| E-5 | Task 8 测试夹具：`gain_never_reaches_zero` 的 `snap(50.0, 0.0)` 改为 `snap(30.0, 0.0)`——该测试验证的是增益下限，而 above 场景按计划控制律第 2 拍 d = 0.1426、第 3 拍 d = 0，此后 d < `MIN_D_FOR_GAIN_UPDATE`（0.1），增益永远冻结在 20.3063，断言不可能成立；改为死区内场景后 d 恒为 1.0，增益每拍更新，第 113 拍精确到 `GAIN_MIN`，200 拍断言成立。断言与其他测试一律未动；冻结行为已由 `gain_is_not_updated_while_d_is_too_small_to_measure` 覆盖 | 子计划 1 Task 8 Step 1 的测试块 |
| E-6 | Task 10 `block_size_for` 测试：期望值加 `as usize`——实现返回 `usize`，计划断言直接与 `u64` 表达式比较，类型不匹配无法编译；断言语义未动 | 子计划 1 Task 10 Step 1 的测试块 |
| E-7 | Task 11 `PauseState` 测试字面量补 `..PauseState::default()`——计划漏了 `ok_streak` 字段，无法编译；断言语义未动 | 子计划 1 Task 11 Step 1 的 `controller/mod.rs` 测试块 |
| E-8 | Task 11 仿真断言的右值改 `(3 * 8 * GIB / 100) as i64`——左值是 `i64`、右值是 `u64`，类型不匹配无法编译；断言语义未动 | 子计划 1 Task 11 Step 1 的 `sim_controller.rs` 测试块 |
| E-9 | clippy 等价改写：删去 delta.rs 未使用的测试辅助函数 `reading`（dead_code），两处 `.err().expect(…)` 改 `expect_err(…)`（clippy::err_expect）；断言语义未动 | 子计划 1 Task 5 Step 1 与 Task 12 Step 1 的测试块 |
| E-10 | Task 21 `the_retention_policy_takes_effect_after_a_change` 测试改写（用户裁定）：原测试假设保留期清理直接删原始 `samples`，与 spec §3.4（原始行超 15 分钟由聚合任务删除；保留期清理作用于 `samples_1m` 与 `events`）及 Task 20 实现矛盾。改为：auto off 时原始行 2→1（聚合删除超窗原始行）、过期聚合点数 = 1；auto on 后再 maintain，过期聚合点数 = 0、近期原始行仍在。新增 `count_minutes_before` 测试辅助按过期点统计，不断言 `samples_1m` 总数；测试意图（auto_cleanup 开关与保留期重载生效）不变 | 子计划 2 Task 21 Step 1 的测试块 |
| E-11 | Task 21 `degrade` 的双重可变借用：`self.buffer(std::mem::take(&mut self.pending))` 无法编译（E0499），改为先 `let pending = std::mem::take(&mut self.pending);` 再 `self.buffer(pending)`；逻辑未动 | 子计划 2 Task 21 Step 3 的实现块 |
| E-12 | Task 14 真实 CPU 测量测试的并行隔离：macOS 的 `SystemClock` 用 `getrusage(RUSAGE_SELF)` 计全进程 CPU，默认并行下兄弟测试忙循环污染测量。测试侧新增 `TestClock`（macOS 用 `thread_info(THREAD_BASIC_INFO)` 测本线程 CPU，与 Linux `CLOCK_THREAD_CPUTIME_ID` 同语义；其他平台直接用 `SystemClock`，见 E-14），`spawn_loop` 改用它。断言与生产代码未动 | 子计划 2 Task 14 Step 1 的测试块 |
| E-13 | Task 6 macOS 采集器按实际 API 与用户裁定（item 5 option c）落地：CPU ticks 走 Mach `host_statistics(HOST_CPU_LOAD_INFO=3)` 直接 FFI（mach2 0.8 未导出该常量与结构，本机无 `kern.cp_time`）；内存走 mach2 的 `host_statistics64`（mach_host 模块，`HOST_VM_INFO64` 取自 libc）；`integer_t` 在 `mach2::vm_types`、`sysctl` 的 `oldlenp`/`size` 是 `*mut usize`；32 位回绕在 32 位域差分后转宽并补测试；`a_missing_process_counts_as_zero` 两拍之间补 120 ms 真实间隔避免零增量回 Warmup。语义未动 | 子计划 1 Task 6 的 macos 实现块、测试块与 mod.rs |
| E-14 | E-12 的补充：Task 14 测试里「其他平台别名 `SystemClock`」写成 `type TestClock = SystemClock`，而测试把它当值用（`let clock = TestClock`）——类型别名不是值，Linux 的测试目标编译不过（E0423）。改为按平台各一个 `test_clock()` 构造函数：macOS 返回 `TestClock`，其他平台返回 `SystemClock` | 子计划 2 Task 14 Step 1 的测试块 |
| E-15 | Task 22 `serialize_field`：`fn serialize_field<S, T>(fields: &mut S::SerializeMap, …)` 推不出 `S`（E0283），改成泛型 `M: SerializeMap`、`fields: &mut M`；签名等价 | 子计划 3 Task 22 Step 3 的实现块 |
| E-16 | Task 24 `config_write.rs`：`text.parse()` 推断不出目标类型（E0282），写成 `text.parse::<DocumentMut>()` | 子计划 3 Task 24 Step 3 的实现块 |
| E-17 | Task 25 风暴测试：第 4 次退出在 13_000，`STORM_HOLD_MS = 60_000`，暂停到 73_000；计划写 `holding(73_999)` 与 `!holding(74_000)`，多算了 1000 毫秒，改成 `holding(72_999)` 与 `!holding(73_000)`。断言验证的仍是「暂停恰好在 hold_until 结束」 | 子计划 3 Task 25 Step 1 的测试块 |
| E-18 | Task 26 两处：`paths.rs` 测试的 `b"残留的 socket 文件"` 是含非 ASCII 的字节串字面量，编译不过，改成普通字符串；`InstanceLock` 补 `#[derive(Debug)]`，测试的 `unwrap_err()` 要求 Ok 类型实现 Debug | 子计划 3 Task 26 Step 1 的测试块与 Step 3 的实现块 |
| E-19 | Task 22 clippy：`Patch<T>` 手写的 `Default` 实现触发 `clippy::derivable_impls`（`-D warnings` 报错），改为派生并把 `Keep` 标为 `#[default]`；行为不变 | 子计划 3 Task 22 Step 3 的实现块 |
| E-20 | Task 26 clippy：`InstanceLock.file` 从不被读取（dead_code），改名 `_file` 并加注释说明它只为持锁而活着 | 子计划 3 Task 26 Step 3 的实现块 |
| E-21 | `Cargo.lock`：子计划 3 的 Step 5 原来只 `git add crates/…`。Task 22（`resguard-api` 加 tempfile）、Task 24（toml_edit）、Task 26（libc）改了依赖而锁文件没跟着提交，`cargo metadata --locked` 退出码 101；补交之后，改依赖的任务 Step 5 一并 `git add Cargo.lock`（Task 32 见 E-47） | 子计划 3 Task 22、24、26 的 Step 5 |
| E-22 | Task 27 `tests/worker.rs` 的 `wait_for_report`：计划把 `Err(_)` 与 `Line::Eof` 一起当成失败，可 `recv_timeout(1s)` 的 `Timeout` 也落在 `Err(_)` 里。holder 每 1 秒才回报一次，节拍又比测试的等待起步晚，测试稳定在 1.01 秒失败（实测）。改成 `Timeout` 接着等、只有 `Eof` 与 `Disconnected` 算失败；循环 15 次共 15 秒（计划注释写的「10 秒」与循环、末尾 panic 的「15 秒」不一致，改成 15 秒）。断言未动 | 子计划 3 Task 27 Step 1 的测试块 |
| E-23 | Task 27 `worker_main.rs`：`use std::io::{self, Write}` 的 `Write` 没用到（unused_imports）；`load::{self, …}` 的 `self` 只在 macOS 分支用到，Linux 上是未使用的导入（`-D warnings` 报错）。去掉 `Write`，`use resguard_core::load;` 加 `#[cfg(target_os = "macos")]` | 子计划 3 Task 27 Step 3 的实现块 |
| E-24 | Task 28 Step 1 测试块四处把 `&mut Vec<u8>` 传给要求 `BufRead` 的函数，`Vec<u8>` 没实现 `BufRead`（E0277）。改成同块里另外三处已有的 `&mut bytes.as_slice()`，相应去掉多余的 `mut`（否则 unused_mut）。断言未动 | 子计划 3 Task 28 Step 1 的测试块 |
| E-25 | Task 28 Step 1 测试块的 `message(head, body)` 在已经以空行（`\r\n\r\n`）结尾的 head 后面又多拼了一个 `\r\n`，三个读应答的测试必红（正文从多出来的 CRLF 开始读）。辅助函数改成 `format!("{head}{body}")`；四个调用点与断言未动 | 子计划 3 Task 28 Step 1 的测试块 |
| E-26 | Task 22 的两个类型到客户端那一侧不成立，各加一条测试（Step 4 相应是 `10 passed`）：`CleanupBody` 只有 `Deserialize`，客户端发不出 `POST /api/cleanup`，补 `Serialize`，字段加 `skip_serializing_if`（不带参数时请求体是 `{}`，Task 28 的测试就是这么要求的）；`ErrorBody` 序列化时没有字段名就省略 `field`，反序列化却要求它在，客户端解 404 / 405 会失败，字段补 `default`。反序列化既有行为未动 | 子计划 3 Task 22 Step 1 的测试块与 Step 3 的实现块 |
| E-27 | Task 28 Step 8 实现块：`Path`、`Write` 两个导入没用到；`Client` 补 `#[derive(Debug)]`，测试的 `unwrap_err()` 要用 | 子计划 3 Task 28 Step 8 的实现块 |
| E-28 | Task 28 Step 6 夹具：假服务端原来只接受一条连接，而 `connect_any` 靠「连一下再断开」探测，它接到的正是那个立刻断开的探测连接，4 个用例稳定失败（实测）。改成接受循环，跳过起始行就读到 EOF 的探测连接；`&[self.path.clone()]` 是多余克隆（clippy::unnecessary_to_owned），改 `std::slice::from_ref`。断言未动，连跑 30 次 5 passed | 子计划 3 Task 28 Step 6 的测试块 |
| E-29 | Task 28 Step 9 预期 `5 passed`：过滤词 `client` 还命中 `daemon::paths::tests::clients_try_the_user_socket_before_the_system_one`，实际 `6 passed`（客户端 5 个加 paths 1 个） | 子计划 3 Task 28 Step 9 |
| E-30 | Task 29 夹具 `testsupport.rs` 两处编译不过：`BufReader<TcpStream>` 没实现 `Write`（E0277），请求改成直接写到流上、再用 `BufReader` 读；tokio 1.54.2 不收阻塞模式的套接字（`from_std` 报错并提示 `tokio_allow_from_blocking_fd`），`bind` 之后先 `set_nonblocking(true)` | 子计划 3 Task 29 Step 1 的 testsupport 块 |
| E-31 | Task 29 Step 1 测试块 `use resguard_core::store::{EventRow, HistoryPoint}` 的 `EventRow` 没用到（unused_imports），去掉 | 子计划 3 Task 29 Step 1 的测试块 |
| E-32 | **动了断言字面量，请复核。** Task 29 `status_returns_the_whole_state` 的断言与夹具自相矛盾：夹具 `mem_used: 2 << 30`（`mem_total` 8 − `mem_available` 6，按 `Snapshot` 的定义自洽），断言却写 `1 << 30`，必红。改断言为 `2u64 << 30`，夹具不动 | 子计划 3 Task 29 Step 1 的测试块 |
| E-33 | Task 30 实现块 `use resguard_core::load::{LoadCommand, LoadEvent, LoadManager}`：`load` 模块层没有再导出这三个类型（E0432），真实路径是 `resguard_core::load::manager` | 子计划 3 Task 30 Step 3 的实现块 |
| E-34 | Task 30 实现块 `zone: self.zone.map_or("warmup", cpu::Zone::label)`：`ControlView.zone` 是 `String`，`Zone::label` 返回 `&'static str`（E0308）。改成 `.map_or(…).into()`，与同函数里 `phase: mem.phase.label().into()` 一个写法 | 子计划 3 Task 30 Step 3 的实现块 |
| E-35 | Task 30 实现块 `new` 末尾 `(core, std::mem::take(&mut core.log))`：元组从左到右求值，`core` 先被移走，再借 `core.log`（E0382）。改成先 `let events = std::mem::take(&mut core.log);` 再 `(core, events)` | 子计划 3 Task 30 Step 3 的实现块 |
| E-36 | Task 30 测试 `a_broken_store_degrades_instead_of_failing_and_the_loop_keeps_running` 的夹具「父目录不存在：库打不开」与子计划 2 的 `Store::open` 不符——它的契约是「父目录不存在时一并建出」（`create_dir_all`），库照样打开，实测事件只有 `["info"]`。改成子计划 2 自己的测试用的办法：在父目录的位置放一个普通文件。四条断言未动。Task 31 的 `cleanup_on_a_degraded_store_is_unavailable` 用同一份夹具，同改 | 子计划 3 Task 30 Step 1 的测试块；Task 31 Step 1 的测试块 |
| E-37 | Task 30 测试 `a_good_sample_drives_the_load_and_lands_in_the_store`：`Store::history` 的区间是半开的 `[from, to)`（`plan.rs` 文档、`HistoryPlan`、SQL 的 `ts < ?2` 三处一致；规格与架构说明没有另行规定上界），而测试让查询时刻等于采样时间戳，最新的点落在窗口外，实测得到 `[]`。两次 `history(None, None, …)` 的查询时刻改成采样后 1 毫秒。顺带说明：按计划原文，「落盘前为空」那条断言在这个边界下是空过的（提前落盘也过）；改后两条断言才都有效。断言本身未动 | 子计划 3 Task 30 Step 1 的测试块 |
| E-38 | Task 31 Step 4 的 `cargo test -p resguard daemon timefmt` 不合法：`cargo test` 只收一个位置过滤词。改成 `cargo test -p resguard -- daemon timefmt`（Step 2 同） | 子计划 3 Task 31 Step 2 与 Step 4 |
| E-39 | Task 31 Step 3 实现块的 `resguard_api::proto::{…}` 导入清单漏了 `MemoryView`（`status()` 在用，E0432），补上 | 子计划 3 Task 31 Step 3 的实现块 |
| E-40 | Task 31 Step 2 测试块两处调不通：`shared.set_http(&patch, now_ms)`——`Backend::set_http` 只有一个参数；`Backend::status(&shared)`——`shared` 是 `Arc<DaemonShared>`，按路径调 trait 方法推不出 impl（E0277）。两处都改成方法调用 `shared.set_http(&patch)` 与 `shared.status()`。断言未动 | 子计划 3 Task 31 Step 2 的测试块 |
| E-41 | **动了断言的预期值（并补了消息断言），请复核。** Task 31 Step 1 三个测试的预期事件序列漏了控制回路自己发的 `control` 事件，实测必红：`a_change_that_cannot_be_written_*` 改成 `["error", "control", "control"]` 并断言 `events[2]` 含「CPU worker 数 0 → 1」；`a_later_change_*` 改成 `["info", "control", "control"]` 并断言 `events[2]` 含「1 → 2」；`a_reload_takes_effect_*` 改成 `["info", "control"]` 并断言 `events[1]` 含「1 → 2」 | 子计划 3 Task 31 Step 1 的测试块 |
| E-42 | Task 31 `timefmt.rs`：`libc::time_t` 在 musl 目标上是 deprecated（libc 0.2.191），musl 的 `-D warnings` 下编译不过。改成 `as _`（目标类型由 `localtime_r` 的参数推出），两个 musl 目标连测试一起编译通过 | 子计划 3 Task 31 Step 3 的实现块 |
| E-43 | 只动测试。Task 30 测试 `a_crashing_worker_storm_slows_the_loop_and_is_reported_once` 偶发失败（「暂停结束后 D 继续上调：64」，本机 1/15 到 1/40）。原因在铺垫：每拍读数都低于目标，等 4 次崩溃退出被回收时 D 一直在涨、增益又在衰减，约 28 拍就顶到 `max_workers = 64`；进程生灭偶尔一卡（实测一次拖到第 31 拍、同时活着 64 个 worker），D 先到上限，之后「继续上调」验不出。修复只改铺垫：crash 开关写在第一拍之前，第一拍给一个低于目标的读数（D = 0.8，拉起的 worker 一启动就退），之后读数落在目标带里，D 停在 0.8；不再需要放宽 `max_workers`，改回默认配置；清掉 crash 后补 150 拍低于目标的读数。8 条断言逐字未动，生产代码不动。验证：临时闸门把停顿做成必现（crash 的 worker 等 30 拍后放行），旧铺垫 3/3 以同样的消息失败、新铺垫 3/3 通过；之后单独跑 40 次、28 个忙循环压着再跑 20 次，全过 | 子计划 3 Task 30 Step 1 的测试块 |
| E-44 | 只动测试。Task 26 测试 `the_lock_is_exclusive_per_directory_and_freed_on_drop` 与 `a_live_listener_that_does_not_hold_the_lock_blocks_startup_and_keeps_its_socket` 在并行测试下偶发失败（`AlreadyRunning`，本机约 3/25 到 7/30）。根因实测确认（单独的探针程序 5/5）：同一测试进程里别的线程的 `spawn` 正处在 fork 与 exec 之间时，子进程继承着刚丢弃的锁文件或监听套接字，到 exec 才关，这段时间里 flock 仍被占、socket 仍连得上；Task 30 起库的单测会 fork 子进程，才暴露出来。生产不受影响（Task 33 的 `start()` 先拿锁、再建 `DaemonCore`，那时没有子进程）。修复加有界重试的 `acquire_once_released`（最多 3 秒、每 5 毫秒一次，只对 `AlreadyRunning` 重试），用在两处「释放之后可以再拿」的断言上，断言消息不变。验证：临时测试把窗口做成必现（另一线程 spawn 的 `pre_exec` 里睡 400 毫秒），修前 3/3 失败、修后 3/3 通过（等了约 300 毫秒）；同一套并行压力下修前 72 次运行 7 次失败，修后 264 次 0 失败 | 子计划 3 Task 26 Step 1 的测试块 |
| E-45 | Task 32 Step 1 测试块 `use resguard_api::{api_router, http1}`：`api_router` 定义在 `router` 模块里，crate 根没有再导出（E0432）。改成 `use resguard_api::{http1, router::api_router}`。Task 33 的实现块同一句，同改 | 子计划 3 Task 32 Step 1 的测试块；Task 33 Step 3 的实现块 |
| E-46 | **生产代码，请重点复核。** 计划 `bind_raw` 的顺序是「建 socket → close-on-exec → 改权限 → `bind` → `listen`」，macOS 上走不通：对 socket 描述符调 `fchmod` 一律 EINVAL，绑定前后都一样（单独的 C 探针程序实测，macOS 27.2.1），`serve_unix` 必然返回 Invalid argument，daemon 起不来；按计划顺序绑定建出的文件是 755。改成「建 socket → close-on-exec → `bind` → 按路径 `chmod 0600` → `listen`」。保证不变：监听之前 `connect` 是 ECONNREFUSED（实测），权限收紧之后才开始监听；`SOCKET_MODE` 相应从 `libc::mode_t` 改为 `u32`。连带：绑定成功之后再出错要删掉绑定建出的 socket 文件，绑定没成功则不动那个位置上的文件——这一条计划里没有对应测试，新增 `a_path_already_taken_by_another_file_is_left_alone` 守着（先写成无条件删除，看它失败，再补上条件） | 子计划 3 Task 32 Step 1 的测试块与 Step 3 的实现块 |
| E-47 | Task 32 的 Files 清单漏了两处：`serve.rs` 直接用 `axum::Router` 与 `axum::serve`，而 `resguard` 这个 crate 的依赖里没有 `axum`（只有 `resguard-api` 有，也没有再导出）。`crates/resguard/Cargo.toml` 加 `axum = { workspace = true }`（与 `resguard-api` 同版本 0.8.9，锁文件只多一行）；Step 5 的 `git add` 连 `Cargo.toml`、`Cargo.lock` 一并加（同 E-21） | 子计划 3 Task 32 的 Files 与 Step 5 |
| E-48 | Task 32 Step 1 测试块两处 `api_router(Arc::clone(&shared))`（E0308）：`api_router` 要 `Arc<dyn Backend>`，`Arc::clone` 的返回类型先被期望类型定住，推不回去。改成方法调用 `api_router(shared.clone())` 与 `api_router(harness.shared.clone())`，得到的 `Arc<DaemonShared>` 在实参处加宽。断言未动 | 子计划 3 Task 32 Step 1 的测试块 |
| E-49 | Task 33 `launch.rs` 导入 `use resguard_core::{collector, config, paths, time::now_ms}`：`resguard_core` 没有 `paths` 模块（E0432），它是本 crate 的 `daemon::paths`，从 `super` 导入 | 子计划 3 Task 33 Step 3 的实现块 |
| E-50 | Task 33 Step 1(2) 让 `daemon/mod.rs` 追加 `pub mod config_file;`、`pub mod launch;`，`lib.rs` 追加 `pub mod cli;`，而 `launch.rs`、`cli.rs` 要到 Step 3 才建：照做的话整个 crate 以 E0583 编译不过，Step 2 预期的 `cannot find function resolve` 根本到不了。两行声明挪到 Step 3 建文件时再加（`config_file.rs` 在 Step 1 建，它的声明照计划） | 子计划 3 Task 33 Step 1 与 Step 3 |
| E-51 | Task 33 脚手架 `tests/support/mod.rs`：`child: Child` 加 `poll(&self)` 调 `self.child.try_wait()`，E0596（要 `&mut`）；把 `poll` 改成 `&mut self` 又与「借走 `&self` 的探测闭包」冲突（E0502），`wait_for` 也跟着要 `&mut`，Task 34 的测试全是 `daemon.wait_for(...)`。字段改成 `RefCell<Child>`，计划的方法签名一个没动 | 子计划 3 Task 33 Step 1 的脚手架块 |
| E-52 | Task 33 `config_file.rs` 的 `resolve`：`config::parse(&text).map(…).map_err(…)` 两个闭包都移动 `path`（E0382）。改成 `match`，三种结果与计划一致 | 子计划 3 Task 33 Step 3 的实现块 |
| E-53 | Task 33 计划自己的实现与测试打架：`user_config` 写的是 `match &env.xdg_config_home { Some(dir) => … }`，而计划的测试 `xdg_config_home_beats_home_and_home_beats_the_system_file` 末段要求「`$XDG_CONFIG_HOME` 设了但是空的按没设处理」。照计划实现跑，5 个里这 1 个必红（实测：落到系统级文件）。`user_config` 加上空值判断。生产行为不变：`Env::from_env` 本来就把空值滤掉了，受影响的只有手工构造的 `Env` | 子计划 3 Task 33 Step 3 的实现块 |
| E-54 | Task 33 `launch.rs` 的 `let backend: Arc<dyn Backend> = Arc::clone(shared);` 同 E-48（E0308）：`Arc::clone` 的类型参数先被定成 `DaemonShared`，带类型标注的 `let` 处也不加宽。改成 `shared.clone()`。Task 34 的实现块里同一句，同改 | 子计划 3 Task 33 与 Task 34 的实现块 |
| E-55 | Task 33 `launch.rs` 的 `is_root`：函数尾表达式写成 `unsafe { libc::geteuid() } == 0` 解析不过（E0308：块被当成语句，后面落单）。改成 `let euid = unsafe { libc::geteuid() }; euid == 0` | 子计划 3 Task 33 Step 3 的实现块 |
| E-56 | Task 33 脚手架 `Client::connect_any(&[self.socket.clone()])`：clippy「多余的 clone」（`-D warnings` 报错），同 E-28，改成 `std::slice::from_ref(&self.socket)` | 子计划 3 Task 33 Step 1 的脚手架块 |
| E-57 | Task 34 `launch.rs` 的 `config::WATCH_DEBOUNCE_MS`：常量定义在 `config::reload` 里（子计划 1 的 `reload.rs`），`config` 模块根没有再导出（E0432）。改成 `config::reload::WATCH_DEBOUNCE_MS` | 子计划 3 Task 34 Step 3 的实现块 |
| E-58 | Task 34 测试 `a_change_seen_by_both_*` 与 `an_edited_file_*` 的 `let mut daemon`：两个测试只调 `&self` 的方法，unused_mut（`-D warnings` 报错），去掉 `mut`。`a_rejected_reload_*` 调 `signal(&mut self)`，保留 | 子计划 3 Task 34 Step 1 的测试块 |
| E-59 | O-1（用户裁定后已修，提交 466df02）：Task 34 的 `write_config` 整份覆写会把脚手架统一给出的 `[store] path`、`[api] http_enabled = false` 与 `[memory] enabled` 一起冲掉——热重载测试覆写并重载之后，守护进程以默认值重新打开 HTTP（127.0.0.1:7788）并重新开启内存维持，与脚手架「HTTP 关着、不占默认端口」的承诺相抵（实测：7788 上采样到 9 次应答、`memory.enabled=True`）。改为打补丁式合并（补丁里的表按键合并进现有文件，键没提到的保留；补丁不是合法 TOML 时按原文写入；`via_rename` 路径不变），夹具 `config_with_target` 补上 `[memory] enabled = false`，新增测试 `a_reload_only_changes_the_parts_the_test_wrote`（重载后 HTTP 与内存维持仍是关着的） | 子计划 3 Task 34 Step 1（`write_config` 与测试块） |
| E-60 | O-2（用户裁定后已修，提交 8a7c8c6）：Task 33 脚手架 `poll` 只在 10 秒超时的断言里看一眼子进程状态，守护进程在等待期间退出（配置非法、崩溃、被杀）要空等满 10 秒才失败，失败原因还混在超时信息里。改为每轮探测先查 `try_wait`，退出就立即带着退出状态与 stderr 失败；超时兜底不变。新增测试 `a_daemon_that_dies_while_waiting_fails_immediately_with_reason`（SIGKILL 后 5 秒内失败并说明进程已退出） | 子计划 3 Task 33 Step 1 的脚手架块 |
| E-61 | O-3（用户裁定：暂缓）：Task 33 的 `warn_foreign_instances` 只看 `/run` 与 `/run/user/*`，本机（macOS、非 root、`/run` 不存在）触发不了，`launch.rs` 里告警那一行没有被任何集成测试或冒烟实际执行过；`paths` 的单测覆盖了判定本身。真机路径的覆盖暂缓到子计划 5 的 Linux 容器 e2e | 子计划 3 Task 33 Step 3 的实现块 |
| E-62 | Task 35 Step 2/4 的 `cargo test -p resguard fmt commands`：cargo test 只收一个过滤词（同 E-38），改 `cargo test -p resguard -- fmt commands` | 子计划 4 Task 35 Step 2/4 的 Run 行 |
| E-63 | Task 35 `commands/text.rs` 顶层导入 `ControlView`/`MemoryView` 只在测试夹具用，非测试构建报 unused（clippy `-D warnings` 拒收）：顶层去掉这两个，测试模块内自行导入（修复提交 aee744f） | 子计划 4 Task 35 Step 3 的实现块 |
| E-64 | Task 35 `for args in [["status"], …]`：三个数组字面量长度不一，推不出统一的 `[&[&str]]`（E0277）。改 `let attempts: [&[&str]; 3]`，断言不动 | 子计划 4 Task 35 Step 1 的测试块 |
| E-65 | Task 35 `commands/mod.rs` 的 `use resguard::client::…`：库内模块（E0433），改 `use crate::client::…` | 子计划 4 Task 35 Step 8 的实现块 |
| E-66 | Task 35 `switch_http` 末行 `Ok((view, view.enabled && followed))`：元组从左到右求值 E0382（同 E-35），先绑局部变量再返回 | 子计划 4 Task 35 Step 8 的实现块 |
| E-67 | Task 35 脚手架 `http_request` 把 `write_request` 写到 `BufReader` 上（非 `Write`，同 E-30）：先写 `TcpStream` 再包 `BufReader` 读 | 子计划 4 Task 35 Step 6 的脚手架块 |
| E-68 | Task 35 launch 结构体字面量 `child,`：E-51 之后字段是 `RefCell<Child>`，要 `child: RefCell::new(child)` | 子计划 4 Task 35 Step 6 的脚手架块 |
| E-69 | Task 36 `tui/model.rs` 的 `use resguard::client::ClientError`：库内模块（E0433），改 `crate::client` | 子计划 4 Task 36 Step 3 的实现块 |
| E-70 | Task 36 测试 `Window::ALL.map(Window::from_key)`：`from_key` 收 `u8`，类型对不上——改 `[1_u8, 2, 3, 4, 5].map(Window::from_key)`，断言不动 | 子计划 4 Task 36 Step 1 的测试块 |
| E-71 | Task 36 测试对 `bool` 用 `assert_eq!(…, true)`：撞 clippy 的 `bool_assert_comparison`（`-D warnings` 拒收），改 `assert!(…)` | 子计划 4 Task 36 Step 1 的测试块 |
| E-72 | Task 37 `Marker` 在 `ratatui::symbols` 里，不在 `widgets` | 子计划 4 Task 37 Step 3 的实现块 |
| E-73 | Task 37 `Terminal::into_backend()` 不存在：改 `terminal.backend().buffer().clone()` | 子计划 4 Task 37 Step 1 的测试块 |
| E-74 | Task 37 逐行助手改名 `render_lines`，按符号宽度跳过宽字符的续格（CJK 占两格、续格是空白，逐格拼会把中文切碎） | 子计划 4 Task 37 Step 1 的测试块 |
| E-75 | Task 37 测试夹具用到 `ControlView`/`EventDto`/`MemoryView`，计划没给导入：测试模块内自行导入 | 子计划 4 Task 37 Step 1 的测试块 |
| E-76 | Task 37 `event_lines` 的 `collect()` 无类型标注（E0282）：标 `Vec<Line<'static>>` | 子计划 4 Task 37 Step 3 的实现块 |
| E-77 | Task 37 `Buffer::get(x, y)` 已弃用：用 `&buffer[(x, y)]`；`unicode-width = "0.2"` 加为 `resguard` 的 dev-dependencies（ratatui 的传递依赖里本来就有） | 子计划 4 Task 37 Step 1 的测试块与 Cargo.toml |
| E-78 | Task 38 `tui/run.rs` 的 `use resguard::client::…`：库内模块（E0433），改 `crate::client` | 子计划 4 Task 38 Step 3 的实现块 |
| E-79 | Task 38 Step 2/4 的 `cargo test -p resguard tui::console tui::run`：只收一个过滤词（同 E-38），改 `cargo test -p resguard tui::` | 子计划 4 Task 38 Step 2/4 的 Run 行 |
| E-80 | Task 38 测试 `wait(10_500)` 期望写成了 500 毫秒，与同函数末行自证的「最多等 250 毫秒」矛盾：改 250（`LONGEST_WAIT_MS` 上限） | 子计划 4 Task 38 Step 1 的测试块 |
| E-81 | Task 38 三处历史查询期望值错位：`1699991000000`→`1699999100000`、`1699997000100`→`1699999100100`、`from=14000`→`from=-885000`（窗口起点少一位数字、100 毫秒错位、当前时间倒推 15 分钟再回放 15 秒） | 子计划 4 Task 38 Step 1 的测试块 |
| E-82 | Task 38 `TermConsole::draw`：`Terminal::draw` 返回 `io::Result<CompletedFrame>`，要 `?; Ok(())` 才对得上 `Console::draw` 的签名 | 子计划 4 Task 38 Step 3 的实现块 |
| E-83 | Task 38 `refresh_status`：`load` 的 `?` 要求返回 `Result<(), ClientError>`——出错既记提示（`show_failure`）又传回错误；周期刷新那一路用 `let _ =` | 子计划 4 Task 38 Step 3 的实现块 |
| E-84 | Task 38 `FakeDaemon.control` 的脚本要被请求消耗，`front().cloned()` 不消耗（第二次按键还是旧应答）又要求 `ClientError: Clone`：字段与两处构造包 `RefCell`，方法里 `borrow_mut().pop_front()` | 子计划 4 Task 38 Step 1 的测试块 |
| E-85 | Task 38 `play` 返回 `Session<'_>`：匿名生命周期进不了返回位置（E0106），显式写 `<'a>` | 子计划 4 Task 38 Step 1 的测试块 |
| E-86 | Task 38 `console.rs` 顶层导入 `KeyEvent` 只在测试用（非测试构建 unused）：移进测试模块；计划的 `console.rs` 没带测试，实现按 TDD 补 `key_of` 的两个测试 | 子计划 4 Task 38 Step 3 的实现块 |
| E-87 | Task 38 `tui/mod.rs`：模块与入口函数同名，`main.rs` 的 `tui::run(...)` 缺 `pub use run::run;` 会解析到模块名上（E0423） | 子计划 4 Task 38 Step 1 的 mod.rs 说明 |
| E-88 | Task 43 `api_router` 定义在 `router` 模块、未在 crate 根重导出：`use crate::{api_router, …}` 编不过，改 `use crate::router::api_router;` | 子计划 4 Task 43 Step 3 的实现块 |
| E-89 | Task 43 axum 0.8 的 `{*path}` 通配捕获不带前导斜杠（如 `app.mjs`），而 `asset_path` 收带斜杠的 URL 路径：处理器里补 `format!("/{path}")` | 子计划 4 Task 43 Step 3 的实现块 |
| E-90 | Task 43 `launch.rs` 的 `let backend: Arc<dyn Backend> = Arc::clone(shared)`：泛型推断处不做 unsize 强转（E0308），保留 `shared.clone()` | 子计划 4 Task 43 Step 8 的实现块 |
| E-91 | Task 43 测试助手 `quoted_paths` 只按引号劈开会把模块里带双引号的正则（`csv.mjs` 的 CSV 转义 `/"/g`）劈成 `/g, '` 这样的碎片去请求：加「普通路径字符」过滤，断言语义不动 | 子计划 4 Task 43 Step 6 的测试块 |
| E-92 | 子计划 1 `a_missing_process_counts_as_zero` 的 120 ms 固定间隔构成并行偶发（E-13 家族实证）：本机实测整机滴答在安静时段约 1 Hz 成批推进、读数可冻结约 1 s，120 ms 窗口约 2/3 概率零增量回 Warmup。改轮询等待滴答相对第一拍基准真实变化（2 ms 间隔、5 s 上限兜底，超时仍按原断言判定），测试语义与断言不变 | 子计划 1 Task 6 的 `a_missing_process_counts_as_zero` 测试块 |
| E-93 | 子计划 5 Task 45 Step 8 的 `use support::Daemon;` 在嵌套的 `mod linux` 里编不过（E0432）：uniform path 不从嵌套模块解析 crate 根模块名，需 `use crate::support::Daemon;` | 子计划 5 Task 45 Step 8 的实现块 |
| E-94 | 子计划 5 Task 49 Step 4 预期 `--daemon` 恰好三处命中，实际四处：任务自己的三处修订（§6 第一条、§11 决策行、文首状态行）之外，架构说明 §5 的替换句也含「不设 `--daemon` 开关」（README 零处）；四处都是新写的「去掉／不设」措辞 | 子计划 5 Task 49 Step 4 |
| E-95 | 子计划 5 Task 46 的试跑测试用裸断言 `[ ! -e dist ]` 表达「试跑不留痕迹」：真跑过构建之后 `dist/` 本来就在，这条断言必然为假，而且在 `set -e` 下静默退出、没有任何输出（全新 checkout 的 CI 不会撞上，本机先真跑再复验必挂）。改为与 `dist/` 预先存在兼容的不变量：试跑前记下它的存在性与内容指纹（条目清单加每个文件的校验和与大小），试跑后断言原本没有的仍没有、原本有的内容不变；每条失败路径都打印原因 | 子计划 5 Task 46 Step 1 的测试块 |
| E-96 | 子计划 4 Task 40 Step 3 的 `cp` 原样保留发布包文件名（`uPlot.iife.min.js`、`uPlot.min.css`，大写 P），与本任务 Create 清单及排错注记写明的小写名相悖；macOS 大小写不敏感的文件系统掩盖了不一致，Linux（产品主平台）上 GET /vendor/uplot.iife.min.js 404，页面取不到图表库与样式（CI test 与 coverage 同因）。实现 `git mv` 两个文件为小写（内容与 sha256 不变），并在 resguard-api 补回归测试：页面引到的每个站内路径都要在嵌入资源的精确键名里逐字符命中 | 子计划 4 Task 40 Step 3 的复制命令块 |
| E-97 | 子计划 5 Task 47 的 `mlugg/setup-zig@v1` 没钉版本：默认解析到开发快照（master），镜像逐个 404／503 后 zig 装不上，build 作业红（CI run 49783856577）。钉 `version: 0.17.1`——与本机开发同一版本，cargo-zigbuild 0.25.0 + zig 0.17.1 在每个提交的 musl 交叉编译里实测可用；上游 latest cargo-zigbuild 也是 0.25.0，与本机一致 | 子计划 5 Task 47 的 workflow 步骤块 |
| E-98 | 子计划 5 Task 47 的 `mlugg/setup-zig@v1` 本身取不到 0.17.1（E-97 只钉了版本，不够）：它的 v1 不查 index.json，按旧规则 `zig-<os>-<arch>-<版本>` 自己拼文件名（`common.js` 的 `getTarballName`），官方兜底源又是 ziglang.org/builds；0.17.x 的发行包叫 `zig-<arch>-<os>-<版本>`、放在 /download/<版本>/ 下，所以镜像与官方源一律 404。把 `mirror` 指向官方目录也不行，拼出来的仍是旧文件名。改为不用该 action：新增 `scripts/ci-install-zig.sh`，从官方 index.json 取发行包地址与 sha256，校验后解包进 GITHUB_PATH | 子计划 5 Task 47 的 workflow 步骤块 |
| E-99 | 子计划 5 Task 44 人工检查第 6 项预期 stop 后「/run/resguard.lock 都不在了」：与产品不符——M3 的 flock 锁文件有意保留（lock.rs 里没有 unlink，模块测试断言锁文件存在；锁文件被删会引出另一进程新建同名文件再加锁的单实例竞态）。在真装 systemd 的 arm64 Linux 容器实测：`systemctl stop` 11 ms 完成，/run/resguard.sock 已消失，锁文件保留（0 字节、0600），此后重启不受影响。该项应只查 socket 不在、服务停止 | 子计划 5 Task 44 的人工检查清单第 6 项 |
| E-100 | 子计划 5 Task 44 人工检查第 7 项的字面流程在全新安装（没有配置文件、HTTP 默认开）下走不到写回：`resguard http on` 是无变化操作，不写文件，/etc/resguard/config.toml 不会出现。同环境实测：`resguard http off` 触发写回并创建该文件（http_enabled = false），再 `http on` 原地改回 true，`systemctl restart` 后保留、journal 无写回失败。该项应先关再开（或先装一份 http_enabled = false 的配置）再验写回 | 子计划 5 Task 44 的人工检查清单第 7 项 |
| E-101 | 子计划 4 Task 43 人工检查第 8 项「目标到 1 或 99 时对应的那一头按不动」漏了前提：配置校验要求 `deadband < min(target_cpu, 100 − target_cpu)`，而运行时修改（`PUT /api/control` 与网页、TUI 的 `−` `+`）只能改 target_cpu、改不了 deadband，所以默认死区 5 下目标到不了 1 或 99——可达范围是 6–94，`PUT` 95 与 5 回 400（`control.deadband：必须小于 min(target_cpu, 100 − target_cpu)，实际 5`）。实测：默认死区下目标在 94 时网页的 `+` 不灰，点下去提示行报「控制请求失败：…」；把配置文件的 deadband 调到 0.5 之后 1 与 99 都可达，端点上对应的按钮置灰、再点无变化，读数卡跟着变。做这一项要先把 deadband 配到小于 1 | 子计划 4 Task 43 的人工检查清单第 8 项 |
