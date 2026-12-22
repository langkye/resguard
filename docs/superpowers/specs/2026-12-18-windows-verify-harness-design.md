# Windows 真机验证程序 设计规格

> 本文是 2026-12-18 的设计记录，当时流程为文档先行：用户审阅通过后另行安排实现。实现与 CI 验证均已完成。
> 上游：[Windows 移植第一步规格增量](2026-12-18-windows-step1-design.md)（下称「windows-step1 规格」）的 §11「须真机」清单；Windows 第一步实现收尾报告的风险 1–3。
> 定位：**独立验证程序**，默认报告模式——用户在真机跑出报告交开发侧分析；直连模式仅作疑难时升级手段（§10）。本程序不修改产品代码；它暴露的问题走单独的修复提交。

## 0. 目标与非目标

目标：把 windows-step1 规格 §11 的「须真机」清单变成一台 Windows 10+/Server 2016+ 机器上**一次运行、一份报告**：逐项 pass/fail/skip/blocked、失败自动取证、人工项只留 2–3 条。CI 的 Windows 作业顺带跑它的 ci-tier 冒烟，保证用户拿到手就能跑（完成标准：程序入仓 + CI 跑通 ci-tier 冒烟 + runner 产出样例报告 + 用户在真机产出报告交开发侧复核）。

非目标见 §13。

## 1. 形态：PowerShell 5.1 脚本目录（取舍与理由）

**推荐：单目录 PowerShell 脚本** `scripts/windows-verify/`（`verify.ps1` + `lib/*.psm1` 模块），不是独立 Rust bin crate。

| 维度 | PowerShell 5.1 脚本 | Rust bin crate |
|---|---|---|
| 目标机准备 | Win10+/Server 2016+ 自带 5.1，解 zip 即跑（用户已定「PowerShell 5.1 在线可作默认假设」） | 要拿 artifact 里的第二个 exe；版本错配时还得重发 |
| 提权前可审计性 | **明文**：用户以管理员运行前可以先通读 | 黑盒：提权运行未审计的二进制 |
| 诊断面 | 事件日志（`Get-WinEvent`）、SCM（`Get-CimInstance Win32_Service`）、ACL（`Get-Acl`）、计数器（CIM 类）都是原生 cmdlet | 每一样都要子进程调 `powershell`/`sc.exe` 再解析**本地化文本**输出，两层字符串处理 |
| 真机迭代速度 | 文本补丁、分钟级重跑；直连排障时开发侧可直接改脚本 | 每个修复要重编译、重分发 artifact |
| 新增依赖 | 零（`Compress-Archive`、`Read-Host -AsSecureString`、`Get-CimInstance` 都是系统自带） | 要加 crate（zip、口令输入），超出产品代码既有的 windows-sys/windows-service 依赖范围，须先停下评审 |
| 类型安全/测试 | 无编译期检查；靠 `-SelfTest`（纯函数单测）+ CI 在 **powershell.exe 5.1** 下冒烟兜底（§9） | cargo test/clippy 全套；但被测的「glue」逻辑多半是进程编排，单测价值有限 |
| 仓库一致性 | 脚本不进 cargo llvm-cov 覆盖率口径——**验证工具不是产品代码**，测试策略=SelfTest+CI 冒烟，规格写明 | 与仓库语言一致 |

决定性理由：这个程序的本体是「Windows 诊断面的进程编排」，恰好是 PowerShell 的主场；而它必须被**用户在提权前审计、在零安装目标机上开箱即跑、在真机上被快速修补**——三条都是脚本赢。Rust 的类型安全在这个任务里买不到多少东西（没有算法，只有编排与比对）。

