# 规格增量：Windows 移植第一步——只读监控与服务化（Orca 条目 12）

> 2026-12-18 文档先行轮。状态：**待复核放行**——放行前不写任何实现代码。实现计划见 [2026-12-18-windows-step1.md](../plans/2026-12-18-windows-step1.md)。本文件是总览（[2026-12-14-resguard-design.md](2026-12-14-resguard-design.md)）与既有各规格增量的增量；与其冲突之处以本文件为准（并在原文件相应位置追记）。分支 `macmini/windows-step1`（基于 `bbb3684`）。

## 0. 背景与用户决定

用户原话（Orca 条目 12）：Windows 移植第一步，文档先行，规格与实现计划推送后停轮，复核后才放行实现。

已定的三条决定：

1. **基线**：Windows 10 及以上、Windows Server 2016 及以上（Rust 一级目标 `x86_64-pc-windows-msvc`）。**Server 2012 / 2012 R2 明确不做**——后续如有需要另建仓库（resguard for wsr2），本仓库不考虑降级。
2. **语言**：维持 Rust，不重写 Go。
3. **分两步走**：本轮只做第一步。第二步（负载维持）为占位条目 13，本轮不写其代码，但接口不得堵死（§10 前瞻）。

**第一步范围**（用户原话归纳）：守护进程在 Windows 上以**只读监控**运行——整机与各核 CPU、内存、自身占用的采样与 Linux 同语义；TUI、网页、HTTP 七端点、命令行经本地通道可用；单实例锁、配置查找/热重载/运行时写回（含运行时副本）、运行时目录在 Windows 上有明确定义；可安装为 Windows 服务、启停、卸载。

**验证环境**（用户已定）：以 CI 的 Windows runner 为主；**合并前**用一台真机或虚拟机复核一次（服务安装/卸载、面板体验、采样数值抽查），机器届时用户提供。

---

## 1. 目标与构建（设计点 1）

- **目标三元组**：`x86_64-pc-windows-msvc`（MSVC 工具链，runner 自带；不走 GNU）。基线即 Windows 10+ / Server 2016+。
- **开发期冒烟（Mac，已验证）**：`rustup target add x86_64-pc-windows-msvc` 后，给 `cc` crate 指向只创建空产物的桩 `clang`/`ar`（`CC_x86_64_pc_windows_msvc`/`AR_x86_64_pc_windows_msvc` 环境变量，仓库外准备），`cargo check/clippy --target x86_64-pc-windows-msvc --workspace --all-targets` 即可全目标类型检查——`-sys` 构建脚本不链接，假产物无碍（结论已回填，勘误 E-133；与 CI clippy 步对拍等价）。不带桩的裸 `cargo check` 会在 `-sys` 构建脚本处失败。类型检查与 lint 本机闭环，测试执行仍只能上 CI Windows runner（用户已定 CI 为主）。
- **正式构建**：CI 新增 Windows 作业（`windows-latest`）跑 `cargo build --release --target x86_64-pc-windows-msvc`。产物命名与 Linux 对齐：**`resguard-windows-amd64.exe`**；随 CI 上传 artifact（真机复核需要），**不发布**（releases 仍是阶段 8 的事）。`scripts/build-static.sh` 与 zig 不用于 Windows（那是 musl 静态链方案）。
- **CI 作业分工**：lint（fmt）、覆盖率（llvm-cov）、容器 e2e 留在 Linux 作业不变；新增 Windows 作业跑 build + clippy + test。`scripts/check-ci.sh` 检查的九条命令都在 Linux 作业里，脚本不动。
- 新增依赖（`[target.'cfg(windows)'.dependencies]`，均需授权，见 §12）：
  - **`windows-sys` 0.101**（微软官方 FFI 声明，直调 Win32）：features `Wdk_System_SystemInformation`、`Win32_Foundation`、`Win32_System_SystemInformation`、`Win32_System_ProcessStatus`、`Win32_System_Threading`、`Win32_Security`、`Win32_Security_Authorization`、`Win32_System_EventLog`、`Win32_System_Time`、`Win32_System_Console`（仅集成测试支撑的 `GenerateConsoleCtrlEvent` 用）、`Win32_Storage_FileSystem`。理由：采样/锁/服务/日志全部要 Win32 API；windows-sys 是 microsoft 官方维护、声明式、零抽象。版本取当前最高稳定 0.101（2026-11-30 发布；**上列 feature 名已对 crates.io 的该版本 feature 清单逐个核实存在**，共 247 个 feature）。具体函数与类型的签名实现时以 crate 源码为准。
  - **`windows-service` 0.8**：SCM 服务化封装（dispatcher、control handler、service_manager、**故障恢复 failure actions**——对齐 systemd `Restart=always` 的对等物，已核实该 crate 提供 `ServiceFailureActions`/`ServiceAction`/`ServiceActionType`/`ServiceFailureResetPeriod`）。理由：SCM 协议手写错误面大；该 crate 只做 Windows 且只依赖 windows-sys 与 bitflags/widestring，无额外重量。它与 windows-sys 0.101 自带依赖 windows-sys ^0.61 并存，Cargo 允许同 crate 多版本。

