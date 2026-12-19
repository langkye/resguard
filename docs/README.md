# ResGuard 文档导航

全部文档的入口：先看[仓库首页](../README.md)（[English](../README.en.md)）了解产品定位与边界，再按下表深入。设计规格与实现计划按时间增量演进，后写的规格增量覆盖先写的主规格。

## 文档地图

| 文档 | 内容 | 状态 |
|---|---|---|
| [仓库首页](../README.md) | 产品定位、特性、安装、命令、配置 | 已实现并同步 |
| [架构说明](architecture.md) | 模块划分、数据模型、控制回路、生命周期、API、降级策略；§10 为架构图 | 与当前代码同步 |
| [设计规格](superpowers/specs/2026-12-14-resguard-design.md) | 完整设计、技术选型、测试策略、分期、决策记录 | 已批准基线，含后续修订 |
| [内存开关与两视图规格增量](superpowers/specs/2026-12-17-memory-switch-and-views-design.md) | 内存运行时开关（API/写回/CLI/TUI/网页）、网页面板重排、展示/配置分区（图 M） | 已实现（2026-12-17） |
| [开发环境零配置直启规格增量](superpowers/specs/2026-12-17-dev-zero-config-design.md) | 配置发现加 cwd 逐级向上的项目级 `conf/resguard.toml`、相对 `store.path` 语义、运行时目录末级自建、仓库自带 `conf/` 两份模板、`scripts/dev.sh` | 已实现（2026-12-17） |
| [运行时副本与内存目标规格增量](superpowers/specs/2026-12-17-runtime-copy-and-memory-target-design.md) | 项目配置的运行时副本（`conf/resguard.runtime.toml`，受管文件永不被写）、内存目标运行时修改（API/CLI/TUI/网页四端） | 已实现（2026-12-17） |
| [开发指南](DEVELOPMENT.md) | 环境准备、编译与测试、本地运行 daemon、API 示例、常见问题 | 与当前代码同步 |
| [技术路线图](roadmap.md) | 工作流阶段与进入条件（图5） | 持续更新 |
| [实现计划总览](superpowers/plans/2026-12-15-resguard-implementation.md)与子计划 1–5 | 核心逻辑、负载与存储、守护进程与 API、客户端、交付五部分，共 49 个任务 | 已全部实现并验证 |
| [内存开关与两视图实现计划](superpowers/plans/2026-12-17-memory-switch-and-views.md) | proto → settings → core → 路由 → CLI → TUI → 网页 → 文档同步，10 个任务 | 已实现（2026-12-17） |
| [开发环境零配置直启实现计划](superpowers/plans/2026-12-17-dev-zero-config.md) | 配置发现 → 启动打印 → 运行时目录 → 相对路径 → 仓库文件 → 文档同步，6 个任务 | 已实现（2026-12-17） |
| [运行时副本与内存目标实现计划](superpowers/plans/2026-12-17-runtime-copy-and-memory-target.md) | 配置查找与副本、proto → settings → core → CLI → TUI → 网页，10 个任务 | 已实现（2026-12-17） |
| [安全策略](../SECURITY.md)、[贡献指南](../CONTRIBUTING.md) | 漏洞报告流程、构建/测试/PR 流程 | 常设 |

## 架构图索引

图片全部为本仓库内自包含 SVG（`docs/assets/diagrams/`），无外链、无 CDN、无外部字体依赖。

| 图 | 文件 | 内容 | 引用位置 |
|---|---|---|---|
| 图1 | [assets/diagrams/system-context.svg](assets/diagrams/system-context.svg) | 系统上下文与安全边界（守护进程、自有子进程、外部程序、回环接口、SQLite） | [架构说明 §1](architecture.md#1-总体架构)、§10 |
| 图2 | [assets/diagrams/modules.svg](assets/diagrams/modules.svg) | 模块关系（collector / controller / load / store / config / api / CLI·TUI） | [架构说明 §2](architecture.md#2-模块划分)、§10 |
| 图3 | [assets/diagrams/data-control-flow.svg](assets/diagrams/data-control-flow.svg) | 数据流与控制流（采样 → 决策 → 执行 → 存储 → 面板） | [架构说明 §3](architecture.md#3-数据模型)、[§4](architecture.md#4-控制回路)、§10 |
| 图4 | [assets/diagrams/lifecycle.svg](assets/diagrams/lifecycle.svg) | 进程生命周期与降级（启动、热重载、异常退出、父子关系） | [架构说明 §5](architecture.md#5-进程模型与生命周期)、[§7](architecture.md#7-降级策略)、§10 |
| 图5 | [assets/diagrams/roadmap.svg](assets/diagrams/roadmap.svg) | 技术路线图（设计审阅 → 用户定案 → … → 发布） | [技术路线图](roadmap.md) |
| 图 M | [assets/diagrams/memory-switch-flow.svg](assets/diagrams/memory-switch-flow.svg) | 内存运行时开关调用链（三触发源 → `PUT /api/memory` → 写回 → 下一拍生效）与网页/TUI 两视图结构 | [内存开关与两视图规格增量](superpowers/specs/2026-12-17-memory-switch-and-views-design.md) |

图中蓝色/绿色实线框是设计文档已写明的内容；橙色虚线框是设计审查所提问题的处置标注，对应决策均已并入[设计规格](superpowers/specs/2026-12-14-resguard-design.md)的决策记录。

## 建议阅读顺序

1. [仓库首页](../README.md) —— 了解产品定位与边界。
2. [架构说明](architecture.md) —— 对照图1–图4 理解模块与数据流。
3. [开发指南](DEVELOPMENT.md) —— 本机编译、运行与调试。
4. [设计规格](superpowers/specs/2026-12-14-resguard-design.md) —— 完整设计与决策记录；三份规格增量按时间顺序在其后阅读。
5. [技术路线图](roadmap.md) —— 工作流阶段与当前位置。
6. 实现计划（[总览](superpowers/plans/2026-12-15-resguard-implementation.md)与各增量计划）—— 需要了解实现拆分与验收标准时再看。

## 渲染说明

- 图片为手写自包含 SVG，即源文件；再生成方式为直接编辑 SVG 本身，无需构建步骤。
- **本地渲染已验证**：六种字体下文字互不重叠、不压线、不出框（浏览器 + 几何检查 + 截图留证）。
- **GitHub 网页端渲染：已复核**。GitHub 渲染器输出的页面中，图1–图5 内联显示正常、中文清晰无截断；architecture 页 7 个标题锚点 id 与本地校验一致。
- Markdown 均使用相对路径互链，本地仓库与 GitHub 均可解析。