代价与对策（写死，不是口头承诺）：
- PS 5.1 兼容性：CI windows 作业用 `powershell.exe`（5.1）跑 `-SelfTest` 与 ci-tier 冒烟——每次推送都在验证「5.1 能解析、5.1 能跑通」；`pwsh`（7）语义差异不进入我们的代码路径。
- 中文与编码：所有 `.ps1`/`.psm1` 一律 **UTF-8 with BOM**（5.1 无 BOM 时把中文注释按 ANSI 解码，可能破坏 token 化）；CI 冒烟本身就是守卫。
- 语言陷阱（5.1 无 `??`/三元/`ConvertFrom-Json -AsHashtable` 等）：编码规则进实现计划——只用 5.1 语法子集；SelfTest 覆盖纯函数。

## 2. 运行方式与参数

```
powershell.exe -NoProfile -ExecutionPolicy Bypass -File verify.ps1 [参数]
```

| 参数 | 缺省 | 说明 |
|---|---|---|
| `-Exe <path>` | 自动探测：`<脚本目录>`、`<脚本目录>\..`、PATH | 被测 `resguard.exe`；找不到→全部检查 blocked（原因明确） |
| `-Tier <ci\|full>` | `full` | `ci`=CI 冒烟子集（§3 的 ci-tier 项）；`full`=当前环境能跑的全部 |
| `-SecondAccount <name>` | 无 | 跨会话检查的第二本地账号（**可选**；不提供→相关子项 skip，原因「未提供第二账号」）；程序**不创建账号** |
| `-Commit <sha>` | 解析 sidecar | 版本指纹的 commit 兜底来源（§9） |
| `-OutputDir <path>` | `.\resguard-verify-<yyyyMMdd-HHmmss>` | 报告目录 |
| `-BootCheck` | 关 | 开机自启两步法的第二步：只查不装（§7） |
| `-SelfTest` | 关 | 纯函数自测（CI 跑；跑完即退，不做真机检查） |
| `-Mode <Report\|Direct>` | `Report` | `Direct`=直连契约（§10）：非交互、JSONL 进度到 stdout、**永不提示口令** |
| `-KeepFiles` | 关 | 调试用：保留临时工作目录（默认一律清理） |

交互约束：口令只在**交互控制台**提示（§4.4）；`Report` 模式 + 非交互控制台时，需要提示的检查项自动 blocked（原因写明）；`Direct` 模式一律不提示。

## 3. 检查项清单（逐条映射 windows-step1 规格 §11）

结果的 tier 标注：**ci**=CI runner 能跑（windows 冒烟跑它）；**real**=只在真机/人工条件下有意义。每条注明对应 §11 条目。

### C0 被测物与前置（§11 之外的前置组，全部 ci+real）

| ID | 检查 | 通过判据 |
|---|---|---|
| C0a | exe 存在、SHA-256 计算并记录 | 文件可读、哈希 64 位十六进制入报告 |
| C0b | 版本探测：`resguard version` 输出 | 含 `CARGO_PKG_VERSION` 形态（如 `resguard 0.1.0`）；记录 `commit` 与 `commit_source`（sidecar/参数/none） |
| C0c | 完整性：sidecar 存在时核对哈希 | 登记值==计算值（mismatch=fail，属分发完整性问题）；无 sidecar→skip（原因） |
| C0d | 环境前置：管理员？会话 id？交互控制台？ | 只记录不判；据此把服务组（C2/C5c）与跨会话（C1c–C1e）置 blocked 并写明缺哪个前置 |

### C1 跨会话管道（§11-1）

| ID | 检查 | tier | 判据 |
|---|---|---|---|
| C1a | 服务实例管道 `\\.\pipe\resguard` 在服务 RUNNING 时存在；ACL 采证（SDDL/owner/ACE） | ci | 管道存在；ACL 记录入 evidence（**是否符合设计不判死**——见 D3） |
| C1b | 提升后的用户会话客户端 `resguard status --json` ↔ 服务实例互达 | ci | 返回解析成功的 StatusResponse 且含 platform.os=windows |
| C1c | 第二账号自己的用户实例：以该账号起前台 daemon → 出现 `\\.\pipe\resguard-<该账号 SID>` → 该账号 `status --json` 返回**它自己实例**的数据（配置里放标记 target_cpu 区分） | real | SID 后缀管道两侧一致；标记值命中 |
| C1d | 第二账号（非管理员）→ 系统管道：按 windows-step1 规格 §4 的 DACL 设计，预期「拒绝且报错清晰、不悬挂」（CLI 退出码非 0、文案含「连不上守护进程」语义） | real | 按 D3 裁定判；实测行为与 ACL 原文入 evidence |
| C1e | 第二账号**真实交互登录**（RDP/切用户）跑 `resguard status` | real（人工） | manual-checks.md 项 |

