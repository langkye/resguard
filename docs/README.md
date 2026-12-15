# ResGuard 文档导航

> **当前状态（截至 2026-12-15）：设计修订完成，待批准基线。** 独立设计审查提出的 H1、H2、M1、M3 已由用户定案并落入设计文档（见[设计定案记录](reviews/2026-12-15-design-decisions.md)）；M2、M4、M5、S1 与 L1–L6、L9 并入实现计划，L8 用户已知悉。修订后的基线尚未获用户批准；未进入 writing-plans，仓库内没有实现代码。进入下一阶段的条件见[技术路线图](roadmap.md)。

## 文档地图

| 文档 | 内容 | 状态 |
|---|---|---|
| [仓库首页](../README.md) | 产品定位、特性、命令、配置示例 | 设计阶段，Phase 1 未实现 |
| [架构说明](architecture.md) | 模块划分、数据模型、控制回路、生命周期、API、降级策略；§10 为架构图 | 已按定案修订 §2–§5、§7 与图注，待批准基线 |
| [设计规格](superpowers/specs/2026-12-14-resguard-design.md) | 完整设计、技术选型、测试策略、分期、决策记录 | 修订待批准基线（2026-12-15：H1、H2、M1、M3 已落入） |
| [技术路线图](roadmap.md) | 8 个阶段及进入条件（图5） | 阶段 1–3 已完成；当前待批准基线（阶段 4） |
| [设计定案记录](reviews/2026-12-15-design-decisions.md) | 2026-12-15 用户定案：H1、H2、M1、M3 的原文、落实位置，并入实现计划的事项与待批注点 | 定案已确认；基线待批准 |
| [设计审查摘要](reviews/2026-12-15-design-review.md) | 独立审查结论、问题清单、证据缺口、项目 Agent 实验与推荐 | H1、H2、M1、M3 已定案，其余并入实现计划；正文保留审查时的原始状态 |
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

图中蓝色/绿色实线框是设计文档已写明的内容；**橙色虚线框是独立审查所提问题的处置标注**：H1、H2、M1、M3 已定案（2026-12-15，见[设计定案记录](reviews/2026-12-15-design-decisions.md)），M4、M5、S1、L5 并入实现计划。定案内容已落入设计文档，修订后的基线仍待用户批准。

## 建议阅读顺序

1. [仓库首页](../README.md) —— 了解产品定位与边界。
2. [架构说明](architecture.md) —— 对照图1–图4 理解模块与数据流。
3. [设计规格](superpowers/specs/2026-12-14-resguard-design.md) —— 完整设计、决策记录与定案修订。
4. [技术路线图](roadmap.md) —— 当前所处阶段与进入下一阶段的条件。
5. [设计定案记录](reviews/2026-12-15-design-decisions.md) —— 用户对 H1、H2、M1、M3 的定案、落实位置与待批注点。
6. [设计审查摘要](reviews/2026-12-15-design-review.md) —— 问题清单与证据缺口（审查时的原始状态）。

审阅修订范围与待批注点时，直接从第 5 步开始。

## 渲染说明

- 图片为手写自包含 SVG，即源文件；再生成方式为直接编辑 SVG 本身，无需构建步骤。
- **本地渲染已验证**（2026-12-15，浏览器 + 六字体几何检查 + 截图留证；方式与证据路径见[阶段状态报告](reports/2026-12-15-design-review-status.md)）。定案修订改动的图1、图3、图4、图5 已于同日用同一方法复验通过，复验截图存于同一证据目录；图2 未改动。
- **GitHub 网页端渲染：已复核（2026-12-15）**。GitHub 渲染器输出的页面中，图1–图5 内联显示正常、中文清晰无截断；architecture 页 7 个标题锚点 id 与本地校验一致。复核对象是定案修订前的图；修订后的图1、图3、图4、图5 尚未在 GitHub 网页端复核。
- Markdown 均使用相对路径互链，本地仓库与 GitHub 均可解析。
