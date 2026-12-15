# ResGuard 项目交接 — MacBook → Mac mini

- 落盘日期：2026-12-15
- 来源：MacBook 侧 ResGuard 项目交接报告（报告自述交接日期 2026-12-14）。原输出只存在于 Agent 会话中，未保存为文件；本文件是用户于 2026-12-15 在 Mac mini 接管会话中提供全文后的首次落盘。
- 转录说明：正文逐字保留，仅将原文中以制表符/缩进排版的表格还原为 Markdown 表格；技术内容、结论与状态未做任何改写。原报告建议的落盘路径为 `docs/handover/2026-12-14-macbook-to-mac-mini.md`，本文件按 2026-12-15「文档先行」任务指定的文件名落盘。另：落盘时已把本机绝对路径泛化为 `~/`，§9.2 的 Agent 记忆目录改为泛化写法（不含用户名），其余逐字保留。
- 关联：[设计审查摘要（2026-12-15）](../reviews/2026-12-15-design-review.md)、[文档导航](../README.md)

---

交接日期：2026-12-14
范围：只读状态恢复、Git 审计、既有审查成果整理。未重新审查、未修改文件、未执行 Git 写操作。

## 1. 项目概况

ResGuard（资源守望）是 Rust 实现的轻量守护进程，通过只创建和回收自身负载子进程，将机器 CPU、内存利用率维持在用户设定目标附近。

主要用途：

- 避免云主机因长期空闲被回收、降配或标记闲置。
- 保持机器"热"状态。
- 在指定利用率下长期运行并观察稳定性。

核心边界：

- 不限制、暂停或杀死外部进程。
- Linux 为部署目标，macOS 仅作开发环境。
- Phase 1 仅覆盖 CPU、内存；磁盘 IO、网络、告警等属于后续阶段。
- HTTP 仅绑定 127.0.0.1，本期不做远程访问和鉴权。
- 当前仓库只有设计文档，没有实现代码。

## 2. Git 基线及工作区状态

### 2.1 路径与引用

| 项目 | 实际状态 |
|---|---|
| 原始仓库 | `~/workspace/my/resguard` |
| 原始仓库分支 | `main` |
| 当前 Worktree | `~/orca/workspaces/resguard/rocket-resguard` |
| 当前分支 | `rocket-resguard` |
| HEAD | `763b5f280b64d55ebbe9da1af767dc61baea6f5d` |
| origin/main 本地跟踪引用 | 同一 SHA：`763b5f280b64d55ebbe9da1af767dc61baea6f5d` |
| 最新提交 | docs: ResGuard 产品说明、架构文档与设计规格 |

`git worktree list`：

```text
~/workspace/my/resguard                       763b5f2 [main]
~/orca/workspaces/resguard/rocket-resguard   763b5f2 [rocket-resguard]
```

### 2.2 工作区审计

| 检查项 | 结果 |
|---|---|
| 已修改未提交文件 | 无 |
| 已暂存未提交文件 | 无 |
| 未跟踪文件 | 无 |
| 已提交未推送内容 | 无 |
| 当前 Worktree 独有提交 | 无 |
| 当前 Worktree 状态 | clean |
| rocket-resguard upstream | 未显示上游分支；其 HEAD 与 origin/main 相同 |
| main / origin/main | 同步 |

因此：当前所有 Git 内成果均可通过远程仓库获取，不存在依赖 MacBook Worktree 才能保留的代码或文档。

## 3. 当前阶段

当前阶段仍为：

**设计文档已完成，等待用户书面审阅；尚未进入 writing-plans。**

注意：

- `docs/superpowers/specs/2026-12-14-resguard-design.md:4` 写有"状态：已确认，待实现"。
- 该字段是文档现状，不等于本轮独立审查、问题清单或拟议修订已获用户批准。
- 当前交接不构成设计批准。
- 未创建实现计划，未安装 Rust 环境，未编写实现代码。

## 4. 已完成成果

### 4.1 已进入 Git 并推送远程

以下文件均属于提交 `763b5f2`：

| 文件 | 内容 |
|---|---|
| README.md | 产品定位、特性、命令、配置示例、路线图、非目标 |
| docs/architecture.md | 模块划分、数据模型、SQLite 表结构、控制回路、生命周期、API、降级策略、构建发布 |
| docs/superpowers/specs/2026-12-14-resguard-design.md | 完整设计规格、技术选型、测试策略、分期、环境前置、决策记录 |
| .gitignore | Rust、SQLite、IDE、本地配置忽略规则 |
| LICENSE | MIT |

### 4.2 已完成但未形成仓库文件