## 2. 平台抽象边界（设计点 2）

**不引入跨平台抽象 trait 层**（KISS/YAGNI；Linux/macOS 零回归优先）。延续既有模式——按平台分文件（collector 已有 linux.rs/macos.rs），新平台用 sibling 模块：

- **唯一的重构**：从 `load/manager.rs` 抽出进程语义无关的纯类型到新文件 `load/command.rs`（编译于所有平台）：`LoadEvent`、`LoadCommand`（含 `from_decision`）、`Applied`。manager.rs 引用之（`pub use`，调用点零改动）。理由：Windows 桩的 LoadManager 需要同一 API 面，不抽出就得复制类型或把 Linux 类型 cfg 到 unix 后 Windows 无从引用。
- **cfg(unix) 门控**：load 既有子模块（manager、clock、cpu_worker、orphan、region、mem_holder、budget、lines 中进程相关部分）整体 `#[cfg(unix)]`；新增 `load/windows.rs` 提供**同 API 面的 LoadManager 桩**：`apply` 收到全零命令 → `Ok(Applied::default())`；非零 → `Err(io::Error)`，由现有「拉起负载子进程失败，下一拍重试」事件路径暴露（防御性：§7 的平台规则保证正常配置走不到这里）。
- **cfg 收敛原则**：新增 Windows 分支集中在平台模块与少量交接点（collector/windows.rs、load/windows.rs、daemon 的 paths/serve/client/lock/launch/timefmt/service/log 平台分支、tests/support），**不在业务逻辑里散布 cfg**。既有 13 个文件的 cfg 布局不动（不为整理而整理）。
- **collector 的 `compile_error!`**：`platform()` 的「只支持 Linux 与 macOS」编译错误移除，改为按平台分发说明（Windows 从本轮起是一级目标）。
- Linux/macOS 零回归的验收方式：全部既有测试在 Linux 上原样通过（重构任务必须先跑全量再提交）；macOS 分支代码不改动逻辑，仅随 load/command.rs 抽取移动。

## 3. 采样后端（设计点 3）

与 Linux 语义逐项对齐表（Linux 栏为现有 collector/linux.rs 语义）：

| 字段 | Linux | Windows（本轮） |
| --- | --- | --- |
| cpu_total.busy | user+nice+system（/proc/stat） | Σ 各核 [UserTime + (KernelTime − IdleTime)] |
| cpu_iowait | iowait 字段 | 0（Windows 无 iowait 概念） |
| cpu_cores[i] | 各核 busy | 同上公式，逐核 |
| nice / irq / softirq / steal | 有 | 0（CpuTimes 结构照填零，delta 层不动） |
| mem_total / mem_available | MemTotal / MemAvailable | GlobalMemoryStatusEx：ullTotalPhys / ullAvailPhys |
| mem_used | total − available | total − available（同式） |
| swap_total / swap_used | SwapTotal − SwapFree | NtQuerySystemInformation(SystemPageFileInformation) 各页面文件求和（见下） |
| loadavg1/5/15 | /proc/loadavg | **常量 0.0**（D3） |
| load_worker / load_holder | 实测 | 0（第一步无负载子进程） |
| 自身 CPU | Σ 本进程+子进程 utime+stime | 本进程 GetProcessTimes user+kernel（第一步无子进程，语义一致） |
| 自身内存 | statm RSS + 子进程 | GetProcessMemoryInfo WorkingSetSize |