前置不足（无第二账号/非交互无法提示口令/程序自身在会话 0）：对应项 blocked，原因写明缺什么。

### C2 服务生命周期（§11-2，全部 ci）

前置护栏：SCM 里已有 `resguard` 服务（非本程序安装）→ **C2 整组 blocked**（原因「机器上已有 resguard 服务，避免覆盖，可先 `resguard service uninstall`」）；程序结束时恢复原状（§7.2）。

| ID | 检查 | 判据 |
|---|---|---|
| C2a | `service install --config <harness 配置>` 后 SCM 注册正确 | 服务存在、StartMode=Auto、PathName=exe+`service run --config <绝对路径>`、StartName=LocalSystem |
| C2b | `service start` → RUNNING | 有界等待（≤30 秒）内 RUNNING、进程镜像==被测 exe |
| C2c | 稳态：`status --json` 有快照 | 有 Snapshot 字段且两次采样 uptime 递增 |
| C2d | Event Log 有事件 | Application 里 ProviderName=ResGuard 的事件 ≥1（运行窗口内） |
| C2e | 事件可读（无「找不到事件描述」噪声） | 渲染后 Message（去空白）== 事件第一条插入字符串（语言中立判据）；事件源注册与消息模板已落地（服务安装注册经典事件源、exe 内嵌 `%1` 模板），CI 实测 pass |
| C2f | 写回目标正确 | 经服务实例 `http off`（先 on）→ binPath 里那份配置变更、文件其余内容字节保持、其他候选路径（用户目录/系统目录）不动 |
| C2g | `service stop` → STOPPED | ≤10 秒（与 STOP_WAIT 一致）内 STOPPED、管道消失 |
| C2h | `service uninstall` → 查无 | SCM 查询返回不存在 |
| C2i | 故障恢复（**清单外顺带项**，对齐 windows-step1 规格 D10；保留与否见 D5） | `Stop-Process` 杀服务进程 → SCM 在重启延迟（2s）+启动余量内拉起新 PID |
| C2j | 开机自启（两步法，§7.3） | `-BootCheck`：服务存在且 Auto、RUNNING、服务进程启动时间在系统 LastBootUpTime 后 ~2 分钟内 |

### C3 采样抽查（§11-3）

| ID | 检查 | tier | 判据 |
|---|---|---|---|
| C3a | CPU 对照：已知负载两阶段（§6） | ci | 两阶段 daemon 均值 vs 计数器区间均值的绝对差 ≤ 5 个百分点 |
| C3b | 每核向量 | ci | `cpu_cores.len()` == `NumberOfLogicalProcessors`；每核平均绝对差 ≤ 8 个百分点（观测值随报告）；>64 核/多处理器组如实记录 |
| C3c | 内存对照 | ci | `mem_total` 差 ≤1%；`mem_available` 差 ≤ max(3% 总量, 300 MB) |
| C3d | 页面文件对照 | ci | `swap_total` 差 ≤1%、`swap_used` 差 ≤ max(10% 总量, 256 MB)；无页面文件→skip（原因） |
| C3e | 任务管理器人工对照 | real（人工） | manual-checks.md：写明任务管理器 CPU% 是 utility 口径、轻载/睿频下与 time 口径有偏差属正常 |

### C4 面板（§11-4）