- 一次独立只读设计审查。
- 设计一致性核对。
- Critical / High / Medium / Low 问题清单。
- writing-plans 准备度评估：约 85%。
- H1、H2 等拟议设计修订方向。
- 完整审查报告此前只输出在 Agent 会话中，未保存为项目文件。

## 5. 已确认设计决策

以下是设计文档记录的既定决策，不是本轮重新批准：

| 领域 | 决策 |
|---|---|
| 语言 | Rust；不采用 Go、C/Zig |
| 平台 | Linux 优先，macOS 开发支持 |
| 产品边界 | 只管理 ResGuard 自己的 worker/holder |
| 进程形态 | 单二进制、多子命令、守护进程集中 |
| 模块 | collector、controller、load、store、config、api、CLI/TUI |
| 控制对象 | Phase 1 为 CPU + 内存 |
| CPU 执行器 | busy-loop worker 池 |
| CPU 控制 | 死区 + 比例步进；above 连续 2 tick 才回收 |
| 增益估计 | worker_gain = EMA(load_worker / N) |
| 默认并发 | max_workers = min(ncpu, 4) |
| 内存执行器 | 单 holder，64 MB 匿名内存块，不 mlock |
| 内存安全 | oom_score_adj=1000；安全底线优先于目标 |
| 自身 CPU 上限 | 可选 cgroup v2 cpu.max；不可写时退回 nice 10 |
| 存储 | SQLite WAL、synchronous=NORMAL |
| 数据策略 | 1 秒采样；1 分钟聚合；原始数据保留 15 分钟；聚合默认保留 7 天 |
| 面板 | TUI、网页均为纯客户端 |
| 面板传输 | Unix socket 常驻；HTTP 可开关且仅回环 |
| 网页 | 静态 HTML + vendored uPlot，无 Node 构建链 |
| 配置 | TOML；SIGHUP 或文件监听热重载；非法配置保留旧值 |
| 生命周期 | systemd Type=simple、Restart=always；另有 --daemon 兜底 |
| 孤儿保护 | PR_SET_PDEATHSIG + 10 秒心跳；macOS 使用 kqueue |
| 构建 | cargo-zigbuild，静态 musl，x86_64/aarch64 |
| 测试重点 | controller 纯函数与仿真测试；store/load/e2e 分层 |

## 6. 独立设计审查报告

### 6.1 总体结论

设计整体质量较高：

- 产品目标和非目标清晰。
- 模块边界、依赖和数据流明确。
- "只操作自身进程"的安全边界在架构上成立。
- controller 设计为纯函数，便于仿真和单元测试。
- 存储降级、库损坏恢复、worker 异常、非法配置均有初步策略。
- 测试策略包含量化 e2e 验收。
- README、架构文档、设计规格之间未发现 Medium 以上矛盾。

主要缺口集中在：

- 低核数机器上的 CPU 控制量化振荡。
- holder 的 CPU 开销及指标会计口径。
- 若干生命周期、保留策略和实例保护细节。

审查结论：接近 writing-plans，但 H1、H2 应先定案，避免计划返工。

### 6.2 文档一致性

已核对一致的内容包括：

- max_workers=min(ncpu,4)。
- CPU/内存死区参数。
- safety_floor=12% 与恢复迟滞。
- oom_score_adj=1000。
- HTTP 仅回环。
- Phase 1 范围。
- mem_used = mem_total − MemAvailable 口径。
- e2e 的 25–35% 区间与默认 CPU 死区。
- SQLite、降采样和保留期设计。

发现的文档问题均为 Low：L0、L4、L5，详见下节。

## 7. 问题及风险清单

保留原审查编号和级别。所有问题目前均为已提出、未修订、未获本轮确认。

### Critical

无。

### High

**H1 — CPU 控制回路量化极限环**

来源：`docs/architecture.md:134-141`；设计规格 `:82-84`、`:151`

问题：单个 worker 增益约为 100/ncpu。在 1–2 核 VPS 上，一个 worker 的贡献可能达到 50–100%，明显大于默认死区。
例：2 核、目标 30%：0 worker 时低于目标，spawn 后约 50% 又高于目标，随后 kill，形成持续振荡。

影响：

- 无法稳定落入死区。
- 可能影响主要部署目标——小型云主机。
- 可能无法满足设计规格自定的 e2e"25–35% 占比 ≥90%"。
- 放大 events 表增长问题。

拟议方向：

- duty-cycle worker，提供分数容量；
- 或复用 cgroup cpu.max 做细粒度容量；
- 或明确接受振荡并限定适用核数。

状态：未选择方案，未修改文档。
writing-plans 前置：是。

**H2 — holder touch 开销与指标会计口径**

