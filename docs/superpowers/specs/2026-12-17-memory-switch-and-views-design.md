# 内存运行时开关、网页面板重排与展示/配置分区——设计增量

- 状态：**已复核放行（2026-12-17）**，实现进行中
- 分支：`macmini/memory-switch`（自 origin/main `f2dd4d3` 切出）
- 基线：[设计规格](2026-12-14-resguard-design.md)（已批准基线，本文件不改基线，只做增量；关系见 §6）
- 实现计划：[2026-12-17-memory-switch-and-views](../plans/2026-12-17-memory-switch-and-views.md)
- 配图：![图 M 内存开关调用链与两视图结构](../../assets/diagrams/memory-switch-flow.svg)

## 1. 目标与范围

三件事，对应用户三条原话：

| 范围 | 用户原话 | 内容 |
|---|---|---|
| A 内存运行时开关 | 「可以，开始按推荐的推进开关功能。」 | `[memory] enabled` 目前只能改配置文件后热重载；给内存补一套与 CPU、HTTP 对称的运行时开关——API 端点、CLI 子命令、TUI 键、网页控件；运行时修改按既有规则写回配置文件的 `memory.enabled`。**只做开关，不做内存目标的运行时修改**，补丁结构预留扩展位（§2.6）。 |
| B 网页面板重排 | 「可以，放在CPU趋势上方（每一类型面板能发稍微有块分割）。」 | 网页展示顺序改为：磁贴 → 各核 CPU → CPU 趋势 → 内存趋势 → 事件；各类面板之间有清楚的视觉分隔。 |
| C 展示/配置分区 | 「能否做成，展示面板+配置功能区（dashboard(dash), settings？）」 | 网页与 TUI 都分「展示区（dashboard）/ 配置区（settings）」两个视图；网页默认展示视图，点一下进配置；TUI 同理。范围 C 已由用户从「只出提案」改为「正式规格 + 实现」。 |

非目标：内存 `target_percent` 运行时修改（§2.6，已裁定推迟 Phase 2）；`MemoryView` 加 `overridden` 字段（§8-2，已裁定本轮不加）；配置区编辑 deadband / safety_floor / listen 地址；视图偏好持久化；TUI 面板顺序调整（基线 §5.3 不动）。

## 2. 范围 A：内存运行时开关

### 2.1 API 契约（`crates/resguard-api/src/proto.rs`、`router.rs`）

- 新端点 **`PUT /api/memory`**，路由表由六个端点变七个；方法不符回答 405，请求体必须带且须为合法 JSON（不带或解析失败回答 400，`field: "body"`），与既有端点同一套路由纪律。
- 请求体 **`MemoryPatch { enabled: Patch<bool> }`**：与 `HttpPatch` 同构——`#[serde(deny_unknown_fields)]`，缺字段即 `Keep`（保持现状），手写 `Serialize` 只输出设置了的字段；`{}` 是合法的空补丁（什么都不改，返回当前视图）。
- 成功回答 **200 + `MemoryView`**（与 `PUT /api/control` 返回 `ControlView` 对称）。
- `Patch<T>` 语义不变：`Keep` = 请求里没带；`Set(None)` = 显式放弃内存里写回失败的修改、回到文件值；`Set(Some(v))` = 新值。
- 校验：`enabled` 是布尔、无范围可言，`set_memory` **不跑** `config::validate`（对照 `set_http` 的先例）；`enabled` 不参与任何跨字段规则。
- 扩展位：将来开放内存目标时，在 `MemoryPatch` 加 `target_percent: Patch<f32>` 即可，路由与视图不动——本轮不加（§2.6）。

### 2.2 写回行为（`crates/resguard/src/daemon/settings.rs`）

与 CPU / HTTP 的运行时修改走同一条写回机制，扩展点：

- `Overrides` 加 `memory_enabled: Option<Pending<bool>>`。
- `Settings::set_memory(&MemoryPatch)`：与 `set_http` 同构——新值与文件相同回答 `Unchanged`（不写盘）；不同则走 `update(path)` 写盘，成功 `Saved(bytes)`、写不进 `Failed`；不校验（布尔）。
- `write_all` 加一行：`put(doc, "memory", "enabled", …)`。注释与排版原样保留（既有机制，不需要新代码）。
- `memory()` 的 `enabled` 改为**生效值**：pending 有值用 pending，否则用文件值（对照 `cpu()` 对 `enabled` 的处理）。
- `after_reload` 加 `keeps(self.memory_enabled, config.memory.enabled)`：重载时文件里的 `memory.enabled` 被别人改过就让位，没被改就保留。
- 失败语义与 CPU / HTTP 完全一致：内存里生效、事件提示「运行时修改写回配置文件失败……重启后回到文件里的值」、`Set(None)` 放弃、下一次写回把早先失败的修改一并带上。不新造任何语义。

