# 「文档先行」阶段状态报告（2026-12-15）

- 日期：2026-12-15
- 任务：文档先行——架构图/技术路线绘图为图片并在文档中引用，落盘非 Git 成果，更新文档引用与状态字段；只授权文档与图片资源，不授权实现。
- 基线：`langkye/main` @ `763b5f2`（与 `origin/main` 一致）。
- 结论：**全部交付物已落盘并通过本地校验；未 commit、未 push；未进入实现。**

## 1. 变更文件清单

新增（均为本轮创建）：

| 文件 | 内容 |
|---|---|
| `docs/README.md` | 文档导航：状态横幅、文档地图、架构图索引、阅读顺序、渲染说明 |
| `docs/roadmap.md` | 技术路线图（图5）+ 8 阶段与进入条件表 |
| `docs/reviews/2026-12-15-design-review.md` | 独立设计审查的继承摘要：结论、问题清单、证据缺口、项目 Agent 实验与推荐（标注未经批准） |
| `docs/handover/2026-12-15-macbook-to-macmini.md` | MacBook 交接报告（2026-12-14）首次落盘转录，技术内容逐字保留 |
| `docs/assets/diagrams/system-context.svg` | 图1 系统上下文与安全边界（960×664） |
| `docs/assets/diagrams/modules.svg` | 图2 模块关系（960×664） |
| `docs/assets/diagrams/data-control-flow.svg` | 图3 数据流与控制流（960×824） |
| `docs/assets/diagrams/lifecycle.svg` | 图4 进程生命周期与降级（960×676） |
| `docs/assets/diagrams/roadmap.svg` | 图5 技术路线图（960×640） |
| `docs/reports/2026-12-15-design-review-status.md` | 本报告 |

修改（基线内容不动，只追加引用/改状态字段）：

| 文件 | 变更 |
|---|---|
| `README.md` | 「文档」节改为完整文档入口清单（7 项）。**这是唯一位于 docs/ 之外的修改**，属原任务交付物第 5 条；如不需要可单独还原 |
| `docs/architecture.md` | 第 3 行行尾追加导航句；文末追加 §10「架构图」（图1–图4）。既有 §1–§9 行号未变，审查引用的行号保持有效 |
| `docs/superpowers/specs/2026-12-14-resguard-design.md` | 第 4 行状态改为「设计审阅中，待用户确认（……不构成用户批准）」；第 5 行关联追加文档导航、技术路线图、设计审查摘要 |

## 2. 图片清单与格式

5 张手写自包含 SVG（即源文件，无需构建；无外链、无 CDN、无外部字体，使用系统字体栈 PingFang SC / Hiragino Sans GB / Microsoft YaHei / Noto Sans CJK SC / sans-serif；`viewBox` 齐全）。再生成方式：直接编辑 SVG 文件本身。

图中蓝色/绿色实线为设计文档已写明内容；**橙色虚线标注的 H1、H2、M1、M3、M4、M5、S1、L5 均为待确认选项，未画成已批准基线**。

## 3. 渲染验证方式与结果

### 3.1 本地渲染：已验证

- **方法**：本机无 pandoc/rsvg-convert/imagemagick 等（未安装任何软件），改用：`python3 -m http.server`（仅回环）提供仓库文件 → Playwright 无头浏览器逐图逐页打开 → 几何检查（文本外框 vs 框/线/文字的最小间距、越界检测；文本框经 `getScreenCTM().inverse()` 映射回 SVG 用户坐标，正确处理旋转文本）→ 截图。
- **六字体检查**：每张图在 6 组字体（PingFang 链、Hiragino Sans GB、Heiti SC、Songti SC、Arial Unicode MS、generic sans-serif）下强制替换后重跑几何检查，覆盖系统字体回退差异。
- **结果**：图1–图5 全部 CLEAN；渲染页面图片全部加载（`naturalWidth > 0`），中文正常、无豆腐块。

### 3.2 每张图的结果与本轮修正

