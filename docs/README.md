# ResGuard 文档导航

全部文档的入口：先看[仓库首页](../README.md)（[English](../README.en.md)）了解产品定位与边界，再按下表深入。

## 文档地图

| 文档 | 内容 | 状态 |
|---|---|---|
| [仓库首页](../README.md) | 产品定位、特性、安装、命令、配置 | 已实现并同步 |
| [架构说明](architecture.md) | 模块划分、数据模型、控制回路、生命周期、API、降级策略；§10 为架构图 | 与当前代码同步 |
| [开发指南](DEVELOPMENT.md) | 环境准备与工具链钉定、编译与测试、多平台产物构建、本地运行 daemon、API 示例、常见问题 | 与当前代码同步 |
| [技术路线图](roadmap.md) | 工作流阶段与进入条件（图5） | 持续更新 |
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
| 图 M | [assets/diagrams/memory-switch-flow.svg](assets/diagrams/memory-switch-flow.svg) | 内存运行时开关调用链（三触发源 → `PUT /api/memory` → 写回 → 下一拍生效）与网页/TUI 界面结构 | [架构说明 §6](architecture.md#6-api) |

图中蓝色/绿色实线框是设计文档已写明的内容；橙色虚线框是设计审查所提问题的处置标注，对应决策均已落入[架构说明](architecture.md)。

## 建议阅读顺序

1. [仓库首页](../README.md) —— 了解产品定位与边界。
2. [架构说明](architecture.md) —— 对照图1–图4 理解模块与数据流。
3. [开发指南](DEVELOPMENT.md) —— 本机编译、运行与调试。
4. [技术路线图](roadmap.md) —— 工作流阶段与当前位置。

## 渲染说明

- 图片为手写自包含 SVG，即源文件；再生成方式为直接编辑 SVG 本身，无需构建步骤。
- **本地渲染已验证**：六种字体下文字互不重叠、不压线、不出框（浏览器 + 几何检查 + 截图留证）。
- **GitHub 网页端渲染：已复核**。GitHub 渲染器输出的页面中，图1–图5 内联显示正常、中文清晰无截断；architecture 页 7 个标题锚点 id 与本地校验一致。
- Markdown 均使用相对路径互链，本地仓库与 GitHub 均可解析。
