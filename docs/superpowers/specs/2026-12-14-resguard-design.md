# ResGuard 设计规格

- 日期：2026-12-14
- 状态：已批准基线（2026-12-15：用户批准经 H1、H2、M1、M3 定案修订后的基线；同日第二轮定案 1b——可选 cgroup 硬上限推迟到 Phase 2——已落入本文；审查 L5（去掉 `--daemon`）已按定案记录落入 §6 与 §11。定案原文与落实位置见[设计定案记录](../../reviews/2026-12-15-design-decisions.md)。2026-12-16 计划评审的三项定案——运行时修改写回配置文件、底线恢复后重填前指数退避、`max_workers` 默认跟随可见核数——已落入本文 §4.1、§5.2、§6、§11，设计与取舍见[实现计划](../plans/2026-12-15-resguard-implementation.md) §4、§5。批准基线不构成实现授权，进入 writing-plans 需另行授权。此前的「已确认，待实现」为文档自述，不构成用户批准，依据见[设计审查摘要](../../reviews/2026-12-15-design-review.md)）
- 关联：[架构说明](../../architecture.md)、[README](../../../README.md)、[文档导航](../../README.md)、[技术路线图](../../roadmap.md)、[设计审查摘要](../../reviews/2026-12-15-design-review.md)、[设计定案记录](../../reviews/2026-12-15-design-decisions.md)

## 1. 目标与背景

ResGuard（资源守望）是一个轻量守护进程，把服务器的 CPU 和内存利用率维持在用户设定的水平线上下。核心用途是让机器保持忙碌，避免因长期空闲被云厂商回收、降配或标记为闲置；同时保持低占用、无外部依赖、装完即忘。

### 1.1 需求来源

| 需求 | 结论 |
|---|---|
| 主进程 | 守护进程，低占用，Rust 实现 |
| 监视 | CPU（整机 + 每核）、内存、swap、loadavg |
| 面板 | TUI + 网页，均为客户端，可分别开关；HTTP 服务本身也可开关 |
| 趋势图 | 一段时间内的利用率趋势与走向，叠加目标线与 ResGuard 自身贡献 |
| 利用率维持 | 低于目标时拉起子进程补足；高于目标时只结束自己的子进程，外部进程不处理 |
| 平台 | Linux 优先（部署目标），macOS 仅作开发环境 |
| 数据 | 本期直接 SQLite，1 秒采样，默认保留 7 天，保留期可配置，带清理功能 |

### 1.2 非目标

- 不限制、不暂停、不杀死 ResGuard 以外的任何进程。
- 本期不提供远程访问与鉴权，HTTP 只绑回环地址。
- 本期不做磁盘 IO 与网络流量维度。
- 本期不在容器内自动识别 cgroup 配额。

### 1.3 技术栈决策

选择 **Rust**，而非 Go 或 C/Zig：

- 守护进程 RSS 约 3–5 MB，二进制约 4–6 MB（bundled SQLite），在"低占用"目标下最优。
- 代价：本机需安装 Rust 工具链，macOS → Linux 交叉编译需 `cargo-zigbuild`。可接受。
- 否决 Go：RSS 约 10–20 MB，虽开发部署路径更短，但在用户明确偏好 Rust 的情况下不采用。
- 否决 C/Zig：生态薄，长期运行守护进程的内存安全风险最高。

## 2. 总体架构

单二进制多子命令，守护进程是一切的中心。模块划分、数据流、进程模型见 [架构说明](../../architecture.md) 第 1、2、5 节。

三个原则：

1. 守护进程集中：采集、控制、存储、API 同进程，模块间用明确类型传递数据。
2. 面板是观察者：TUI 和网页只是客户端，关掉不影响守护。
3. OS 相关代码隔离在 `collector` 与 `load` 内，Controller 与 Store 不感知平台。

### 2.1 命名