### 2.3 守护进程核心（`daemon/core.rs`、`daemon/shared.rs`）

- `DaemonCore::set_memory(patch)`：`settings.set_memory` → `after_write_back`（`Saved` 走与 SIGHUP 同一条 `reload_config`；`Failed` 记 error 事件，文案与 CPU / HTTP 相同）→ emit 事件 → 返回 `status().memory`。
- 事件：kind `"control"`（实现期核对：core 的事件种类只有 info/error/control/warn，CPU 更新与 HTTP 开关都用 `"control"`），文本 **「内存开关：开」/「内存开关：关」**（对齐 HTTP 开关事件的中文风格；它是纯开关，不像 CPU 那样带目标值）。
- `Backend` trait 加 `set_memory`；`DaemonShared` 实现（取锁调 `DaemonCore`，**之后不需要** `sync_http`——内存开关不触碰监听器）；router 测试与 daemon 测试夹具里的所有 `FakeBackend` 同步实现。
- 内存控制律在主线程 tick 里读 `settings.memory()`，下一拍生效——不需要 watch 通道，与热重载同一条路。

### 2.4 CLI（`cli.rs`、`commands/`、`client.rs`）

- 子命令 **`resguard memory on|off`**：`Command::Memory { state: Switch }`，复用既有 `Switch { On, Off }`（与 `http` 子命令同风格）。
- `client.set_memory(&MemoryPatch)` → `PUT /api/memory` → `MemoryView`。
- 输出 `text::memory_text(&MemoryView)`：
  - 开 → `内存控制已开启：目标 40.0%，死区 3.0%`（数值取自应答视图）；
  - 关 → `内存控制已关闭`。
- **不**调 `wait_listening`：内存开关不触碰监听器（对照 `http on` 要等监听）。成功 stdout 退出 0，失败 stderr `resguard: 原因` 退出 1，沿用 `report()`。
- `--help` 文案与 README「命令」一节同步。

### 2.5 TUI 与网页触发

- TUI：**`m` 键**切换内存启停（展示 / 配置两视图都有效，见 §4.2）。
- 网页：配置视图内存组的开关按钮（§4.1）。

### 2.6 `target_percent` 是否对称开放（裁定项，本轮不实现）

- **利**：API 与写回几乎零成本（`MemoryPatch` 加一个 `Patch<f32>` 字段 + `config::validate` 复用）；`MemoryView` 本来就带 `target_percent`。
- **弊 / 险**：UI 成本不止零头——网页与 TUI 各要一套步进控件，且内存控制律有 `safety_floor` 与「target + floor + headroom ≤ 100」的跨字段校验，运行时改目标要定清楚与 floor 的联动语义（这是产品语义，规格没定）；本轮用户的授权范围明确是「开关」。
- **建议**：推迟，与「内存目标步进」一起在 Phase 2 做；本轮补丁结构留扩展位即可。**已裁定：推迟 Phase 2**（2026-12-17，§8-1）。

**2026-12-17 追记**：已提前实现（API/网页/CLI/TUI 四端），见 [运行时副本与内存目标规格增量](2026-12-17-runtime-copy-and-memory-target-design.md)。

## 3. 范围 B：网页展示视图顺序与分隔

- 顺序改为：**磁贴（`#tiles`）→ 各核 CPU（`#cores`）→ CPU 趋势（`#cpu-plot`）→ 内存趋势（`#memory-plot`）→ 事件（`#events`）**——各核面板整体上移到 CPU 趋势之前。
- 分隔：每类面板保持独立卡片（`--surface` + `--border` + `--radius`），卡片垂直间距加大（12px → 20px），一卡一块、互不嵌套；标题行沿用 `.panel-head` 风格。
- 基线规格只约束 TUI 的面板顺序（§5.3），网页顺序历来是实现自由度；本节把它首次成文，属新增约定，不是对基线的更正。

## 4. 范围 C：展示区 / 配置区

### 4.1 网页：两个视图切换

- **切换控件**：header 右侧一组按钮 `#show-dash`「展示」与 `#show-settings`「设置」，`aria-pressed` 标当前视图；**默认展示视图**。
- **容器**：`<main>` 里两个容器 `#view-dash` 与 `#view-settings`，用 `hidden` 属性切换（`[hidden]{display:none!important}` 已有）。
- **展示视图内容**：§3 顺序的五块面板 + 筛选行。筛选行（`#presets`、`#range-from`、`#range-to`、`#range-apply`、`#export`）从旧控制面板移出，独立成行放在**各核 CPU 与 CPU 趋势之间**——时间窗同时驱动两张趋势图，放在两图上方语义最清楚。
- **配置视图内容**，三组、各自成块：
  - **CPU**：`#toggle`（开启维持/暂停维持）+ `#target-down` / `#target` / `#target-up` 步进（控件从旧控制面板原样移入，id 不变）。
  - **内存**：新按钮 `#memory-toggle` + `#memory-state` 文本（当前 enabled 与目标 40.0% 的只读展示，附一句「改内存目标请编辑配置文件后热重载」）。
  - **HTTP**：新按钮 `#http-toggle` + `#http-state` 文本（当前 enabled 与监听地址）+ 常驻警示一行：「关闭后本页面与 API 都不可达，恢复需在机器上执行 resguard http on」。