- **各核与整机 CPU**：`NtQuerySystemInformation(SystemProcessorPerformanceInformation)` **一次调用取全部逻辑核**（windows-sys `Wdk_System_SystemInformation` 只提供函数与类常量 `SystemProcessorPerformanceInformation = 8`，**结构体自定义**——已核实该模块无结构体）。100ns 计数，`CpuDelta` 只算比例、不做绝对时长，无 32 位回绕问题。**首拍无值**：`CpuDelta::push` 返回 None → 现有 `SampleResult::Warmup` 语义原样复用，delta 层零改动。
- **stride 判定法**（未验证项，CI 上验证）：内核缓冲区每槽字节数候选 48（5×LARGE_INTEGER + ULONG Reserved，按 WDK 定义）；若 CI 上各核求和与 `GetSystemTimes` 聚合对拍不一致，则改用 winternl 3 字段变体的步长重新解析——判定法写入代码注释与测试，不靠猜。
- **ncpu**：`GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)`；**>64 逻辑核/处理器组**的处理只在真实硬件上可确认（须真机清单）。
- **内存**：`GlobalMemoryStatusEx`（单次调用、语义直接）。**swap**：`SystemPageFileInformation` 逐页面文件累加（直接页面文件用量；不用 `GetPerformanceInfo` 的 commit 推算——那是「提交限制」语义，与 Linux SwapTotal/SwapFree 的「实际页面文件占用」不一致；结构体 `SYSTEM_PAGEFILE_INFORMATION` 自定义——已核实 windows-sys 不含）。查询失败或无页面文件 → swap (0,0)，文档写明（Windows 默认有页面文件，失败是异常路径）。
- **自身进程**：`GetProcessTimes`（user+kernel）做 CPU delta、`GetProcessMemoryInfo`（WorkingSetSize）对齐 statm RSS（第一步无子进程，与 Linux Σ 语义在此一致）。
- **拒绝 PDH**：本地化计数器名（区域设置敏感）、需要两次采样「烹饪」、API 面更大；NtQuerySystemInformation 一次全量、与 CpuTimes 字段直接映射。
- macOS 行为不变（E-92 quirk 维持）。

## 4. 本地通道（设计点 4）

**命名管道**（tokio `net::windows::named_pipe`），不用本地回环 TCP。理由：与 Unix socket 语义对齐——仅本机、不占端口、无防火墙面、ACL 可精确到用户 SID；TCP 回环要考虑端口协商与「别的进程占了 7788」类问题，还要自己防外部接口（http_listen 的回环校验逻辑照搬一份）。