- 产品名：**ResGuard**（资源守望）
- 仓库名：`resguard`
- 二进制：`resguard`，子命令 `daemon` / `tui` / `status` / `http` / `cleanup` / `worker`

## 3. 采集与数据模型

### 3.1 Snapshot

每秒一条，字段定义见架构说明第 3 节。`mem_used = mem_total − MemAvailable`，与 `free(1)` 的 used 口径略有差异（排除 page cache），保证目标与图上数字一致。

### 3.2 采集实现

- Linux：`/proc/stat` 两点差分算百分比，`/proc/meminfo`，`/proc/loadavg`，自有 worker、holder 读 `/proc/<pid>/stat`。
- macOS（开发用）：CPU ticks 走 Mach `host_statistics(HOST_CPU_LOAD_INFO)` 直接 FFI（mach2 0.8 未导出该常量与结构，本机也没有 `kern.cp_time`）；内存走 mach2 的 `host_statistics64(HOST_VM_INFO64)`，`mem_available` = free + inactive + speculative；worker、holder 用 `proc_pid_rusage`。
- 采样失败不 panic：记 warning，跳过该点；连续 10 次失败判异常并暂停控制回路增减。

### 3.3 存储

- SQLite，WAL 模式，`synchronous = NORMAL`，每 5 秒一个批量事务。
- 原始表 `samples` 保留最近 15 分钟；每 60 秒把已完成的分钟聚合到 `samples_1m`（min/avg/max），超过 15 分钟的原始行由同一任务删除。
- 查询路由：区间 ≤ 10 分钟读原始表，否则读聚合表；跨边界查询由 store 层拼接两表。
- 保留期默认 **7 天**（可配置），每日清理，`incremental_vacuum`。
- events 表记录启停、worker 增减、错误、配置变更。

## 4. 控制回路

完整描述见架构说明第 4 节。要点：

### 4.1 CPU

- 目标：整机 CPU 利用率（含 user + system + nice），非每核。
- 控制律：死区 + 比例步进，步进对象是 CPU 占空比总预算 `D`（单位：满负荷 worker 当量，`0 ≤ D ≤ max_workers`）。低于 `target − deadband` 时 `D += (target − cpu) / worker_gain`；高于 `target + deadband` 连续 2 tick 后 `D -= (cpu − target) / worker_gain`；死区内不动。
- 执行：按 `N = ceil(D)` 个运行 worker，每个 worker 分得 `D / N` 的占空比，按线程 CPU 时间计预算、未用结转；`D` 跨过整数时才 spawn / kill worker（2026-12-15 定案 H1：方案 A，预算制占空比）。
- `worker_gain` 在线估计：`EMA(load_worker / D)`，半衰期 10 tick；初值 `100 / ncpu`，`D = 0` 时沿用上次估计。
- `max_workers` 默认跟随可见核数（写成 0 就是这个意思），可显式配置一个更小的上限；它同时是 `D` 的上限。2026-12-16 计划评审定案：放弃原先的保守上限 `min(ncpu, 4)`。理由：4 个 worker 各跑满一个核，整机最多只有 4 ÷ 核数——13 核的机器上只有 30.8%，14 核起就够不着默认的 30% 目标，控制环会一直停在饱和上；核数不超过 4 的机器上两种取法结果相同。
- 饱和时维持上限并显示"饱和"，属正常状态。

### 4.2 内存

- 执行器：单个 holder 进程，64 MB 块匿名内存，不 `mlock`，`oom_score_adj = 1000`。holder 每个 tick 读自身 RSS，缺页才补，不再每秒整块 touch；其 CPU 单独计入 `load_holder`，与 `load_worker` 分开统计（2026-12-15 定案 H2）。
- 控制律：`held += clamp(target − (mem_used − held), −128 MB, +64 MB)`。
- 安全底线：`MemAvailable < 12%` 全释放；回升到 15% 后速率减半重填。底线优先于目标。
- holder 重建：holder 被 OOM 杀或异常退出后 `held` 清零。处于底线以下、或全释放后尚未回升到 15% 时不重建；回到 15% 之后才重建并按减半速率重填。不处于底线状态时下一 tick 重建，按控制律重填（2026-12-15 定案 M1）。