| ID | 检查 | tier | 判据 |
|---|---|---|---|
| C4a | `resguard status` 文本前台命令 | ci | 退出 0、含时间窗/目标等关键字段 |
| C4b | `status --json` 可解析、含只读 platform 字段 | ci | JSON 解析成功、`platform.os=="windows"`、`platform.maintenance=="unsupported"` |
| C4c | 网页经**服务实例** HTTP：GET `/` 带 CSP、`/api/status` JSON、页面引用的每个静态资源 200+正确 content-type | ci | 与仓库 `tests/web.rs` 的判据同口径，但走的是服务进程（会话 0 里绑端口） |
| C4d | 网页视觉（浏览器打开：瓦片/图表渲染、三组开关带「Windows 第一步：负载维持不可用」标记、无控制台报错） | real（人工） | manual-checks.md |
| C4e | TUI 在 Windows 终端（布局、中文、q 退出后终端状态还原） | real（人工） | manual-checks.md（CI 已有管道拒绝用例兜底） |

### C5 文件与账户环境（§11-5）

| ID | 检查 | tier | 判据 |
|---|---|---|---|
| C5a | 原子写 sharing violation 实况 | ci | 占住配置文件（`FileShare.Read`）→ 发写回 → 请求不悬挂、应答新生效值 + overridden=true、文件字节不变、事件有失败记录；释放句柄 → 再写回 → 落盘、overridden 清；配置目录残留临时文件列进 evidence |
| C5b | 服务账户 store 默认路径 | ci | harness 配置**不含** `[store] path` → 服务实例默认 `~`→`%ProgramData%\resguard\history.db` 落对位置、`store_degraded==false` |
| C5c | 服务经 %ProgramData% 找系统级配置 | ci | 仅当 `%ProgramData%\resguard\config.toml` **不存在**时：放一份带标记值（`target_cpu = 37`）的配置 + 不带 `--config` 安装 → `status.control.target_cpu==37`（证明服务进程内 ProgramData 解析），结束删除；已存在→skip（不改用户的真实配置、也不拿它跑） |
| C5d | 服务账户环境原始取证（**仅诊断**） | ci | 仅当 C5b/C5c fail 才跑：一次性计划任务以 SYSTEM 跑 `cmd /c set` 存 evidence，跑完删除；不参与判定 |

## 4. 报告契约（开发侧复核的依据）

### 4.1 report.json 结构（`schema_version: 1`）

```jsonc
{
  "schema_version": 1,
  "harness":  { "name": "resguard-windows-verify", "version": "<脚本版本>",
                "mode": "report", "tier": "full", "started_at": "<UTC ISO8601>",
                "finished_at": "...", "duration_s": 0 },
  "environment": { "os": { "caption": "...", "version": "10.0.19045", "build": 19045,
                            "ubr": 3086, "product_type": "Workstation" },
                   "is_admin": true, "session_id": 1, "is_interactive": true,
                   "powershell": { "edition": "Desktop", "version": "5.1.19041.1682" },
                   "culture": "zh-CN", "logical_processors": 8,
                   "total_physical_memory_bytes": 0, "hostname": "..." },
  "subject": { "exe_path": "...", "exe_sha256": "<64hex>", "file_size_bytes": 0,
               "version_output": "resguard 0.1.0", "version": "0.1.0",
               "commit": "<40hex 或 null>", "commit_source": "sidecar|parameter|none" },
  "summary": { "pass": 0, "fail": 0, "skip": 0, "blocked": 0, "total": 0,
               "verdict": "pass|pass_with_skips|fail|inconclusive" },
  "checks": [ { "id": "C2b", "title": "...", "spec_ref": "§11-2", "tier": "ci",
                "status": "pass", "reason": "<skip/blocked 必填；fail 时一句话结论>",
                "detail": "...", "measurements": {},
                "evidence": ["evidence/C2b-sc.txt"], "started_at": "...", "duration_ms": 0 } ],
  "manual_checks": [ { "id": "M1", "title": "...", "how": "...", "expect": "..." } ],
  "evidence_index": [ { "file": "evidence/...", "bytes": 0, "truncated": false } ]
}
```

