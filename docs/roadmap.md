# ResGuard 技术路线图

- 更新日期：2026-12-16
- 当前位置：**阶段 5「writing-plans」进行中（2026-12-16）——实现计划文档已写出（总览与子计划 1–5，共 49 个任务），待用户审批；阶段 6「TDD 实现」未进入。**
- 关联：[设计定案记录](reviews/2026-12-15-design-decisions.md)、[设计审查摘要](reviews/2026-12-15-design-review.md)、[交接报告](handover/2026-12-15-macbook-to-macmini.md)、[文档导航](README.md)、[实现计划总览](superpowers/plans/2026-12-15-resguard-implementation.md)

![图5 ResGuard 技术路线图：设计审阅 → 用户定案 → 文档修订 → 基线批准 → writing-plans → TDD 实现 → 验证 → 发布，当前位置在阶段 5「writing-plans」：计划文档已写出，待用户审批](assets/diagrams/roadmap.svg)

## 阶段与进入条件

下表为路线图（图5）的文字说明。**「进入条件」是交接报告与审查建议的门槛，本身待用户确认；未经用户明确批准，任何阶段不得跳过。**

| # | 阶段 | 内容 | 进入条件 |
|---|---|---|---|
| 1 | 设计审阅（已完成） | 设计文档（`763b5f2`）+ 独立设计审查已完成 | 无前置；审查已产出待决清单 |
| 2 | **用户定案（已完成，2026-12-15）** | H1 = 方案 A 预算制占空比；H2 = 拆分 `load_worker` / `load_holder`、holder 读自身 RSS 缺页才补；M1 = respawn 受 safety-floor 门控；M3 = flock 单实例；M2/M4/M5/S1 与 L1–L6/L9 并入实现计划；L8 知悉。见[设计定案记录](reviews/2026-12-15-design-decisions.md) | 用户审阅[审查摘要](reviews/2026-12-15-design-review.md)并逐项表态 |
| 3 | **文档修订（已完成，2026-12-15）** | 按定案小幅修订 spec、architecture、README 相关段落，更新受影响架构图的标注与相关文字（两轮） | 用户明确授权修订 |
| 4 | **基线批准（已完成，2026-12-15）** | 用户审阅修订 diff 与[设计定案记录](reviews/2026-12-15-design-decisions.md)（含 1b 与 M1 退避两项第二轮定案），批准新基线；spec 状态字段更新为已批准基线 | 用户批准修订后的基线 |
| 5 | **writing-plans（进行中，2026-12-16）** | 用 superpowers:writing-plans 产出实现计划：[实现计划总览](superpowers/plans/2026-12-15-resguard-implementation.md)与子计划 1–5 已写出，共 49 个任务，**待用户审批**；总览 §4 列有标「待用户批准」的提议 | 交接报告 §13 条件：用户明确授权；H1、H2 已定案；基线一致；无未处理 Critical（当前为无） |
| 6 | TDD 实现 | 按 spec §10 安装 Rust/zig 工具链；先写测试后写实现 | 实现计划获用户批准 |
| 7 | 验证 | controller 仿真、store/load 分层测试、e2e（目标 30%，25–35% 占比 ≥ 90%，环境按 L1 固定） | 实现完成；e2e 达标 |
| 8 | 发布 | CI 双目标（x86_64/aarch64 musl）产物 + `resguard.service` 一起发布 | 验证通过、用户批准发布 |

## 状态说明

- 图5 中橙色「当前位置」徽标贴在阶段 5 卡片的右上角：阶段 1–4 已完成，阶段 5「writing-plans」进行中（计划文档已写出，待用户审批）；阶段 6–8 均未进入。
- 仓库内已有实现计划（`docs/superpowers/plans/`，总览与子计划 1–5），仍没有实现代码、没有 `Cargo.toml`——这是阶段状态的直接证据，不是缺失。
- 阶段 5 的完整进入条件（必须满足 / 强烈建议满足 / 可在计划内处理）见[交接报告 §13](handover/2026-12-15-macbook-to-macmini.md)。
- 计划里的 Rust 代码没有编译过（写计划这一轮的授权只有文档）；网页的 29 个测试与两段 shell 试跑在仓库外跑过。验证到什么程度见[实现计划总览](superpowers/plans/2026-12-15-resguard-implementation.md) §1、§10；需要用户拍板的提议（P-1、P-2）在总览 §4，计划与已批准基线的差异在总览 §5。
- 本路线图描述的是设计与实现的工作流；README 中的 Phase 1/2/3 是产品功能分期，两者并行不冲突。