### 4.3 可选硬上限

`max_cpu_share > 0` 时为 worker 组创建 cgroup v2 子组并设置 `cpu.max` 的做法，整体推迟到 Phase 2（2026-12-15 定案 1b）：cgroup 路径部署脆弱、非特权容器内只读测不到（审查摘要 §5.1），Phase 1 不依赖特权。Phase 1 的 worker 只有默认 `nice 10`，配置中的 `max_cpu_share` 被忽略。

## 5. 接口与面板

### 5.1 传输

- Unix socket 常驻：`$XDG_RUNTIME_DIR/resguard.sock`，回退 `/run/resguard.sock`。TUI 与 CLI 走此通道。
- 单实例保护：启动时先在 socket 所在的运行时目录加 `flock`，拿到锁之后才创建或清理 socket；拿不到锁说明该目录已有实例在运行，放弃启动并报错。系统实例与用户实例可能各在自己的运行时目录并行运行，Phase 1 只探测并告警，不拒绝启动（2026-12-15 定案 M3）。`$XDG_RUNTIME_DIR` 已设置时，daemon 自动创建运行时目录的末级（权限 0700，失败拒绝启动）；回退 `/run` 永不创建（2026-12-17 增量）。
- HTTP 可开关，仅绑 `127.0.0.1`，仅服务浏览器。配置 `0.0.0.0` 直接拒绝启动。
- 两者共用同一套路由与 JSON 逻辑。

### 5.2 API

| 方法 | 路径 | 作用 |
|---|---|---|
| GET | `/api/status` | 快照 + 控制状态 + worker 数 + HTTP 开关状态 |
| GET | `/api/history?from=&to=` | 历史点 |
| GET | `/api/events?limit=` | 最近事件 |
| PUT | `/api/control` | 启停、改目标 |
| PUT | `/api/http` | 开关 HTTP |
| PUT | `/api/memory` | 开关与内存目标 `{"enabled":true}`、`{"target_percent":45}` |
| POST | `/api/cleanup` | 手动清理 |
| GET | `/` | 内嵌网页 |

`PUT /api/control`、`PUT /api/http` 与 `PUT /api/memory` 的运行时修改**写回配置文件，再走一次配置重载**（与 `SIGHUP` 同一条路），所以重启之后仍然有效。写不进去时修改只在内存里生效，并记一条 error 事件（2026-12-16 计划评审定案，细则见 §6 与 §11）。

### 5.3 TUI

ratatui，轮询 Unix socket。布局：顶部状态栏（目标、worker 数、内存目标与持有量）、CPU 趋势图（叠加 ResGuard 自身贡献与目标线/死区带）、内存趋势图、per-core 条形图、事件列表。快捷键：`s` 启停、`+/-` 调目标、`←/→` 调内存目标、`1`–`5` 切换时间窗、`q` 退出。

### 5.4 网页

纯静态 HTML + ES modules，`rust-embed` 内嵌，图表用 vendored uPlot（MIT，~50 KB）。无 Node 构建链。功能与 TUI 对等，另支持区间选择与 CSV 导出。

## 6. 配置与生命周期

配置文件查找（2026-12-17 增量；副本语义见「运行时副本与内存目标」规格增量）：`--config` → cwd 逐级向上找项目级配置：每一级先 `conf/resguard.runtime.toml`（运行时副本）后 `conf/resguard.toml`（仓库自带开发默认；还没有副本时先复制出副本再改用副本；root 实例跳过项目级查找）→ 用户级 `~/.config/resguard/config.toml`（或 `$XDG_CONFIG_HOME`）→ `/etc/resguard/config.toml` → 内置默认值；启动时 stderr 打印所用文件。完整示例见 README，`conf/resguard.example.toml` 为全字段注释模板。热重载通过 `SIGHUP` 或文件监听，非法配置保留旧值。