| 图 | 本轮发现并已修正 | 六字体复验 |
|---|---|---|
| 图1 system-context | 「拉起」「配置」标签贴边界线 → 左移 8px（x 239→231） | CLEAN |
| 图2 modules | （前轮已修：bin→api 箭头移位） | CLEAN |
| 图3 data-control-flow | 「查询 / 结果」宽字体下贴 x=640 竖线 → 缩短为「查询/结果」；PUT 竖排标签距竖线仅约 2.7px → 中心 x 630→627（余 5.7px）。另修正检查器对 rotate 文本的 bbox 取法（改用屏幕矩形映射） | CLEAN |
| 图4 lifecycle | （前轮已整图重写，消除超框 -0.9px） | CLEAN |
| 图5 roadmap | 无需改动 | 前轮已验证 CLEAN（文件未变） |

### 3.3 渲染后的 Markdown：已验证（本地）

7 个 Markdown（根 README、docs/README、roadmap、architecture、reviews、handover、spec）用本机已有的 `markdown-it`（插件自带依赖，未安装新软件）渲染为 HTML，`<base>` 指向各文件所在目录——相对链接与图片按真实相对路径解析。逐页校验：architecture 页 4 图、roadmap 页 1 图全部加载；handover 页 13 章、8 表完整；spec 状态字段显示为「设计审阅中，待用户确认」；无损坏图片。

### 3.4 GitHub 网页端渲染：已复核（2026-12-15）

以 GitHub 渲染器输出（application/vnd.github.html+json）逐页核验：图1–图5 内联显示正常、中文清晰无截断；architecture 页 7 个锚点 id 与本地校验一致；仓库私有，匿名访问不可见。已按 GitHub 渲染要求构造：相对路径引用、自包含 SVG、系统字体栈、GitHub slugger 规则锚点（脚本校验通过）。

### 3.5 截图证据

12 张 PNG，存放于仓库外（不进 Git）：Orca 会话临时目录（chat-scratch）下的 resguard-doc-evidence/
（`svg-1`…`svg-5` 为逐图截图；`md-0`…`md-6` 为渲染页面整页截图。）

## 4. 校验命令结果

- 链接/锚点/SVG 校验脚本（stdlib Python，仓库外）：7 个 Markdown、**64 条相对链接、7 个页内锚点、5 张 SVG 全部通过**（锚点按 GitHub slugger 规则匹配；SVG 校验 viewBox、无脚本、无外部资源引用）。
- `git diff --check`：干净（exit 0）。
- `git status --short`：仅上述新增与修改，无其他文件。本轮零 commit、零 push、未安装任何软件。

## 5. 仍未确认的设计决策（文档中均标注为待确认）

1. 审查总体结论是否认可。
2. **H1** 处置方向（项目 Agent 推荐 A 预算制占空比；另有 B 混合、C 接受振荡）。
3. **H2** 会计口径与 touch 策略。
4. **M1、M3** 是否随修订定案；**M2、M4、M5、S1** 是否留给计划。
5. Low 项（L0–L6、L8、L9）去向；**L8** 厂商 ToS 风险知悉确认。
6. 是否授权修订 spec/architecture/README 技术内容；修订基线批准；是否进入 writing-plans；Rust/zig 何时安装。

以上每项都需用户明确表态；未经表态，文档一律维持「已提出，未修订，未获用户确认」。

## 6. 证据缺口与工具缺口（如实保留）

1. **原始审查全文缺失**：只存于 MacBook 会话；仓库内是经核对后的继承摘要（见 reviews 文档 §1、§4）。
2. **L7 缺号**：Low 清单无 L7，保留断档不补号。
3. **「准备度约 85%」无逐项依据**：只有结论，未补写依据。
4. **工具缺口**：本机无 pandoc / markdown 官方渲染器 / rsvg-convert / imagemagick；已用 markdown-it（已有依赖）+ 无头浏览器替代，未安装任何软件。GitHub 网页端渲染已复核（见 §3.4）。
5. 根 `README.md` 的修改在 docs/ 之外，属原任务交付物第 5 条（见 §1 说明）。