### 4.2 结果枚举与判定

- **pass**：期望满足。
- **fail**：期望不满足（产品缺陷或分发问题；自动取证，见 4.3）。
- **skip**：本轮有意不跑（tier 过滤不适用/未提供第二账号/`-BootCheck` 未到条件/用户真实配置在场不碰）——**原因必填**。
- **blocked**：想跑但前置不满足（非管理员/非交互控制台/前置检查失败/已有同名服务）——**原因必填**，依赖失败的写明依赖哪条。
- 依赖链：前置失败时，依赖它的后续项一律 blocked（引用前置），**不重复计 fail**——一个根因只在它自己的检查项上计失败。
- **verdict 推导**：有 fail→`fail`；无 fail 且全 pass→`pass`；无 fail 但有 skip/blocked 且 ≥1 pass→`pass_with_skips`；无 pass 也无 fail→`inconclusive`。
- 退出码：0=verdict 无 fail（含「fail 但全在 `-KnownFail` 已知集」的情形，见 §12 D4 的裁定）；1=有 fail（至少一个不在已知集）；2=程序自身故障（报告仍尽力写出）。

### 4.3 失败自动取证

任何 fail 必带证据；blocked 尽量带。固定清单（全部存 `evidence/`，文件名带检查 ID）：

| 证据 | 来源 |
|---|---|
| 服务状态 | `Get-CimInstance Win32_Service -Filter "Name='resguard'"` + `sc.exe query resguard` + `sc.exe qc resguard` 原文 |
| 事件日志 | `Get-WinEvent` Application（ProviderName=ResGuard，窗口内）+ System 里 SCM 对 resguard 的 7000/7009/7011/7023/7024/7031/7034 类事件，TimeCreated/Id/Level/Message 原文 |
| 管道与 ACL | `\\.\pipe\` 下 `resguard*` 清单；每条 Get-Acl 的 SDDL/owner/ACE |
| 进程 | Win32_Process 过滤 resguard.exe：PID/PPID/SessionId/CommandLine/CreationDate |
| daemon 日志 | 服务模式=Event Log（上面已采）；前台模式=harness 起进程时重定向的 stderr 文件；`/api/events` 原文 |
| 配置文件 | harness 用的配置原文 + 写回前后哈希与内容 |
| harness 自己的日志 | 时间戳步骤日志 `evidence/harness.log`（总是有） |

### 4.4 脱敏与口令处理（硬要求）

- 口令**只在控制台提示**：`Read-Host -AsSecureString`（不回显）；转 PSCredential 只发生在内存；用完 `Marshal.ZeroFreeBSTR` 清零。
- 口令**不经**：命令行参数（进程/历史可见）、环境变量、文件、日志、报告、evidence、JSONL 流。第二账号口令变量只存在于单个函数作用域。
- 报告含主机名、账号名与 SID（分析需要：管道名带 SID）；不含口令。README 里写明这条隐私边界。
- 程序不用 `Start-Transcript`；evidence 只写入显式构造的字符串。

### 4.5 report.md（人读摘要）

≤150 行：头部（subject+environment 指纹、verdict+计数表）→ 检查表（id/标题/tier/status/一句话原因）→ fail 项细节+首条证据摘录 → manual_checks 列表 → 「下一步」（如 boot 两步法怎么做）。

## 5. 产物布局与体积预算

```
resguard-verify-<时间戳>/
├── report.json            机器可读
├── report.md              人读摘要
├── manual-checks.md       需用户过目的 2–3 项（M1 任务管理器、M2 网页视觉、M3 TUI；条件性追加 M4 boot 重启步）
├── manual-config.toml     给人工项用的现成配置（http 固定回环端口、维持全关）
└── evidence/              原始输出
```

- 单文件截断：**头 256 KB**，`evidence_index` 标 `truncated:true`+原始大小；总数 ≤15 个文件、目录总预算 **≤4 MB**；最终 zip 目标 **<5 MB**（聊天附件可收）。
- zip 名：`resguard-verify-<时间戳>-<verdict>.zip`（`Compress-Archive`）。

## 6. 采样对照方法（C3 详细）

**参考系 = 系统性能计数器，语言中立，独立于我们自己的解析代码**：`Get-CimInstance Win32_PerfRawData_*`（WMI/CIM 类名与属性名不本地化；`Get-Counter` 的计数器路径在中文 Windows 上会本地化——**不用**）。CPU 用原始累计值两拍差分：`%busy = 100 × (1 − ΔPercentProcessorTime / ΔPercentProcessorTime_Base)`（PERF_100NSEC_TIMER_INV 官方公式）；SelfTest 用合成原始值单测这段公式。

流程（每个窗口）：
1. 读计数器基准（整机 `_Total` 与各核实例原始值）。
2. （负载阶段）起 `n = min(⌈逻辑核数/2⌉, 16)` 个 busy-loop PowerShell 进程（`-PassThru` 记录句柄）。
3. 窗口 ≥12 秒（静默阶段 ≥6 秒）；期间以 ~1 秒节拍轮询 `resguard status --json`，收集 Snapshot（`cpu_total`、`cpu_cores[]`）。
4. 窗口尾再读计数器；daemon 侧取窗口**内**的样本求均值（首尾各留 1 秒余量避边界）。
5. 比对：C3a/C3b 判据见 §3；原始差分值、两侧均值、差值全部进 `measurements`。

内存/页面文件：成对读（计数器→daemon→计数器夹逼），daemon 值落在两侧读数区间±容差内判过；来源：`Win32_OperatingSystem.TotalVisibleMemorySize/FreePhysicalMemory`、`Win32_PageFileUsage.AllocatedBaseSize/CurrentUsage`（MB 换算）。

busy-loop 进程：恒 `finally` 终止；不打 CPU 亲和；上限 16 个、时长 ≤15 秒；负载阶段开始前控制台预告一行。

## 7. 服务生命周期方法（C2 详细）

### 7.1 护栏
- 安装前查 SCM：已有 `resguard` → C2 组 blocked（§3）。
- harness 自己的配置文件放临时工作目录（`[control] enabled=false` + `[memory] enabled=false` + `[api] http 开、固定回环端口`——**平台规则两开关必须显式 false**，否则按 windows-step1 规格 §7 默认启用而拒绝启动）。

### 7.2 清理不变量（硬要求）
- 程序维护「本程序创建的路径」登记表；结束时（含失败路径，`finally`）只删自己创建的：服务 uninstall、临时目录、C5c 的系统级配置文件、C5b 触碰的默认 store 文件（**运行前已存在的一律不动**，登记表只记新建的）。
- 意外中断的残留：下次运行开头检测并如实报告（不自动清别人可能还在用的东西；C2a 的安装前置已挡住服务残留）。

### 7.3 开机自启两步法
程序本身不要求重启。流程：C2 全绿后报告里给出手动步——用户自行 `resguard service install --config <manual-config.toml>` 并重启；重启后跑 `verify.ps1 -BootCheck`，程序自动判 C2j 三条件（存在+Auto、RUNNING、进程启动时刻∈[LastBootUpTime, LastBootUpTime+2min]），产出独立小报告（同 schema、只有这一项），由用户交开发侧。没跑过 → 主报告里 C2j=skip（原因「两步法的重启步未做」）。

## 8. 跨会话与第二账号方法（C1 详细）

- 程序自检会话：`GetCurrentProcess().SessionId` 与 `[Environment]::UserInteractive`；会话 0（SSH/服务宿主）→ C1c/C1d blocked（原因「本进程无交互桌面，请在交互登录的桌面里跑」）。
- 第二账号：`Get-LocalUser` 验存在与启用；记录其 SID（管道后缀要对照）。**不创建、不改、不删账号**。
- 以第二账号起前台 daemon：`Start-Process -Credential <PSCredential> -PassThru`（内部 CreateProcessWithLogonW，进程落在**当前交互会话**、新日志会话；与服务的会话 0 构成跨会话路径——如实描述，不冒充「该账号的桌面会话」）。口令流程见 §4.4。
- C1c 的「两侧一致」判据：以第二账号身份枚举 `\\.\pipe\` 前缀匹配 `resguard-<SID>`；其 `status --json` 的 `control.target_cpu` 命中它自己配置里的标记值（默认配置是 30，标记值用 44，区分「答话的是谁」）。
- C1d 的行为采证：CLI 退出码、stderr 文案、耗时（不悬挂）+ 系统管道 SDDL（§3 表内 D3）。

## 9. CI 集成与被测物指纹

- **CI 步**（windows 作业，`windows-latest`，全程 `powershell.exe`=5.1）：
  1. `verify.ps1 -SelfTest`（纯函数单测，失败即作业失败）；
  2. `verify.ps1 -Tier ci -Mode Report -OutputDir <RUNNER_TEMP>\resguard-verify -Commit $env:GITHUB_SHA`（ci-tier 冒烟 = 真装真卸服务、真跑采样对照——**这是 `service run` 在 CI 的首次真启**，首轮暴露产品 bug 属预期收益，如实记录）；
  3. `upload-artifact`：报告目录 → artifact `resguard-windows-verify-report`（用户可下载看样例）。
- **commit 指纹来源（D2）**：windows 作业 build 步后写 sidecar `resguard-windows-amd64.sha256`（内容：exe 的 SHA-256、commit=$GITHUB_SHA、run id）与 exe 一起上传；harness 侧解析顺序：`<exe>.sha256` sidecar → `-Commit` 参数 → none（如实标注）。sidecar 兼做 C0c 完整性核对。
- CI 上必然 skip/blocked 的项（第二账号类、boot、人工项）以 skip 落进样例报告——样例即「§11 映射全景图」，读者能看到每一条的去向。

## 10. 直连模式（升级手段）

同一程序、同一报告，差异只有呈现与交互契约：
- `-Mode Direct`：无提示（口令类检查直接 blocked，提示「请在交互会话用 Report 模式跑该项」）；进度以 **JSONL**（每完成一项输出一行事件 JSON）写到 stdout，供开发侧远程跟随；人类可读输出关闭。
- 前提（程序外，规格写明）：机器可达（SSH/PowerShell remoting）、管理员凭据、**用户明示授权**。传输、凭据、授权流程不在本程序范围。
- 定位：报告模式产出的问题需要现场加查时，开发侧用 Direct 模式远程复跑/取证；两模式报告可交并对比。

## 11. 安全边界

- 服务组与第二账号组需要管理员；非管理员时这些组 blocked，只读组（C1b 若有在跑的实例、C3 对已跑实例、C4a/b）照跑。
- 程序行为清单（写进 README，供提权前审计）：装/卸名为 `resguard` 的服务（仅当不存在）、写临时目录、可能写 `%ProgramData%\resguard\config.toml`（仅当不存在，结束删）、起 ≤16 个短命 busy-loop 进程、可选以第二账号起一个前台 daemon、失败取证时起一次性 SYSTEM 计划任务（C5d，跑完删）。
- 无网络出站调用；HTTP 只碰 127.0.0.1 上的被测实例。

## 12. D1–D10 裁定（用户 2026-12-18 审阅通过，全部按推荐执行）

| # | 事项 | 裁定 |
|---|---|---|
| D1 | 形态 | **PowerShell 5.1 脚本目录**（§1 取舍表） |
| D2 | commit 指纹 | **CI sidecar**（与 exe 同目录同名加 `.sha256` 后缀，如 `resguard-windows-amd64.exe.sha256`）+ `-Commit` 兜底；build.rs 嵌入否决 |
| D3 | 标准用户访问系统管道 | C1a/C1d 按 windows-step1 §4 DACL 设计判「拒绝且报错清晰」为 pass；「标准用户要不要只读访问」另立产品条目 |
| D4 | 事件可读项（C2e） | 设计期按 **fail** 记（诚实红驱动修复）；事件源注册与消息模板落地后 CI 实测 pass |
| D5 | 故障恢复 C2i（清单外顺带项） | **保留** |
| D6 | 服务账户环境取证 C5d | **接受**：一次性 SYSTEM 计划任务，仅失败取证、跑完删 |
| D7 | 证据截断 | 单文件 256 KB、目录 ≤4 MB、zip <5 MB |
| D8 | 被测实例 HTTP 端口 | 随机回环高位端口 20000–40000（起前探测空闲） |
| D9 | 直连 JSONL 进度流 | **要** |
| D10 | 本机不装 PowerShell 7 | **不装**，纯函数自测走 CI（复核建议 2：ci.yml 加 workflow_dispatch 触发的 SelfTest 快速通道，缩短纯函数迭代反馈环） |

复核时一并采纳的两处修正：
- 复核建议 1：CI 里 exe 与 sidecar **同目录同名单**（build 步把 exe 重命名到仓库根 `resguard-windows-amd64.exe`，sidecar 就写在它旁边），`-Exe` 显式指到该路径，避免 C0 探测误报全 blocked。
- C5c 判据修正（实现前读 `service.rs` 的发现）：不带 `--config` 安装时，install 预检就把系统配置路径写死进 binPath，服务进程内不再查找——所以 C5c 证明的是「**安装预检**的 %ProgramData% 解析 + 文档化默认路径契约」；**服务进程内**的环境完整性由 C5b 证明（store 默认 `~`→`%ProgramData%\resguard\history.db` 在服务进程内解析）。

## 13. 非目标

- 不实现远程传输/授权流程（§10 前提在程序外）。
- 不做常驻 agent/守护式监控。
- 不测 Unix（Linux/macOS 的对应验证已有 CI 与人工轮）。
- 不修改产品代码；发现的缺陷（包括 CI 冒烟首轮可能暴露的 `service run` 问题）走单独的修复提交。
- Event Log 源注册不归本程序做——已由产品侧完成（服务安装注册、卸载注销，EventMessageFile 指向被测 exe）；本程序的 C2e 只如实反映现状。
- 不做多机并发调度；一次一台机器、一份报告。

## 14. 风险与未验证项

| # | 风险/未验证 | 对策 |
|---|---|---|
| R1 | `Get-Acl` 对 `\\.\pipe\` 设备路径的可用性未在 Windows 实测 | 未验证项；备选 `Add-Type` P/Invoke（`CreateFile(READ_CONTROL)`+`GetSecurityInfo`+`ConvertSecurityDescriptorToStringSecurityDescriptor`），CI 冒烟首跑即验证 |
| R2 | CIM 性能原始类在硬化服务器可能被禁（WMI Performance Adapter） | 查询失败→C3 各项 blocked 带诊断输出；PDH 本地化名回退**不做**，等真机数据再定（YAGNI） |
| R3 | GitHub runner 的会话交互性未知（runner 在哪个会话跑） | C0d 记录 session id 实证；C1b 若在会话 0 则 blocked 如实记录，并在报告中标注 |
| R4 | `service run` 首次在 CI 真启（此前只装/卸不启动） | 首轮可能暴露产品 bug——属收益；失败取证清单已备 |
| R5 | PS 5.1 中文 BOM/编码坑 | 全部脚本 UTF-8 with BOM；CI 冒烟即守卫 |
| R6 | busy 对照在共享 runner 上被邻居噪声干扰 | 容差 5 个百分点 + 静默阶段防呆判据；CI 噪声过大时真机复核（报告里的差值都带原始读数） |
| R7 | Windows Server 上 `Get-LocalUser`/计划任务/Compress-Archive 的行为差异 | 均为系统组件、Server 2016+ 在基线内；个别不可用→对应项 blocked 带原因 |