- **管道名**：系统实例 `\\.\pipe\resguard`；用户实例 `\\.\pipe\resguard-<SID>`（SID 形如 `S-1-5-21-…-1001`，取自本进程 token：`GetTokenInformation(TokenUser)` + `ConvertSidToStringSidW`，均已核实 windows-sys 提供）。**客户端发现顺序 = 现有 `client_candidates` 语义：先用户实例、再系统实例**（`Client::connect_any(&[PathBuf])` 不变——`PathBuf` 承载 `\\.\pipe\…` 无损）。
- **ACL**：显式 DACL，SDDL 经 `ConvertStringSecurityDescriptorToSecurityDescriptorW` + `create_with_security_attributes_raw`（tokio 已核实提供）。用户实例：owner 用户 + SYSTEM + Administrators 各 `GA`；系统实例：SYSTEM + Administrators。**理由**：管道默认 DACL 给 Everyone/anonymous **读权限**（官方文档原文）——尽管只是读，仍收紧为白名单；`PIPE_REJECT_REMOTE_CLIENTS`（tokio `reject_remote_clients`）双保险拒远程。
- **跨会话**：管道命名空间默认跨会话（官方 IPC 文档与「服务里的命名管道」问答一致；`LOCAL\` 前缀只是 MSIX 打包应用的要求，桌面进程不适用）——服务（会话 0）建的管道，用户会话可连。**真机复核项保留**（跨会话互达、SID 后缀管道在服务/用户两侧一致）。
- **axum 适配**：axum 0.8.9 的 `Listener` trait 只实现于 TcpListener 与（cfg(unix)）UnixListener，**无命名管道实现**（已核实）→ 自写小适配器（约 40 行）：包装 `NamedPipeServer`，accept 之前先 `create` 下一个实例（官方推荐模式），连接错误重试（对齐 serve.rs 现有 accept 错误处理语义）。tokio/mio 对 `ERROR_PIPE_CONNECTED | ERROR_NO_DATA` 按「已连接」处理（已核实），竞态由既有机制覆盖。
- **服务端**：`serve.rs` 平台化——`serve_unix` 保持（unix），新增 Windows 分支装配管道 listener；实例数上限与 backlog 语义对齐（管道 `max_instances` 足量）。字节管道模式（`PIPE_TYPE_BYTE` 语义），与 http1 流式协议一致。
- **客户端**：`client.rs` 同步 API 与 5 秒超时语义保持。Windows 分支：短命 tokio current_thread runtime + `ClientOptions::open` + `tokio::time::timeout`；阻塞读写在调用线程完成。TUI 与 CLI 共用此路径（与 Unix 现状一致）。
- **外部实例探测**（`other_sockets`/`foreign_instances` 的对应物）：枚举 `\\.\pipe\` 目录按 `resguard` 前缀过滤（对齐 Unix 的探测语义；枚举行为真机确认）。
- `\\.\pipe\resguard-<SID>` 总长在 256 字符限制内（已核实上限 256）。

## 5. 单实例锁、信号与退出、服务化（设计点 5）

- **锁：命名互斥量**（`CreateMutexW`/`OpenMutexW`），不用 `LockFileEx`。名字：用户实例 `Global\resguard-instance-<SID>`，系统实例 `Global\resguard-instance-system`。**理由**：内核对象的会话命名空间规则（已核实官方页）——服务默认在全局命名空间、用户会话进程默认在会话命名空间，**不加 `Global\` 前缀则「服务实例」与「用户实例」互不可见、可并存双实例**；显式 Global\ 统一（互斥量创建全局命名空间**不需要** SeCreateGlobalPrivilege——该特权只限文件映射与符号链接）。`ERROR_ALREADY_EXISTS` → 探测既有管道 → `LockError::AlreadyRunning(管道名)`（对齐现语义：报告已运行实例的通道）；`WAIT_ABANDONED` 视为获得（持有者已崩溃）。备选 LockFileEx 被拒：文件残留、需要目录落点、DACL 代码量、会话语义同样要处理——互斥量零文件、无残留。
- **运行时目录**：Windows 无 XDG_RUNTIME_DIR 对应物，内核对象即运行时位置（无 socket 文件、无 stale 清理需求）。**测试隔离**：环境变量覆盖对象基名（如 `RESGUARD_RUNTIME_BASE`），对齐既有 `.cargo/config.toml` 注入 `XDG_RUNTIME_DIR` 的模式（注入方式在实现时定）。
- **退出统一**：平台提供「关停信号」future，主体循环不动。Unix：SIGTERM/SIGINT/SIGHUP 现状不变。Windows 控制台：`tokio::signal::windows::{ctrl_c, ctrl_break}`（均存在，已核实）；服务模式：SCM `SERVICE_CONTROL_STOP/SHUTDOWN` 桥接到同一通道。launch.rs 重构为「关停源由平台提供」。**无 SIGHUP**：Windows 热重载仅靠文件监听（D8，文档写明）。
- **服务化：`windows-service` crate**（dispatcher、control handler、service_manager、failure actions）。纯 windows-sys 手写 SCM 被拒（错误面大）；kardianos/service 被拒（多平台抽象，我们只要 Windows）。
  - 命令形态：**`resguard service install|uninstall|start|stop|run`**（cfg(windows) 的 clap 变体；Unix 帮助与测试不变）。`run` 为隐藏 SCM 入口（dispatch 常驻）。
  - `service install [--config PATH]`：**先预检配置**（解析 + 校验 + §7 平台规则），失败拒绝安装并给出原因（D12）；binPath 记录 `"<exe>" service run --config "<path>"`；默认系统配置 `%ProgramData%\resguard\config.toml`。服务名 `resguard`。
  - **故障恢复对齐 systemd**：failure actions restart（delay 2s）对齐 `Restart=always`/`RestartSec=2`；STOP 接受后 wait_hint 对齐 `TimeoutStopSec=10`。
- **日志去向**：平台中立小日志模块替换 `shared.rs` 直接 `eprintln!`。控制台（前台/CLI）→ stderr 不变；**服务模式 → Windows Event Log**（`RegisterEventSourceW`/`ReportEventW`，已核实 windows-sys 提供；源 `ResGuard`，源注册由 install 完成——真机确认项）。理由：服务无终端，Event Log 是 Windows 服务标准去向（D5）。

## 6. 路径与文件语义（设计点 6）

| 语义 | Linux 现状 | Windows 本轮 |
| --- | --- | --- |
| 系统配置 | `/etc/resguard/config.toml` | `%ProgramData%\resguard\config.toml` |
| 用户配置 | `$XDG_CONFIG_HOME`→`~/.config` | `%APPDATA%\resguard\config.toml`（`Env.xdg_config_home` 字段复用 := `%APPDATA%`，查找链 join 代码共享） |
| 数据默认 `store.path` | `~/.local/share/resguard/history.db` | `~/resguard/history.db`，`~` 解析：用户实例 := `%LOCALAPPDATA%`、系统实例 := `%ProgramData%`（对齐 Unix 用户/系统分层）（D9） |
| 运行时目录 | `$XDG_RUNTIME_DIR`（0700） | 无（内核对象即运行时位置，§5） |
| 运行时副本 | `conf/resguard.runtime.toml` | **语义完全不变**（同目录派生、写回只写副本） |
| 目录取法 | 环境变量 + libc | **环境变量**（`ProgramData`/`APPDATA`/`LOCALAPPDATA`），缺失报错不猜（真机确认：服务账户下变量完整性） |
| 权限代码 | PermissionsExt 0700/0600/0644 | no-op（ACL 继承）；收敛到 config_write.rs 一处 cfg |
| 原子写回 | temp + fsync + rename | 同构（Windows `std::fs::rename` 为替换语义）；**目标被并发打开时的 sharing violation**：第一步不重试，走现有「写回失败保留旧值」事件语义，真机确认项 |
| 本地时区 | `localtime_r` | `SystemTimeToLocalTime`（windows-sys feature `Win32_System_Time`，名称已核实；函数签名实现时以 crate 源码为准） |

- README 默认值测试（空文件给 README 默认值）平台化：期望值按 cfg 分支，两分支与文档同源。
- `--config`、cwd 逐级向上（先副本后模板、先校验后复制）、XDG→用户→系统→默认 的查找链**顺序与语义不变**，只换平台候选路径。

## 7. 负载维持在第一步的行为（设计点 7）

**推荐：拒启**（D2）。平台规则进 `config::validate`（单一来源）：Windows 上 `control.enabled` 或 `memory.enabled` 为 true → `ConfigError { field: "control.enabled"/"memory.enabled", message: "Windows 第一步不支持负载维持，请把 <field> 设为 false" }`。

- 启动：拒绝（与「存在但非法拒启」同一路径）；热重载：拒绝并保留当前生效配置（既有语义）。
- API：`PUT /api/control` / `PUT /api/memory` 试图开启 → 400（字段 + 原因来自同一条 validate——与 CPU/内存目标越界同款）。**关闭类请求（false）合法照旧**。
- CLI：现状没有 CPU 开关的子命令（只有 `http` / `memory` / `cleanup` / `status` / `tui`），CPU 目标的运行时修改只能走 API 与面板；`resguard memory on` 照常请求，由 daemon 400 报错（CLI 不复制校验逻辑——现状一致）；TUI/网页：status 应答新增**只读平台能力字段**（如 `"platform": {"os": "windows", "maintenance": "unsupported"}`），TUI 与网页据此显示「Windows 第一步：负载维持不可用」并禁用开关控件；Linux/macOS 该字段表明可用，控件行为不变。
- **理由**（既有保守风格）：静默降级（强制关闭 + 告警）使「配置写着 enabled=true」与实际行为不一致，违背诚实原则；拒启把矛盾留在启动时一眼可见。**后果**：内置默认 `control.enabled = true` → Windows 零配置直启（无配置文件时）会拒启，错误信息给出改法；仓库 `conf/` 两份模板均 off，不受影响。文档写明。
- 磁盘/CPU 事件等既有功能不受影响；采样、存储、面板全正常。

## 8. 测试策略（设计点 8）

- **tests/support 平台化**：`Daemon::stop` = Unix SIGTERM / Windows `CTRL_BREAK_EVENT` + `CREATE_NEW_PROCESS_GROUP`（`GenerateConsoleCtrlEvent`；Windows runner 上须验证可行——D11）；`hang_up` 仅 unix；`XDG_RUNTIME_DIR` 注入仅 unix，Windows 注入 `RESGUARD_RUNTIME_BASE`。
- **门控清单**（`#[cfg(unix)]`，理由：验证的是 Unix 平台机制本身，Windows 无对应物，强行抽象 = 测假实现）：worker.rs（负载维持子系统）、e2e（Linux 容器语义）、packaging（systemd 单元）、daemon_reload 的 SIGHUP 专项、一切直接依赖 /proc 或 libc 信号的用例。**平台中立集成测试**（cli、commands、daemon 基本流程、tui、web、zero_config、config 系列）两平台都跑。
- **Windows 单测**（`#[cfg(windows)]`，在 Windows runner 上执行）：采样器各核求和与 `GetSystemTimes` 聚合对拍（stride 判定）、GlobalMemoryStatusEx 合理性、锁的 AlreadyRunning、管道端到端（同会话）、CLI 子命令、config 校验平台规则。服务 install/uninstall 在 runner（管理员）可跑；**服务启动后的稳态行为**仍属真机。
- **覆盖率与容器 e2e 留 Linux**（llvm-cov 与容器测试按 Linux 工具链既定流程；Windows 上覆盖率工具链不引入——YAGNI）。
- Linux/macOS 零回归门：每个重构任务提交前全量 `cargo test --workspace` 通过。

