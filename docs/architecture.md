# ResGuard 架构说明

本文描述 ResGuard 的模块划分、数据流、控制回路和关键设计决策。架构图见 [文档导航](README.md) 与本文 [§10 架构图](#10-架构图)。

## 1. 总体架构

```
┌──────────────────────────────────────────────────────────────────────┐
│  resguard（单二进制守护进程，Rust，tokio 运行时）                         │
│                                                                      │
│  ┌──────────┐  Snapshot   ┌────────────┐  ControlDecision  ┌──────────────┐
│  │ Collector│────────────▶│ Controller │──────────────────▶│ Load Manager │
│  │ 1s 采样   │             │ 纯函数      │                   │ worker 池     │
│  │ /proc    │             │ 死区/步进   │◀──────────────────│ holder       │
│  └────┬─────┘             └────────────┘   WorkerState     └──────────────┘
│       │ sample
│       ▼
│  ┌──────────────────────┐  query   ┌───────────────────────────────────┐
│  │ Store (SQLite, WAL)  │◀─────────│ API  (axum)                        │
│  │ samples / samples_1m │          │  Unix socket  常驻                 │
│  │ events               │          │  HTTP  可开关，仅 127.0.0.1        │
│  └──────────────────────┘          │  /  内嵌网页                        │
│                                    └───────────────────────────────────┘
└──────────────────────────────────────────────────────────────────────┘
            ▲                                           ▲
   ┌────────┴────────┐                        ┌────────┴────────┐
   │ TUI (ratatui)   │                        │ 浏览器            │
   │ 轮询 Unix socket │                        │ HTTP + uPlot     │
   └─────────────────┘                        └─────────────────┘
```

### 三个原则

1. **守护进程是一切的中心。** 采集、控制、存储、API 在同一个进程里，但分成独立模块，通过明确的类型（`Snapshot`、`ControlDecision`、`WorkerState`）传递数据。
2. **面板是观察者，不是持有者。** TUI 和网页只是 API 客户端，没有任何业务逻辑。关掉 TUI、网页甚至 HTTP 服务，守护进程仍在按设定维持利用率。
3. **系统相关代码隔离在 `collector` 和 `load` 模块内。** Linux 走 `/proc`，macOS 走 `sysctl`/`mach`，用 `#[cfg(target_os)]` 分文件。Controller 和 Store 不知道自己跑在哪个 OS 上。

### 为什么 TUI 走 Unix socket 而不是 HTTP

HTTP 服务本身可以关闭。若 TUI 依赖 HTTP，关 HTTP 就等于关 TUI，"开关"失去意义。因此 Unix socket 常驻，HTTP 可开关，两者共用同一套路由和 JSON 逻辑。

Windows 版上，常驻通道换成命名管道：系统实例 `\\.\pipe\resguard`、用户实例 `\\.\pipe\resguard-<SID>`，语义同 Unix socket——常驻、HTTP 可开关、共用同一套路由和 JSON 逻辑。

## 2. 模块划分

| 模块 | crate | 职责 | 依赖 |
|---|---|---|---|
| `collector` | `resguard-core` | 每 1s 产出 `Snapshot`：整机/每核 CPU、内存、loadavg、ResGuard 自身 worker、holder 贡献 | 仅 OS API |
| `controller` | `resguard-core` | 输入 `Snapshot` + 配置 + `WorkerState` → 输出 `ControlDecision`。纯函数，无 IO | 无 |
| `load` | `resguard-core` | 执行 `ControlDecision`：spawn/kill worker 与 holder，为 worker 分配占空比预算，施加 nice 10（可选 cgroup 上限暂未实现，预留），孤儿保护 | OS 进程 API |
| `store` | `resguard-core` | 写 samples/events，1 分钟降采样，按保留期清理，查询接口，写失败降级 | SQLite |
| `config` | `resguard-core` | 加载、校验 TOML，监听文件变化热重载 | `serde` + `notify` |
| `api` | `resguard-api` | Unix socket + HTTP，JSON 端点，`/metrics` 指标，内嵌静态网页，共享路由 | `axum` + `rust-embed` |
| CLI / TUI | `resguard` | 子命令解析、daemon 装配、ratatui 面板 | `clap` + `ratatui` |

每个模块可独立测试：controller 不需要进程和 SQLite，store 不需要网络，api 可以对着内存中的假 store 测试。

### 面板交互

TUI 与网页都把设置修改分成「查看、编辑、保存」三个阶段。TUI 默认只读，按 `e` 进入编辑；网页打开设置弹窗时建立草稿会话。两端都以当前状态作为生效值，开关和目标步进只更新本地草稿，保存时按控制、内存、HTTP、运行计划的顺序发送有变化的组。组内请求合并，成功组立即采用守护进程应答，被拒组保留草稿；传输错误会停止后续请求并保留草稿。

周期状态刷新继续更新生效值，不覆盖草稿。离开带有未保存修改的 TUI 编辑态或网页设置弹窗时，都要求显式确认；时间窗、趋势视图和运行时信息等观察操作保持即时。

## 3. 数据模型

### Snapshot（每秒一条，内存中传递）

```
ts            Unix 毫秒
cpu_total     整机 CPU 利用率 0.0–100.0（user + system + nice）
cpu_iowait    iowait 百分比，单独列，不计入 cpu_total
cpu_cores     Vec<f32>，每核利用率
mem_total     字节
mem_used      字节 = mem_total − MemAvailable
mem_available 字节
swap_total / swap_used
loadavg1 / 5 / 15
load_worker   ResGuard 自身 CPU worker 贡献的整机百分比
load_holder   ResGuard 自身 holder 进程贡献的整机百分比（不含在 load_worker 内）
```

`mem_used` 的口径与 `free(1)` 的 "used" 略有不同：它排除 page cache（因为 MemAvailable 已把可回收的 cache 算进去）。这样目标和图上看到的数字一致，不会因 cache 波动而抖动。

### SQLite 表结构

```sql
-- 原始 1 秒采样
CREATE TABLE samples (
    ts          INTEGER PRIMARY KEY,      -- Unix 毫秒
    cpu_total   REAL NOT NULL,
    cpu_iowait  REAL NOT NULL DEFAULT 0,
    cpu_cores   TEXT NOT NULL,            -- JSON 数组
    mem_used    INTEGER NOT NULL,
    mem_total   INTEGER NOT NULL,
    swap_used   INTEGER NOT NULL DEFAULT 0,
    loadavg1    REAL NOT NULL DEFAULT 0,
    load_worker REAL NOT NULL DEFAULT 0,
    load_holder REAL NOT NULL DEFAULT 0
);

-- 1 分钟降采样（趋势图默认数据源）
CREATE TABLE samples_1m (
    ts          INTEGER PRIMARY KEY,      -- 分钟起始毫秒
    cpu_min     REAL, cpu_avg REAL, cpu_max REAL,
    mem_min     INTEGER, mem_avg INTEGER, mem_max INTEGER,
    worker_avg  REAL,
    holder_avg  REAL
);

-- 事件（启停、worker 增减、错误、配置变更）
CREATE TABLE events (
    ts      INTEGER,
    kind    TEXT NOT NULL,                -- info | warn | error | control
    message TEXT NOT NULL
);
CREATE INDEX idx_events_ts ON events(ts);
```

### 写入与降采样

- WAL 模式，`synchronous = NORMAL`，每 5 秒一个批量事务提交原始采样。
- 每 60 秒把**已完成**的分钟（不含当前分钟）聚合进 `samples_1m`（min/avg/max）。原始行保留 **15 分钟**（覆盖 10 分钟原始查询窗口并留余量），超过后由同一任务删除。
- 查询路由：区间 ≤ 10 分钟读 `samples`，否则读 `samples_1m`；跨 15 分钟边界的查询由 store 层拼接两表。
- 清理：每日删除超过 `retention_days` 的行，之后 `PRAGMA incremental_vacuum`。

数据量估算（7 天）：原始数据只保留最近 15 分钟（约 900 行），长期存储的是 1m 聚合，约 10,000 行；events 另计。整库通常在 1–2 MB。

## 4. 控制回路

### 4.1 两个控制对象

| | CPU | 内存 |
|---|---|---|
| 性质 | 流量 | 存量 |
| 执行器 | N 个 worker 进程，按占空比预算运行 | 1 个 holder 进程，持有匿名页 |
| 调整方式 | 步进占空比总预算 `D`；worker 数只在 `D` 跨整数时增减 | 调整持有字节数 |
| 稳态开销 | 与占空比预算成正比 | ≈ 0（每 tick 只读自身 RSS，缺页才补；新申请的页 touch 一次） |
| 面板上的"真实"值 | `cpu_total − load_worker − load_holder` | `mem_used − held` |

### 4.2 CPU 控制：死区 + 比例步进

控制器输出的是 CPU 占空比总预算 `D`（单位：满负荷 worker 当量，`0 ≤ D ≤ max_workers`），不是整数个 worker。`D` 是连续量，低核数机器上也能取到小于一个 worker 的份额，不再受"单 worker 增益约 100/ncpu"的量化限制（2026-12-15 定案 H1：方案 A，预算制占空比）。

每个 tick（1 秒）：

```
Zone = below   if cpu_total < target − deadband
      inside   if |cpu_total − target| ≤ deadband
      above    if cpu_total > target + deadband（连续 2 tick 才动作）
```

- **below**：`D = min(max_workers, D + (target − cpu) / worker_gain)`。
- **inside**：不动。
- **above**（连续 2 tick）：`D = max(0, D − (cpu − target) / worker_gain)`。`D = 0` 时不动 —— 外部负载高，按约定不处理。

执行（`load` 模块）：worker 数 `N = ceil(D)`，只在 `D` 跨过整数时 spawn / kill；每个 worker 分得占空比 `D / N`，按周期领取 CPU 时间预算，以线程 CPU 时间计量，未用完结转，预算用完即睡到下一周期。预算周期等实现参数已在实现时确定（预算周期 100 ms，见 `load` 模块的 `budget.rs`）。

### 4.3 worker_gain 在线估计

一个满负荷 worker 贡献整机利用率的多少，理论值是 `100 / ncpu`，但受 CPU 频率、超线程、cgroup 限幅影响会偏。ResGuard 不假设理论值，而是从采集数据估计：

```
D > 0 时：worker_gain = EMA(load_worker / D)，半衰期 10 tick
D = 0 时：沿用上次估计值；从未有过则用 100 / ncpu 作为初值
```

分母是占空比总预算 `D`：2026-12-15 定案 H1 之后，步进对象由 worker 个数换成了 `D`，估计式的分母随之由 `N` 改为 `D`；`worker_gain` 的含义不变。

`load_worker` 来自 collector 读取自有 CPU worker 的 `/proc/<pid>/stat`（macOS 用 `proc_pid_rusage`；Windows 用 `OpenProcess` + `GetProcessTimes`，user+kernel，100 ns 单位），不含 holder —— holder 的 CPU 单独记为 `load_holder`（2026-12-15 定案 H2）。这样 ResGuard 在不同机器上都能自适应步长，不需要调参。Windows 的线程/进程 CPU 记账粒度是时钟中断周期（缺省 ~15.6 ms，worker 请求 1 ms 精度后 ≈1 ms），差分噪声比 `/proc` 大，半衰期 10 tick 的 EMA 足以吸收；daemon 自身的 CPU 不计入 `load_worker`（自己的开销不是被测负载）。

### 4.4 内存控制：单 holder + 安全底线

holder 是一个 `resguard worker --role mem` 子进程，持有多块 64 MB 匿名内存（unix 是 `mmap`，windows 是 `VirtualAlloc`；不 `mlock`、不锁工作集）。新申请的页 touch 一次才会驻留；此后每个 tick 只读自身 RSS（windows 读 `GetProcessMemoryInfo` 的工作集），驻留量少于持有量（被回收或换出）时才补 touch 缺的部分，不再每秒整块 touch（2026-12-15 定案 H2）。Linux 上它设置 `oom_score_adj = 1000`，极端情况下自己第一个被 OOM 杀，不会误伤业务；Windows 没有对应机制，靠底线优先提前释放（见下）承担同一职责。

每个 tick：

```
gap  = target_mem_bytes − (mem_used − held)
held += clamp(gap, −128 MB, +64 MB)       // 释放比申请快
```

**安全底线（优先级高于目标）**：`MemAvailable < total × safety_floor`（默认 12%）→ holder 立即释放全部内存；回升到 `safety_floor + 3%` 后才重新填充，且速率减半。

**holder 重建（2026-12-15 定案 M1）**：holder 被 OOM 杀或异常退出后，`held` 立即清零 —— 旧进程的内存已不存在，账面不能沿用。重建受安全底线状态门控：处于底线以下、或全释放后尚未回升到 `safety_floor + 3%` 时，不重建 holder；回到该线之后才重建，并按减半速率重填。不处于底线状态时，下一 tick 重建并按常规控制律重填。

### 4.5 饱和

若 `D` 已到上限 `max_workers`（worker 数到 `max_workers` 且全部满负荷）仍达不到目标，控制器维持上限、继续采样，并在面板上显示"饱和"。这是正常状态：外部负载升高后自然进入 inside/above，控制器随即下调 `D`，并在 `D` 跨过整数时回收 worker。

## 5. 进程模型与生命周期

```
systemd ──▶ resguard daemon (父)
                ├── resguard worker --role cpu   (0..max_workers 个)
                └── resguard worker --role mem   (0 或 1 个)
```

- 守护进程以前台模式运行，由 systemd 管理（`Type=simple`，`Restart=always`）。系统单元以 root 运行，见 `packaging/resguard.service`；没有 systemd 的环境用 `nohup`、`tmux` 一类工具把前台进程挂着。不设 `--daemon` 开关（2026-12-15 审查 L5）。
- **孤儿保护**：worker 启动即 `prctl(PR_SET_PDEATHSIG, SIGKILL)`，父死子亡；另有心跳兜底，10 秒收不到父进程心跳自退。macOS 用 kqueue 监听父进程。
- **单实例保护**（2026-12-15 定案 M3）：启动时先在运行时目录（socket 所在目录）的锁文件上加 `flock`，拿到锁之后才创建或清理 socket 文件。拿不到锁说明该目录已有实例在运行：放弃启动并报错，不碰 socket 文件。系统实例与用户实例可能各在自己的运行时目录并行运行，ResGuard 对此只探测并告警，不拒绝启动。
- **零配置直启与目录自建**（2026-12-17 增量）：配置按 `--config` → cwd 逐级向上的 `conf/resguard.toml`（root 实例跳过）→ 用户级 → 系统级 → 默认值发现，启动时 stderr 打印所用文件；项目级配置首次使用时自动复制出同目录的 `conf/resguard.runtime.toml`（git 忽略）并改用副本，运行时修改只写副本，受管的 `conf/resguard.toml` 永不被写；`$XDG_RUNTIME_DIR` 已设置时 daemon 自动创建运行时目录末级（0700，失败拒绝启动；回退 `/run` 永不创建）。
- `SIGTERM`/`SIGINT`：kill 全部 worker → flush SQLite → 退出，目标 < 2 秒。
- `SIGHUP`：热重载配置；非法配置保留旧值并记事件。（Windows 无此信号：只靠文件监听重载。）
- **Windows 版**：服务经 `resguard service install|uninstall|start|stop` 管理（SCM，自动启动，异常退出 2 秒后自动重启），服务模式日志写 Event Log（源 `ResGuard`）；前台停止面是 Ctrl+C / Ctrl+Break，服务停止面是 SCM——都走同一条退出流程；单实例锁是命名互斥量 `Global\resguard-instance-<SID|system>`（语义同 flock）；负载维持与 Linux/macOS 同语义：worker 是真子进程，孤儿保护用 Job Object
（`KILL_ON_JOB_CLOSE`：daemon 把自己并入，之后 `CreateProcess` 的子进程自动入组；句柄故意不关闭——
关闭最后一个句柄会终止全部关联进程包括 daemon 自己），daemon 无论怎么退出子进程都随之终止，
心跳超时（10 秒）是第二层兜底。

## 6. API

Unix socket 和 HTTP 共用同一套路由。

| 方法 | 路径 | 作用 |
|---|---|---|
| GET | `/api/status` | 当前快照 + 控制状态（含目标步进的整数边界 `target_bounds`：死区与目标软上限在守护进程一侧并好，区间内每个整数 PUT 都被接受）+ worker 数 + HTTP 开关状态；`control` / `memory` / `http` 各带 `overridden` 标记（生效值与配置文件不一致） |
| GET | `/api/history?from=&to=` | 历史点，自动选 1m 聚合或原始表 |
| GET | `/api/events?limit=` | 最近事件 |
| GET | `/api/info` | 只读运行时信息：版本与构建 / 主机 / 实例（守护进程）三组，不含配置内容与凭证 |
| PUT | `/api/control` | 启停维持 `{"enabled":true}`；改目标 `{"target_cpu":30}`。目标受软上限约束：显式的 `control.max_target_cpu`，没写时缺省 `max(90, target_cpu)`；生效上限见状态视图的 `control.max_target_cpu`，只经配置文件修改 |
| PUT | `/api/http` | 开关 HTTP `{"enabled":false}` |
| PUT | `/api/memory` | 开关与内存目标 `{"enabled":true,"target_percent":45}` |
| POST | `/api/cleanup` | 手动触发保留期清理 |
| GET | `/` | 内嵌网页（仅 HTTP） |
| GET | `/metrics` | Prometheus 文本格式（0.0.4，统一 `resguard_` 前缀、全部 gauge）：整机与各核 CPU、内存、自身占用、维持状态与构建信息（仅 HTTP）。快照类指标在首个成功采样之前整组省略、`schedule_enabled` 在未配置 `[[schedule]]` 时省略，HELP 里说明。`/metrics` 暴露的信息与 `/api/status` 同集：无鉴权、与 API 同一信任模型，监听地址由 `http_listen` 决定（默认仅本机）；HTTP 关闭时监听器整体拆除，本端点随之不可达 |

## 7. 降级策略

| 故障 | 行为 |
|---|---|
| 采集失败 | 跳过该 tick；连续 10 次失败 → 控制回路暂停增减，记 error |
| SQLite 写失败 | 退化成内存环形缓冲（最近 1h），每 60s 重试落盘，面板标"存储降级" |
| SQLite 损坏 | 改名 `.corrupt-<ts>`，新建空库，记 error |
| CPU worker 异常退出 | 下一 tick 自然补回，使 worker 数回到 `ceil(D)`；同分钟退出 > 3 次 → 降速并记 error |
| holder 被 OOM 杀或异常退出 | `held` 清零；重建受安全底线状态门控 —— 底线以下或未回到 `safety_floor + 3%` 时不重建，之后按减半速率重填；否则下一 tick 重建（见 §4.4） |
| 配置非法 | 拒绝加载，保留旧配置 |

## 8. 仓库布局

```
resguard/
├── Cargo.toml                 # workspace
├── crates/
│   ├── resguard-core/         # collector, controller, load, store, config（lib）
│   ├── resguard-api/          # socket + http + /metrics 指标 + 内嵌网页
│   └── resguard/              # bin：CLI、TUI、daemon 装配
├── web/                       # 网页静态资源（无构建链）
├── packaging/resguard.service
├── docs/
├── .github/workflows/ci.yml
└── README.md
```

Windows 的平台代码以 `#[cfg]` 模块并入既有 crate（`collector/windows`、`load/job` 孤儿保护、`daemon/serve` 命名管道、`daemon/service` 服务化、`daemon/log` Event Log 等），仓库布局不变。

## 9. 构建与发布

- 开发环境：macOS arm64（本地），Rust stable + `cargo-zigbuild` + zig。
- 目标产物：`x86_64-unknown-linux-musl` 与 `aarch64-unknown-linux-musl`，全静态，无运行时依赖。
- SQLite 使用 `rusqlite` bundled 特性，静态编入，目标机器不需要 libsqlite3。
- CI 矩阵覆盖两个 Linux 目标，产物附带 `resguard.service` 一起发布。

## 10. 架构图

以下四张图为本仓库自包含 SVG（2026-12-15 绘制，并随同日的定案修订更新标注与相关文字），与本文章节对应，源文件位于 `docs/assets/diagrams/`。图中橙色虚线框是独立审查所提问题的处置标注，对应决策均已落入本文。

### 图1 系统上下文与安全边界（对应 §1）

![图1 系统上下文与安全边界](assets/diagrams/system-context.svg)

### 图2 模块关系（对应 §2）

![图2 模块关系](assets/diagrams/modules.svg)

### 图3 数据流与控制流（对应 §3、§4）

![图3 数据流与控制流](assets/diagrams/data-control-flow.svg)

### 图4 进程生命周期与降级（对应 §5、§7）

![图4 进程生命周期与降级](assets/diagrams/lifecycle.svg)

技术路线图（图5）见 [roadmap.md](roadmap.md)。