- `#notice`（`role=status`）留在两个视图之外的顶层：发送失败与写回提示在两个视图都看得见。
- 轮询照旧：`hidden` 视图里的渲染照常更新，切回来就是新数据；切视图只改可见性，不重建任何状态（§4.3）。
- 不做 localStorage / URL hash：每次打开默认展示视图（YAGNI；记住偏好记为 Phase 2 候选）。

### 4.2 TUI：展示 / 配置两视图

- **展示视图**：现有单屏原样（标题行、状态两行、CPU 趋势、内存趋势、各核条形图、事件列表）——面板顺序与基线 §5.3 完全一致，不动。
- **配置视图**（新页，同一网格），三组块 + 底部全局快捷键行：

  ```text
  ResGuard 设置
  CPU 控制    运行中    目标 30.0%（死区 5.0%）
    s 启停    +/- 目标
  内存控制    开启      目标 40.0%（只读，改目标请编辑配置文件）
    m 启停
  HTTP 服务   开启      监听 127.0.0.1:7788
    h 启停    关闭后本界面与网页都会失联，恢复：resguard http on

  Tab 返回展示   q 退出
  ```

  （组内当前值与 overridden 标记来自 `status()` 的 `ControlView` / `MemoryView` / `HttpView`；HTTP 组常驻警示行。）
- **切换键：`Tab`**（来回同一键）。理由：与常见 TUI 分页习惯一致；不占用任何已用字母；单键往返比「一键进、另一键回」少记一半；`Tab` 在 crossterm 里是独立 `KeyCode::Tab`，不会与输入冲突（TUI 无文本输入）。
- **键位（两视图一致，不做上下文相关键位）**：

  | 键 | 行为 | 视图 |
  |---|---|---|
  | `Tab` | 展示 ⇄ 配置 | 两视图（新） |
  | `s` | CPU 启停 | 两视图（保持） |
  | `+` / `-` / `↑` / `↓` | CPU 目标 ±1 | 两视图（保持） |
  | `m` | 内存启停 | 两视图（新） |
  | `h` | HTTP 启停 | 两视图（新） |
  | `1`–`5` | 时间窗（在配置视图按下也生效，切回展示视图看到新窗口） | 两视图（保持） |
  | `q` / `Esc` / `Ctrl-C` | 退出 | 两视图（保持） |

- **键位全局化的理由**：备选方案「控制键只在配置视图有效」会破坏「已验收按键尽量不破坏」的约束（`s`、`+/-` 现在在主屏直接可用），且上下文相关键位在无鼠标的 TUI 里最易造成「按了没反应」的困惑；配置视图的价值在于可发现性（显示当前值与键位提示），不在按键准入。
- **`h` 的自锁语义**：HTTP 关掉后监听器停止，TUI 自己的轮询与请求也随之失败，无法从 TUI 再打开——配置视图常驻警示行明示恢复路径。这是现有 HTTP 开关的固有属性（`resguard http off` 同样让网页失联），不是本轮新造的语义；网页侧同一文案口径（§4.1）。

### 4.3 切视图时的状态保持

- 网页：只切 `hidden`，`state`（`window` / `range` / `history` / `events` / `cpuAsTable` / `memoryAsTable`）原样保留——**时间窗选择不丢**。
- TUI：只换绘制分支，`Model`（`status` / `history` / `events` / `window` / `notice`）原样保留；后台轮询继续跑。
- 两端各有一条测试覆盖「切走再切回，时间窗仍是选择值」。

### 4.4 必须变更的已验收项（需用户裁定，见 §8-4）

- TUI 底部快捷键行文案由 `s 启停   +/- 目标   1–5 时间窗   q 退出` 改为 `Tab 设置   s 启停   +/- 目标   m 内存   h HTTP   1–5 时间窗   q 退出`；`view.rs` 两条精确断言（753、762 行附近）同步改。**行为无变化，纯展示文案**；新文案 80 列放得下。
- 旧网页「控制」面板从展示视图整体移除（控件移入配置视图）；`page.test.mjs` 的 id 清单机制（从 `app.mjs` 的 `byId` 调用提取）自动跟随，无需手工维护。

