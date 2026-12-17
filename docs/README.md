# ResGuard 文档导航

> **当前状态（截至 2026-12-16）：阶段 6「TDD 实现」已完成——子计划 1–5 全部实现并推送（分支 `macmini/phase1-impl`，CI 五作业全绿）；进入阶段 7「验证」。** 独立设计审查提出的 H1、H2、M1、M3 已由用户定案并落入设计文档，1b（可选 cgroup 硬上限推迟到 Phase 2）与 M1 指数退避（当时定为留给实现计划）同日第二轮定案，均见[设计定案记录](reviews/2026-12-15-design-decisions.md)；M2、M4、M5、S1 与 L1–L6、L9 并入实现计划，L8 用户已知悉。修订后的基线已获用户批准（2026-12-15）。2026-12-16 计划评审定案三项——运行时修改写回配置文件、底线恢复后重填前指数退避（M1）、`max_workers` 默认跟随可见核数——已落入设计规格；实现计划（[总览](superpowers/plans/2026-12-15-resguard-implementation.md)与子计划 1–5，共 49 个任务）按批复修订后获用户批准，批复与随之定下的设计见总览 §4。实现按子计划逐任务提交在实现分支上，本导航只标阶段级状态；计划里的 Rust 代码已全部实现并验证（2026-12-16 阶段 6 完成）。进入下一阶段的条件见[技术路线图](roadmap.md)。

## 文档地图

| 文档 | 内容 | 状态 |
|---|---|---|
| [仓库首页](../README.md) | 产品定位、特性、命令、配置示例 | 设计阶段产出；Phase 1 已实现（2026-12-16），releases 下载待阶段 8 |
| [架构说明](architecture.md) | 模块划分、数据模型、控制回路、生命周期、API、降级策略；§10 为架构图 | 已按定案修订 §2–§5、§7 与图注；基线已批准（2026-12-15） |
| [设计规格](superpowers/specs/2026-12-14-resguard-design.md) | 完整设计、技术选型、测试策略、分期、决策记录 | 已批准基线（2026-12-15：定案修订与 1b 已落入；2026-12-16：计划评审三项定案已落入；审查 L5（去掉 `--daemon`）已按定案记录落入 §6 与 §11） |
| [内存开关与两视图规格增量](superpowers/specs/2026-12-17-memory-switch-and-views-design.md) | 内存运行时开关（API/写回/CLI/TUI/网页）、网页面板重排、展示/配置分区（图 M） | 已复核放行并实现（2026-12-17） |
| [技术路线图](roadmap.md) | 8 个阶段及进入条件（图5） | 阶段 1–6 已完成；阶段 7（验证）进行中（2026-12-16 进入） |
| [实现计划总览](superpowers/plans/2026-12-15-resguard-implementation.md)与子计划 1–5 | 阶段 5 产出的实现计划：总览（用法、审查事项落点、对两条提议的批复、与基线的差异、定下的取舍）与五个子计划（核心逻辑、负载与存储、守护进程与 API、客户端、交付），共 49 个任务 | 2026-12-16 获用户批准，并已按批复完成第三轮修订；计划已全部实现并验证（阶段 6 完成） |
| [内存开关与两视图实现计划](superpowers/plans/2026-12-17-memory-switch-and-views.md) | 范围 A/B/C 的任务拆分（proto → settings → core → 路由 → CLI → TUI → 网页 → 文档同步），每任务失败测试与验收标准，10 个任务 | 已复核放行并实现（2026-12-17） |
| [开发环境零配置直启规格增量](superpowers/specs/2026-12-17-dev-zero-config-design.md) | 配置发现加 cwd 逐级向上的项目级 `conf/resguard.toml`、相对 `store.path` 语义、运行时目录末级自建、仓库自带 `conf/` 两份模板、`scripts/dev.sh` | 已复核放行并实现（2026-12-17） |
| [开发环境零配置直启实现计划](superpowers/plans/2026-12-17-dev-zero-config.md) | 6 个任务：配置发现 → 启动打印 → 运行时目录 → 相对路径 → 仓库文件 → 文档同步，五步 TDD 每任务一提交 | 已复核放行并实现（2026-12-17） |
| [运行时副本与内存目标规格增量](superpowers/specs/2026-12-17-runtime-copy-and-memory-target-design.md) | 项目配置的运行时副本（`conf/resguard.runtime.toml`，受管文件永不被写）、内存目标运行时修改（API/CLI/TUI/网页四端） | 已复核放行并实现（2026-12-17） |
| [运行时副本与内存目标实现计划](superpowers/plans/2026-12-17-runtime-copy-and-memory-target.md) | 条目 10（配置查找与副本）+ 条目 11（proto → settings → core → CLI → TUI → 网页）的任务拆分，每任务失败测试与验收标准，10 个任务 | 已复核放行并实现（2026-12-17） |
| [设计定案记录](reviews/2026-12-15-design-decisions.md) | 2026-12-15 用户定案：H1、H2、M1、M3 的原文、落实位置，并入实现计划的事项与第二轮定案（1b、M1 退避） | 两轮定案均已确认；基线已批准 |
| [设计审查摘要](reviews/2026-12-15-design-review.md) | 独立审查结论、问题清单、证据缺口、项目 Agent 实验与推荐 | 总体结论已获认可；H1、H2、M1、M3 已定案，其余并入实现计划；正文保留审查时的原始状态 |
| [交接报告](handover/2026-12-15-macbook-to-macmini.md) | MacBook → Mac mini 迁移记录（2026-12-14 报告的首次落盘转录） | 历史记录，内容未改写 |
| [阶段状态报告](reports/2026-12-15-design-review-status.md) | 「文档先行」任务的落盘、渲染验证与遗留事项 | 2026-12-15 |