## 9. 文档同步（设计点 9）

实现轮最后一个任务统一做（本规格轮只加导航行）：

| 文件 | 改什么 |
| --- | --- |
| `README.md` | 平台支持表（Windows：第一步只读监控+服务化）；阶段表（Windows 从 Phase 3 提前拆出，第一步行、第二步占位） |
| `docs/DEVELOPMENT.md` | 跨平台节加 Windows（构建/测试/CI 作业）；服务安装说明（install/start/stop/uninstall、Event Log、故障恢复）；FAQ 补 Windows 差异（无 SIGHUP、拒启规则） |
| `docs/architecture.md` | §1 通道、§5 生命周期（信号/服务）、§7 降级（Windows 行）、§8 仓库布局 |
| 总览 §9 路线图 | Windows 行改写：第一步（条目 12）与第二步占位（条目 13） |
| `docs/README.md` | 导航行与本规格/计划 |

## 10. 前瞻：第二步（负载维持）的接入点

本轮接口不为第二步堵死，但**不写第二步代码**：

1. `load/windows.rs` 的 LoadManager 桩：第二步在此实现真管理器。既有映射：Job Object（kill-on-job-close ≈ `prctl(PDEATHSIG)`）、优先级类别 ≈ `nice`、`VirtualAlloc/VirtualFree` ≈ mmap、`GetThreadTimes` ≈ `CLOCK_THREAD_CPUTIME_ID`、Job 内存限制 ≈ oom_score_adj、**stdin 心跳已是跨平台**（cpu_worker 的通道语义平移）。桩在第二步前的行为：零命令成功、非零报错走既有重试事件。
2. `resguard worker --role …` 在 Windows：明确报「本平台暂不支持负载维持」并以安装期失败码退出（不触碰 load 内部）；`Command::Worker`/`WorkerRole` 类型保留（协议面不变）。
3. collector/windows.rs 的 CpuTimes 语义映射已按控制层需要填齐（nice 等为 0），第二步加控制逻辑不改采样语义。
4. status 平台能力字段（§7）：第二步把 `maintenance` 置为可用即全线解锁，前端零改动。

