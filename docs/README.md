# ResGuard 文档导航

> **当前状态（截至 2026-12-15）：设计审阅中。** 设计文档与独立设计审查已完成；审查提出的全部问题（H1、H2、M1–M5、S1、L0–L9）处于「已提出，未修订，未获用户确认」状态；未进入 writing-plans，仓库内没有实现代码。进入下一阶段的条件见[技术路线图](roadmap.md)。

## 文档地图

| 文档 | 内容 | 状态 |
|---|---|---|
| [仓库首页](../README.md) | 产品定位、特性、命令、配置示例 | 设计阶段，Phase 1 未实现 |
| [架构说明](architecture.md) | 模块划分、数据模型、控制回路、生命周期、API、降级策略；§10 为架构图 | 基线 `763b5f2` 内容未修订 |
| [设计规格](superpowers/specs/2026-12-14-resguard-design.md) | 完整设计、技术选型、测试策略、分期、决策记录 | 状态字段已改为「设计审阅中，待用户确认」（2026-12-15） |
| [技术路线图](roadmap.md) | 8 个阶段及进入条件（图5） | 当前处于阶段 1：设计审阅 |
| [设计审查摘要](reviews/2026-12-15-design-review.md) | 独立审查结论、问题清单、证据缺口、项目 Agent 实验与推荐 | 全部问题待用户定案 |
| [交接报告](handover/2026-12-15-macbook-to-macmini.md) | MacBook → Mac mini 迁移记录（2026-12-14 报告的首次落盘转录） | 历史记录，内容未改写 |
| [阶段状态报告](reports/2026-12-15-design-review-status.md) | 「文档先行」任务的落盘、渲染验证与遗留事项 | 2026-12-15 |

## 架构图索引

图片全部为本仓库内自包含 SVG（`docs/assets/diagrams/`），无外链、无 CDN、无外部字体依赖。

| 图 | 文件 | 内容 | 引用位置 |
|---|---|---|---|
| 图1 | [assets/diagrams/system-context.svg](assets/diagrams/system-context.svg) | 系统上下文与安全边界（守护进程、自有子进程、外部程序、回环接口、SQLite） | [架构说明 §1](architecture.md#1-总体架构)、§10 |
| 图2 | [assets/diagrams/modules.svg](assets/diagrams/modules.svg) | 模块关系（collector / controller / load / store / config / api / CLI·TUI） | [架构说明 §2](architecture.md#2-模块划分)、§10 |
| 图3 | [assets/diagrams/data-control-flow.svg](assets/diagrams/data-control-flow.svg) | 数据流与控制流（采样 → 决策 → 执行 → 存储 → 面板；标注未决 H1、H2） | [架构说明 §3](architecture.md#3-数据模型)、[§4](architecture.md#4-控制回路)、§10 |
| 图4 | [assets/diagrams/lifecycle.svg](assets/diagrams/lifecycle.svg) | 进程生命周期与降级（启动、热重载、异常退出、父子关系；标注未决 M1、M3、M4、M5、S1、L5） | [架构说明 §5](architecture.md#5-进程模型与生命周期)、[§7](architecture.md#7-降级策略)、§10 |
| 图5 | [assets/diagrams/roadmap.svg](assets/diagrams/roadmap.svg) | 技术路线图（设计审阅 → 用户定案 → … → 发布） | [技术路线图](roadmap.md) |

图中蓝色/绿色实线框是设计文档已写明的内容；**橙色虚线标注的是独立审查提出的未决问题，仅为待确认选项，不是已批准设计**。

## 建议阅读顺序

1. [仓库首页](../README.md) —— 了解产品定位与边界。
2. [架构说明](architecture.md) —— 对照图1–图4 理解模块与数据流。
3. [设计规格](superpowers/specs/2026-12-14-resguard-design.md) —— 完整设计与既定决策。
4. [技术路线图](roadmap.md) —— 当前所处阶段与进入下一阶段的条件。
5. [设计审查摘要](reviews/2026-12-15-design-review.md) —— 需要用户定案的问题清单。

只想做决策时，直接从第 5 步开始。

## 渲染说明

- 图片为手写自包含 SVG，即源文件；再生成方式为直接编辑 SVG 本身，无需构建步骤。
- **本地渲染已验证**（2026-12-15，浏览器 + 六字体几何检查 + 截图留证；方式与证据路径见[阶段状态报告](reports/2026-12-15-design-review-status.md)）。
- **GitHub 渲染未实测**：本轮未推送任何提交，GitHub 上的实际渲染效果未经测试。已按 GitHub 渲染要求构造（相对路径引用、自包含 SVG、系统字体栈），如需确认请推送后在 GitHub 上复核。
- Markdown 均使用相对路径互链，本地仓库与 GitHub 均可解析。