## 架构图索引

图片全部为本仓库内自包含 SVG（`docs/assets/diagrams/`），无外链、无 CDN、无外部字体依赖。

| 图 | 文件 | 内容 | 引用位置 |
|---|---|---|---|
| 图1 | [assets/diagrams/system-context.svg](assets/diagrams/system-context.svg) | 系统上下文与安全边界（守护进程、自有子进程、外部程序、回环接口、SQLite） | [架构说明 §1](architecture.md#1-总体架构)、§10 |
| 图2 | [assets/diagrams/modules.svg](assets/diagrams/modules.svg) | 模块关系（collector / controller / load / store / config / api / CLI·TUI） | [架构说明 §2](architecture.md#2-模块划分)、§10 |
| 图3 | [assets/diagrams/data-control-flow.svg](assets/diagrams/data-control-flow.svg) | 数据流与控制流（采样 → 决策 → 执行 → 存储 → 面板；标注 H1、H2 已定案） | [架构说明 §3](architecture.md#3-数据模型)、[§4](architecture.md#4-控制回路)、§10 |
| 图4 | [assets/diagrams/lifecycle.svg](assets/diagrams/lifecycle.svg) | 进程生命周期与降级（启动、热重载、异常退出、父子关系；标注 M1、M3 已定案，M4、M5、S1、L5 并入实现计划） | [架构说明 §5](architecture.md#5-进程模型与生命周期)、[§7](architecture.md#7-降级策略)、§10 |
| 图5 | [assets/diagrams/roadmap.svg](assets/diagrams/roadmap.svg) | 技术路线图（设计审阅 → 用户定案 → … → 发布） | [技术路线图](roadmap.md) |
| 图 M | [assets/diagrams/memory-switch-flow.svg](assets/diagrams/memory-switch-flow.svg) | 内存运行时开关调用链（三触发源 → `PUT /api/memory` → 写回 → 下一拍生效）与网页/TUI 两视图结构 | [内存开关与两视图规格增量](superpowers/specs/2026-12-17-memory-switch-and-views-design.md) |

图中蓝色/绿色实线框是设计文档已写明的内容；**橙色虚线框是独立审查所提问题的处置标注**：H1、H2、M1、M3 已定案（2026-12-15，见[设计定案记录](reviews/2026-12-15-design-decisions.md)），M4、M5、S1、L5 并入实现计划。定案内容已落入设计文档，基线已获用户批准（2026-12-15）。

## 建议阅读顺序

1. [仓库首页](../README.md) —— 了解产品定位与边界。
2. [架构说明](architecture.md) —— 对照图1–图4 理解模块与数据流。
3. [设计规格](superpowers/specs/2026-12-14-resguard-design.md) —— 完整设计、决策记录与定案修订。
4. [技术路线图](roadmap.md) —— 当前所处阶段与进入下一阶段的条件。
5. [设计定案记录](reviews/2026-12-15-design-decisions.md) —— 用户对 H1、H2、M1、M3 的定案、落实位置与第二轮定案。
6. [设计审查摘要](reviews/2026-12-15-design-review.md) —— 问题清单与证据缺口（审查时的原始状态）。
7. [实现计划总览](superpowers/plans/2026-12-15-resguard-implementation.md) —— 阶段 5 的产出（已获用户批准）；审阅时先看 §3（审查事项落点）、§4（对两条提议的批复）、§5（与基线的差异）。
8. [内存开关与两视图规格增量](superpowers/specs/2026-12-17-memory-switch-and-views-design.md) 与 [实现计划](superpowers/plans/2026-12-17-memory-switch-and-views.md) —— 本轮新增范围（A/B/C，2026-12-17 已放行）。
9. [开发环境零配置直启规格增量](superpowers/specs/2026-12-17-dev-zero-config-design.md) 与 [实现计划](superpowers/plans/2026-12-17-dev-zero-config.md) —— 本轮新增范围（条目 9，2026-12-17 已放行）。
10. [运行时副本与内存目标规格增量](superpowers/specs/2026-12-17-runtime-copy-and-memory-target-design.md) 与 [实现计划](superpowers/plans/2026-12-17-runtime-copy-and-memory-target.md) —— 本轮新增范围（条目 10/11，2026-12-17 文档先行，已复核放行并实现）。

审阅定案与落实位置时，直接从第 5 步开始；审阅实现计划时，直接从第 7 步开始；审阅本轮新增范围时，直接从第 8 步开始；审阅零配置直启时，直接从第 9 步开始；审阅运行时副本与内存目标时，直接从第 10 步开始。

## 渲染说明

- 图片为手写自包含 SVG，即源文件；再生成方式为直接编辑 SVG 本身，无需构建步骤。
- **本地渲染已验证**（2026-12-15，浏览器 + 六字体几何检查 + 截图留证；方式与证据路径见[阶段状态报告](reports/2026-12-15-design-review-status.md)）。定案修订两轮共改动五张图，均已用同一方法复验通过；截图存于同一证据目录。阶段 5 的状态同步改动了图5，已用同一方法复验通过（2026-12-16）；计划获批后的状态同步再次改动图5，同样复验通过（2026-12-16，六种字体下文字互不重叠、不压线、不出框）。
- **GitHub 网页端渲染：已复核（2026-12-15）**。GitHub 渲染器输出的页面中，图1–图5 内联显示正常、中文清晰无截断；architecture 页 7 个标题锚点 id 与本地校验一致。复核对象是设计基线 `763b5f2` 的图；此后两轮修订改动了全部五张图，均尚未在 GitHub 网页端复核；阶段 5 的状态同步两次改动图5（2026-12-16），同样未在网页端复核。
- Markdown 均使用相对路径互链，本地仓库与 GitHub 均可解析。