## 11. 「CI 可验」与「须真机」两类清单

**CI 可验（Windows runner）**：

- 编译（build/clippy）全 workspace；Linux 侧既有测试零回归（ubuntu 作业）。
- `#[cfg(windows)]` 单测：采样（含 GetSystemTimes 对拍与 stride 判定）、内存、锁、管道端到端（同会话）、config 校验平台规则、CLI。
- 平台中立集成测试全量（cli/commands/daemon/tui/web/zero_config/config）。
- 服务 install/uninstall（runner 为管理员）；`service run` 之外的子命令行为。

**须真机（合并前一次，用户提供的机器/虚拟机）**：

1. 跨会话管道互达：服务（会话 0）↔ 用户会话客户端、SID 后缀管道两侧一致。
2. 服务全流程：install → 启动 → 稳态（Event Log 有事件、写回目标正确）→ stop → uninstall → 开机自启。
3. 采样数值抽查（任务管理器对照 CPU/内存）；>64 逻辑核/处理器组（如机器具备）。
4. 面板体验：TUI 在 Windows 终端、网页经浏览器；`resguard status` 前台命令。
5. 原子写回在目标被并发打开时的表现（sharing violation 实况）；服务账户下环境变量完整性。

## 12. 待裁定事项（D 列表，均附推荐）