来源：`docs/architecture.md:70`、`:126-127`；`README.md:19`

问题："holder 稳态开销 ≈0"在大内存持有量下不成立。持续 touch 大内存会消耗 CPU 和内存带宽。
会计缺口：holder CPU 计入 cpu_total，但当前 load_worker 仅统计 CPU worker，因此 holder 开销可能被显示为"外部真实负载"。

影响：面板口径失真、README 特性声明可能失真、CPU 控制对外部负载的判断受干扰。

拟议方向：

- holder CPU 纳入自身负载统计；
- 降低 touch 频率；
- 修正架构文档和 README 声明。

状态：未批准、未修订。
writing-plans 前置：是。

### Medium

| 编号 | 来源 | 问题及拟议方向 | 状态 |
|---|---|---|---|
| M1 | docs/architecture.md:165、:205 | holder 被 OOM 杀或异常退出后，通用"下一 tick 补回"可能绕过 safety-floor 恢复迟滞。拟议：respawn 受 floor 状态门控，并明确 held 清零/恢复语义。 | 未定案 |
| M2 | docs/architecture.md:99-105、:113-115 | events 表没有保留策略；H1 振荡会放大增长。拟议：复用 retention_days，并增加行数上限。 | 未定案 |
| M3 | 设计规格 :101 | 无明确单实例保护；系统实例和用户实例可能使用不同 socket 路径并同时运行。拟议：规范路径上的 flock/pidfile。 | 未定案 |
| M4 | docs/architecture.md:156、:161-163 | holder 匿名页可能被 swap，held 账面与实际 RSS 脱钩。拟议：读取实际 RSS 校准，或明确 swap 部署要求。 | 未定案 |
| M5 | docs/architecture.md:156、:161-163 | 小内存机器上 64 MB 块可能大于内存死区，引起类似 H1 的量化振荡。拟议：自适应块尺寸或允许部分块。 | 未定案 |

M1–M5 均不单独构成 Critical；M1、M3 建议在计划前顺手定案，其余可进入计划任务。

### Low

| 编号 | 来源 | 问题 | 建议处理 |
|---|---|---|---|
| L0 | 设计规格 :4 | "已确认，待实现"与当前等待书面审阅的流程表述需对齐 | 用户确认文档状态 |
| L1 | 设计规格 :151 | e2e 未固定容器核数，低核环境可能因 H1 不稳定 | 计划中固定测试环境 |
| L2 | 架构文档 §4.2；规格 §3.2 | /proc/stat 两点差分首个采样点行为未定义 | 计划中明确跳过/初始化 |
| L3 | 设计规格 :127 | SIGHUP 与文件监听可能重复触发，未说明去抖 | 计划中处理 |
| L4 | docs/architecture.md:193 | PUT /api/control 的运行时修改是否持久化未定义 | 计划中明确 |
| L5 | 设计规格 :131；README.md:49 | --daemon 标志与 daemon 子命令命名/语义含糊 | 计划中澄清 CLI |
| L6 | docs/architecture.md:179 | systemd User、RuntimeDirectory、硬化细节未列 | 计划中补充 |
| L8 | 设计规格 :9 | 规避云厂商闲置判定可能涉及厂商 ToS | 用户知悉即可 |
| L9 | README.md:61-83 | 配置范围和跨字段校验规则未完整定义 | 计划中补充 |

## 8. 用户授权与确认状态

**已有明确授权**

- 上一轮：只读恢复项目上下文并开展独立设计审查。
- 本轮：只读 Git/工作区审计并输出交接报告。

**根据用户提供背景可确认的流程事实**

- 需求与设计方案讨论已完成。
- 设计文档已完成自审。
- 文档提交 `763b5f2` 已推送 origin/main。
- 后续主要执行入口将迁移到 Mac mini。

**尚未获得明确用户确认**

- 独立审查报告整体结论。
- H1 的具体解决方案。
- H2 的会计与 touch 策略修订。
- M1–M5 的处理方式。
- Low 项是否全部并入 writing-plans。
- 是否修改 spec、architecture、README。
- spec 状态字段是否代表用户正式批准当前设计。
- 是否进入 writing-plans。
- Rust/zig 等环境安装。
- 任何实现代码编写。

Agent 提出的建议、审查结论和 spec 自述均不得视为用户正式批准。

## 9. 未提交及未同步成果

### 9.1 分类

| 类别 | 成果 |
|---|---|
| 已进 Git 且可远程获取 | 三份设计文档、README、LICENSE、.gitignore |
| 仅保存在当前 Worktree | 无；Worktree clean，无独有提交 |
| 仅保存在 Agent 会话 | 上一轮完整独立设计审查报告；本轮交接报告在保存前也仅存在于会话输出 |
| 本地 Agent 记忆 | 见下方准确路径 |
| 尚未执行的计划 | 所有设计修订、writing-plans、环境安装、实现、测试 |