运行时修改的写回（2026-12-16 计划评审定案）：`PUT /api/control`、`PUT /api/http`、`PUT /api/memory` 改的是启动时读到的那个配置文件，按原文改值，注释与排版保留；写完走一次配置重载，立即生效，重启之后仍在。启动时没有配置文件的，系统实例（以 root 运行）写 `/etc/resguard/config.toml`，用户实例写 `~/.config/resguard/config.toml`。写回目标 = 启动时读到的那个文件。项目级配置是例外（2026-12-17 运行时副本规格增量）：受版本控制的 `conf/resguard.toml` 首次使用时被自动复制为同目录的 `conf/resguard.runtime.toml` 并改用副本，写回只落副本，受管文件永不被写。写不进去（没有权限、只读文件系统、文件已经损坏）时修改只在内存里生效并记 error，重启后回到文件里的值。

生命周期：

- systemd `Type=simple`，`Restart=always`，`RestartSec=2`；没有 systemd 的环境把前台进程挂在 `nohup`、`tmux` 一类工具下。不设 `--daemon` 开关。
- `SIGTERM`/`SIGINT`：kill worker → flush → 退出，< 2 秒。
- 孤儿保护：`PR_SET_PDEATHSIG` + 10 秒心跳；macOS 用 kqueue。

## 7. 安全边界与降级

硬约束：

1. 只 spawn/kill 自己的进程。
2. holder `oom_score_adj = 1000`，内存紧张时无条件让位。
3. HTTP 只绑回环。
4. worker 默认 `nice 10`；cgroup 配额推迟到 Phase 2（2026-12-15 定案 1b），Phase 1 不依赖特权。

降级策略表见架构说明第 7 节。

## 8. 测试策略

- **controller**：纯函数单元测试 + 仿真测试。喂合成 snapshot 序列（目标阶跃、外部负载突变、增益漂移），断言 cpu 收敛进死区。最重要的一层。
- **store**：临时 SQLite，测写入、聚合、清理、降级。
- **load**：真实 spawn，断言 cpu 上升、kill 后回落（Linux CI）。
- **e2e**：Linux 容器跑 daemon，target = 30%，10 分钟内 cpu 落在 25–35 的占比 ≥ 90%。
- **CI**：`x86_64-unknown-linux-musl` + `aarch64-unknown-linux-musl`，`cargo zigbuild` 全静态产物。

## 9. 分期

| 阶段 | 内容 |
|---|---|
| **Phase 1（本期）** | collector（Linux/macOS）、controller（CPU + 内存）、load（worker/holder/孤儿保护；worker 仅 nice 10）、store（SQLite WAL + 降采样 + 清理 + 降级）、api（socket 常驻 + HTTP 可开关 + 内嵌网页）、TUI + 网页、配置热重载、CLI、systemd unit、文档 |
| Phase 2 | 磁盘 IO / 网络流量维度；Prometheus `/metrics`；`.deb`/`.rpm`；可选 cgroup `cpu.max` 硬上限（2026-12-15 定案 1b 自 Phase 1 推迟至此）；网页/TUI 目标步进按钮按有效边界置灰（2026-12-16 验证轮裁定记录，Phase 1 维持现状：按钮置灰边界 99/1、后端 400 拒绝边界 94/6——默认死区下 95/5 即被拒，勘误 E-101；若做，daemon 按同一条 deadband 校验规则下发有效边界，动 API 视图与网页、TUI 两端及测试）；内存目标运行时修改已于 2026-12-17 提前实现（API/CLI/TUI/网页四端，见「运行时副本与内存目标」规格增量）；本条余下部分——floor/headroom 联动置灰与 `MemoryView` overridden 徽标对齐——仍留 Phase 2 |
| Phase 3 | 多机聚合面板；告警；Windows |