| # | 事项 | 推荐 | 理由/备选 |
| --- | --- | --- | --- |
| D1 | Mac 上 `rustup target add x86_64-pc-windows-msvc`（`cargo check` 冒烟） | 授权 | 工具链状态变更需明示；不加则 Mac 无任何编译反馈 |
| D2 | Windows 上维持开关开着的行为 | **拒启** | 与「存在但非法拒启」同风格；备选强制关+告警（语义不一致风险） |
| D3 | loadavg 语义 | 常量 0.0 + 文档说明 | 不造合成 EWMA（诚实 > 好看）；备选不提供字段（改协议，不值） |
| D4 | 单实例锁 | 命名互斥量 `Global\` 前缀 | 会话命名空间规则已核实；备选 LockFileEx（文件残留/DACL 代码量） |
| D5 | 服务日志去向 | Windows Event Log | 服务标准；备选文件日志（轮转问题自负） |
| D6 | 管道命名与 ACL | `\\.\pipe\resguard[-<SID>]` + 显式 SDDL 白名单 + REJECT_REMOTE_CLIENTS | 默认 DACL 给 Everyone 读，收紧为白名单 |
| D7 | 产物命名与上传 | `resguard-windows-amd64.exe`，CI artifact（不发布） | 与 linux 产物命名对齐；真机复核需要 artifact |
| D8 | 无 SIGHUP | 热重载仅文件监听 | Windows 无对应信号，唯一可行；文档写明 |
| D9 | store.path Windows 默认 | `~/resguard/history.db`；`~` := %LOCALAPPDATA%（用户）/%ProgramData%（系统） | 对齐 Unix 分层；备选 %APPDATA%（与配置目录混层，不如 LOCALAPPDATA 语义对） |
| D10 | 服务故障恢复 | failure actions restart, delay 2s | 对齐 systemd `Restart=always`/`RestartSec=2` |
| D11 | 集成测试停止方式 | `CTRL_BREAK_EVENT` + 新进程组 | CI 上验证；失败则退 `kill` 进程句柄方案（实现时按实测定） |
| D12 | `service install` 预检失败 | 拒绝安装并报原因 | 装一个起不来的服务只会把矛盾推迟到 SCM 日志里 |

## 13. 不做什么

第二步的一切代码（Windows 的 worker/holder/孤儿清理/控制环路实现）；Go 重写；Server 2012/2012 R2；MSI/安装包（exe + 文档足够）；`/metrics`（条目 15 排队中，另行设计）；Event Log 消息的英文文案（事件文案维持现有中文一致性）；Mac 上的完整交叉测试（只做 `cargo check` 冒烟，若构建脚本可行）。

## 14. 与既有规格的关系

- 总览 §5「平台边界」原「Linux 与 macOS」表述由本规格扩为三平台（Windows 第一步）；总览 §9 Phase 3 的「Windows 支持」拆出。
- collector、config、API、daemon 各模块既有行为在 Linux/macOS 上**零变更**；所有 Windows 行为为新增分支。
- 未验证项汇总见 §1（Mac 构建脚本）、§3（stride、>64 核）、§4（跨会话实况、管道枚举）、§5（Event Log 源注册）、§6（sharing violation、服务账户环境变量）、§8（CTRL_BREAK 停止）——均已标注于各节。