### 9.2 Agent 本地记忆

```text
Claude 项目记忆目录（memory/MEMORY.md、memory/resguard-design-stage.md）
```

内容仅为项目阶段和审查结论摘要，不包含完整审查报告。

本轮未修改这些文件。不得自动将它们提交进业务仓库。

### 9.3 未提交文件

当前 Git 工作区没有未提交或未跟踪文件，因此没有必须拷贝的项目文件。

真正需要迁移的是：

- 完整审查报告。
- 本交接报告。
- 可选的 Agent 阶段记忆摘要。

## 10. 推荐迁移清单

| 成果 | 当前位置 | 推荐迁移方式 |
|---|---|---|
| Git 设计基线 | origin/main@763b5f2 | Mac mini 直接 fetch/pull，无需拷贝 |
| 完整独立审查报告 | MacBook 当前会话历史 | 经用户授权后保存为 docs/reviews/2026-12-14-independent-design-review.md，再决定是否提交推送 |
| 本交接报告 | 本轮会话输出 | 经用户授权后保存为 docs/handover/2026-12-14-macbook-to-mac-mini.md，或仅保存在业务仓库外 |
| Agent 阶段摘要 | 上述 memory/ 路径 | 如需保留，在 Mac mini 对应 Agent 记忆目录手工重建；不要提交 Git |
| 当前 Orca Worktree | ~/orca/workspaces/resguard/rocket-resguard | 无需迁移；无独有成果；本轮不要删除 |
| 设计修订 | 尚未执行 | 迁移确认状态后另行授权实施 |

若不希望审查过程文档进入业务仓库，可将两份报告放在仓库外的独立交接目录；关键是形成可持续读取的文件，不要只依赖旧会话。

## 11. 目标主机接管步骤

在 Mac mini 上按顺序执行：

1. 确认仓库路径：

   ```text
   ~/workspace/my/resguard
   ```

2. 检查状态：

   ```bash
   git status
   git rev-parse HEAD
   git rev-parse origin/main
   git worktree list
   ```

3. 确认基线为：

   ```text
   763b5f280b64d55ebbe9da1af767dc61baea6f5d
   ```

4. 如远程已有更新，仅在确认本地无未提交工作后使用 fast-forward 同步。
5. 阅读：
   - README.md
   - docs/architecture.md
   - docs/superpowers/specs/2026-12-14-resguard-design.md
6. 读取已持久化的交接报告和完整审查报告。
7. 将"等待用户确认 H1/H2"等状态恢复为当前工作状态。
8. 不要从旧 spec 的"已确认，待实现"直接推断可以开始实现。
9. 不需要复制 MacBook 的 Orca Worktree，也不要清理它。
10. 在新主机获得用户明确指令前，不进入 writing-plans、不安装环境、不写实现代码。

## 12. 下一阶段工作建议

推荐顺序：

1. 用户审阅独立审查报告。
2. 优先确认 H1：推荐评估"cgroup 可用时使用细粒度 cpu.max，不可用时 duty-cycle 兜底"。
3. 确认 H2：自身负载会计是否纳入 holder；holder touch 降频策略；README/架构声明修正。
4. 建议同时确认 M1、M3；M2、M4、M5 可纳入计划任务。
5. 经授权后小幅修订设计文档；Low 项主要进入计划清单。
6. 用户明确批准后进入 superpowers:writing-plans。
7. 实现计划获批后，再处理 spec §10 的 Rust/zig 环境安装和 TDD 实施。
8. 不要重新开展需求分析、架构设计或第三次重复审查，除非用户发现新的需求变化。

## 13. 进入 writing-plans 的条件

**必须满足**

- 用户明确授权进入 writing-plans。
- H1 已有确定处置方向。
- H2 已有确定的自身负载会计和 holder touch 设计方向。
- 若上述决策改变现有文档，应先形成一致的设计基线。
- 无未处理 Critical 问题；当前为无。

**强烈建议满足**

- M1 holder 异常恢复与 safety-floor 的关系明确。
- M3 单实例策略明确。
- spec 状态字段与用户实际批准状态对齐。
- 完整审查报告和交接报告已持久化，并能在 Mac mini 读取。

**可在 writing-plans 内处理**

- M2、M4、M5。
- L1–L6、L9。
- TDD 任务拆分和覆盖率要求。
- e2e 测试环境细节。
- systemd unit 和配置校验细节。

本轮交接不是设计批准，也不是 writing-plans 授权。