## 10. 环境前置

本机（macOS arm64）当前无 Rust。实现前需要：

```
brew install rustup zig cargo-zigbuild      # 或 rustup-init 官方脚本
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
```

此步骤在用户确认后执行。

## 11. 决策记录

| 决策 | 选项 | 理由 |
|---|---|---|
| 语言 | Rust | RSS 最优；用户偏好 |
| 平台 | Linux 优先，macOS 开发 | 部署目标决定 |
| 维度 | CPU + 内存 | 空闲判定的主要指标 |
| 控制 | 纯补足 + 可选自身上限 | 不碰外部进程 |
| 面板传输 | Unix socket 常驻 + HTTP 可开关 | 面板开关互不影响 |
| 存储 | 本期 SQLite | 用户决定，省去一期迁移 |
| 采样/保留 | 1 s / 7 天，可配置，带清理 | 用户调整 |
| 命名 | ResGuard | 语义对应守护 + 资源，无冲突 |
| CPU 控制粒度 | 预算制占空比（方案 A） | 2026-12-15 定案 H1：整数个 worker 的增益在低核数机器上大于死区，会持续振荡；按线程 CPU 时间计预算可以连续调节 |
| 自身负载统计 | 拆分 `load_worker` / `load_holder`，holder 读自身 RSS、缺页才补 | 2026-12-15 定案 H2：holder 的 CPU 计入自身负载，"稳态开销 ≈0"才成立 |
| holder 重建 | respawn 受 safety-floor 状态门控，`held` 清零 | 2026-12-15 定案 M1：避免"下一 tick 补回"绕过底线迟滞 |
| 单实例 | 运行时目录 `flock`，先拿锁再碰 socket；双实例 Phase 1 仅探测告警 | 2026-12-15 定案 M3：防止同一目录重复启动 |
| cgroup 硬上限 | 整体推迟到 Phase 2，Phase 1 不依赖特权（worker 仅 nice 10） | 2026-12-15 第二轮定案 1b：cgroup 路径部署脆弱、非特权容器内只读，Phase 1 不再含可选硬上限 |
| 运行时修改 | `PUT /api/control`、`PUT /api/http` 的修改写回配置文件，再走一次配置重载；写不进去时只在内存里生效并记 error（§5.2、§6） | 2026-12-16 计划评审定案：否决「只在内存里生效」的提议。修改要留得住，重启之后还在；配置文件仍是唯一的事实来源 |
| 底线恢复后的重填 | 回到恢复线之后先等一段再重填：5 秒起，连续触底每次翻倍，上限 2 分钟；连续 60 拍正常后清零 | 2026-12-16 计划评审定案：底线触发后立刻重填会来回触底；先等一等，让外部占用有机会回落。此前（2026-12-15）定为「留给实现计划」 |
| `max_workers` 默认值 | 跟随可见核数，可显式配置更小的上限 | 2026-12-16 计划评审定案：放弃 `min(ncpu, 4)`——13 核以上的机器上够不着默认的 30% 目标，见 §4.1 |
| macOS CPU 来源 | CPU ticks 走 Mach `host_statistics(HOST_CPU_LOAD_INFO)` 直接 FFI，32 位回绕在 32 位域差分后转宽 | 2026-12-16：用户在 item 5 批准的更正（option c）。mach2 0.8 未导出该常量与结构，本机 `kern.cp_time` 不存在，故 §3.2 原文「sysctl」改为实际来源 |
| 守护方式 | `resguard daemon` 前台运行，常驻交给 systemd（以 root 运行的系统单元）或 `nohup` 一类工具；去掉 `--daemon` | 2026-12-15 审查 L5：开关与子命令重复。系统实例的 socket 在 `/run` 下，只有 root 能建 |