## 5. 测试与验收标准

| 层 | 必测 |
|---|---|
| proto（`MemoryPatch`） | 反序列化：缺字段 `Keep`、未知字段拒绝、类型错拒绝；序列化：只输出设置的字段，`Keep` 输出 `{}` |
| router（`/api/memory`） | PUT 成功 200 + 视图且 FakeBackend 收到补丁；缺体 / 坏体 400 `field:"body"`；未知字段 400；GET/POST 405；`{}` 空补丁 200 且不改值 |
| settings（写回） | 开关切文件保留注释排版；同值不写盘 `Unchanged`；写不进 `Failed` 且内存生效、`Set(None)` 放弃；重载让位规则（文件被改就让、没改就保留）；`memory()` 生效值 |
| core / shared | `set_memory` 写回 → 事件「内存开关：开/关」→ 返回视图；写回失败记 error 事件；`Backend::set_memory` 全部 FakeBackend 落地 |
| CLI | `resguard memory on/off` 解析；client `PUT /api/memory` 请求形状；`memory_text` 两种文案 |
| TUI 模型 | `Tab` 切视图且其余状态不动；`m`/`h` 发 `Request::SetMemoryEnabled/SetHttpEnabled`；`s`/`+/-`/`1–5`/`q` 两视图行为不变；`apply_memory`/`apply_http` 替换视图且不丢其他字段 |
| TUI 视图 / console | `Tab`/`m`/`h` 的 `key_of` 翻译；设置视图画三组与当前值；快捷键行新文案（两条既有精确断言更新）；切走再切回时间窗不变 |
| 网页 api | `setMemory`/`setHttp` 的方法、路径、请求体 |
| 网页视图 / 页面 | 展示视图面板顺序（磁贴→各核→CPU→内存→事件）在 HTML 源里成立；筛选行位置；配置视图三组 id 齐全（`page.test.mjs` 的 id 一致性机制自动核对）；`switchView` 切 `hidden` 与 `aria-pressed`；切走再切回时间窗不变；内存/HTTP 开关点击发对应 PUT 并把应答写回 `state.status` |
| 整轮门 | `cargo test --workspace`、`cargo clippy --workspace -D warnings`、`cargo fmt --check`、`node --test`、行覆盖率 ≥ 80%、推送后 CI 五作业全绿 |

## 6. 与基线规格和既有文档的关系

- 基线 §5.2（API）、§5.3（TUI）、§5.4（网页）**不改**；本文件是它们的增量。基线 §9 分期表仅按 §8-1 的裁定在 Phase 2 行追加候选条目（随 Task 10）。
- 第 2 轮的文档同步任务（随实现提交，不单独成轮）：README「命令」加 `resguard memory`；DEVELOPMENT.md「六个 API 端点」→ 七个并补一行 `/api/memory`；architecture.md §6 端点清单同步；`docs/README.md` 导航加本规格与本计划两行。
- 新图 `docs/assets/diagrams/memory-switch-flow.svg`：内存开关的调用链（三个触发源 → `PUT /api/memory` → 写回 → 重载 → 控制律下一拍）+ 网页/TUI 两视图结构，随本规格入仓。

## 7. 不做的事

- 内存 `target_percent` 运行时修改（§2.6 裁定后另立）。
- `MemoryView` 加 `overridden` 字段（§8-2）。
- 配置视图编辑 deadband / safety_floor / listen 地址 / worker 数。
- 视图偏好持久化、URL 路由。
- TUI 面板顺序与基线 §5.3 的任何调整；网页筛选行为（时间窗/自定义区间/导出 CSV）的语义改动——只搬家。

## 8. 裁定记录（2026-12-17，裁令人：Assistant）

1. **`target_percent` 对称开放：裁定推迟 Phase 2。** 随实现计划 Task 10 在 roadmap 的 Phase 2 候选表加一行「内存目标运行时修改（网页与 TUI 步进、floor/headroom 联动语义、overridden 徽标对齐）」。
2. **`MemoryView` 加 `overridden`：裁定本轮不加**；并入上条同一候选行，不再单列（写回失败已有 error 事件与 CLI 文本兜底）。
3. **数字键 1–5：确认无误，无需动作。** 此前「时间窗四键 1–4」为抽查口径错误，与规格无关。
4. **快捷键行文案变更：接受**（行为不变、纯文案；两条精确断言同步，见 §4.4）。
5. **筛选行独立成行、放在各核与 CPU 趋势之间：接受**（§4.1）。
6. **HTTP 开关自锁：接受两端开关加常驻警示**，文案口径按 §4.1/§4.2。
7. **端点六→七的文档同步：按实现计划 Task 10 执行。**
