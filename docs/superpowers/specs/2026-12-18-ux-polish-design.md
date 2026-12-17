# 体验改善批（条目 16）设计规格

状态：待复核放行（2026-12-18）。分支 `macmini/ux-polish`，基于 origin/main `fdb8b83`。
流程：文档先行，用户复核后才进入实现；勘误从主计划 §11 的 E-103 起编号。

## 0. 背景与用户决定

用户在排队的 Windows 第一步文档轮（`macmini/windows-step1` @ `022c0fa`，已推送并停轮报告）之后排入本批：四项小改进，都不碰控制面与鉴权，不新增端点，不新增 crate：

- **(a) 目标步进按钮按有效边界置灰**。基线：内存开关规格 §9 候选、主计划勘误 E-101——默认死区 5 下目标可达范围是 6–94，但网页/TUI 按 `limits::TARGET_CPU`（1–99）置灰：到 94 时 `+` 不灰，点下去才收到 400。daemon 按与 `config::validate` 同一条 deadband 规则算出有效边界放进 API 视图（CPU 与内存两边），网页与 TUI 按它置灰；CLI 是否也用由我定（本规格 §7：不加命令）。**有效边界计算必须单一来源，不得两处维护。**
- **(b) `MemoryView` 加 `overridden`**（内存开关规格 §8-2 裁定推迟的项）。语义由我定义清楚（§3）：何时为真、写回成功后如何清除、重启后的行为。网页与 TUI 都打标记、样式同现有徽标（§4）。
- **(c) 网页视图偏好持久化**：记住 展示/设置 视图与时间窗；localStorage 还是 URL hash 由我对比后定（§5，含无痕模式与分享链接的取舍）；TUI 不做。
- **(d) 生效配置可视化**：设置视图显示当前生效配置文件的路径与性质（用户级/系统级/项目级/命令行指定/默认值；条目 10/11 并入后追加 运行时副本/受管模板），运行时副本附「删副本回到仓库默认值」注记；状态应答缺该信息就加只读字段，放进现有视图，不新增端点（§6）。

与本批重叠的未合并工作：条目 10/11（`macmini/runtime-copy-and-memory-target` @ `bbb3684`，待用户独立复核）给内存目标加运行时步进与运行时副本。本规格按 main 的代码设计，§10 说明合并后的衔接点；实现轮开始前按当时最新 main 重基。

## 1. 范围与非目标

做：(a)(b)(c)(d) 四项，全部是「把已有的规则/状态诚实地画出来」，不改控制算法、不改校验语义（只把校验改写成调用同一谓词）、不改路由与鉴权。

不做（§12 详列）：URL hash 深链、固定区间与表格开关持久化、TUI 偏好持久化、CLI 目标步进命令、内存 deadband 与 target 的联动校验、deadband / safety_floor / listen 地址的运行时修改、Windows。

## 2. 有效目标边界：单一来源

### 2.1 规则（实数谓词，住在 resguard-core 的 config 模块）

```rust
/// CPU 目标对死区的合法性：必须严格落在死区窗口里（validate 现行的 cross-field 规则）。
pub fn cpu_target_valid(target: f32, deadband: f32) -> bool {
    target > deadband && target < 100.0 - deadband
}

/// 内存目标对安全底线与预留的合法性（validate 现行的 cross-field 规则）。
pub fn memory_target_valid(target: f32, safety_floor_percent: f32) -> bool {
    target + safety_floor_percent + MEMORY_HEADROOM_PERCENT <= 100.0
}
```

`validate` 的两条 cross-field 检查改写成调用谓词，**错误消息逐字不变**（现有测试锚定：「必须小于 min(target_cpu, 100 − target_cpu)，实际 {deadband}」「target_percent + safety_floor_percent 须不超过 {100.0 − MEMORY_HEADROOM_PERCENT}」）；`in_range` 检查保持原样。改写是等价的：`deadband >= min(t, 100−t)` ⟺ `!(t > deadband ∧ t < 100−deadband)`。

### 2.2 步进的整数边界（由同一谓词导出）

```rust
/// 目标步进的整数边界：区间内每个整数都合法，区间外都不合法。
/// （1.0..=99.0 的 in_range 与 2.1 的谓词的合取，对整数的等价形式。）
pub fn cpu_target_step_bounds(deadband: f32) -> (u32, u32) {
    let low = 1u32.max(deadband.floor() as u32 + 1);
    let high = 99u32.min((100.0 - deadband).ceil() as u32 - 1);
    (low, high)
}

pub fn memory_target_step_bounds(safety_floor_percent: f32) -> (u32, u32) {
    let high = 99u32.min((100.0 - MEMORY_HEADROOM_PERCENT - safety_floor_percent).floor() as u32);
    (1, high)
}
```

推得：整数 n 合法 ⟺ `n > ⌊deadband⌋` ∧ `n < 100 − deadband` ∧ `1 ≤ n ≤ 99` ⟺ `low ≤ n ≤ high`。内存侧：n 合法 ⟺ `n ≤ ⌊92 − safety_floor⌋` ∧ `n ≥ 1`。deadband 与 safety_floor 都被 `validate` 限制在很小范围（deadband ≤ 20、safety_floor ≤ 50），区间恒非空，不存在要特殊处理的空区间。

**单一来源由测试强制，不靠约定**：属性测试枚举 deadband ∈ {0.0, 0.5, 1.0, 3.0, 5.0, 12.0, 20.0}、safety_floor ∈ {1.0, 8.0, 12.0, 30.0, 50.0}，对 n ∈ 0..=100 逐个断言「谓词 + in_range 判定合法 ⟺ 落在步进边界内」。两端公式错了测试必红。

### 2.3 协议字段

```rust
/// 目标步进的整数边界（§2.2）：区间内每个整数都过校验。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetBounds {
    pub low: u32,
    pub high: u32,
}
```

- `ControlView.target_bounds: Option<TargetBounds>`、`MemoryView.target_bounds: Option<TargetBounds>`。`status()` 恒填 `Some`；`Option` 只是让测试夹具（`..Default::default()`）与「应答缺字段」的防御路径可表达，不是业务状态。
- 消费端（网页、TUI）拿到 `None`/JSON `null` 时按「步进不可用」处理：按钮置灰、按键不发请求。没有客户端本地的兜底公式——那会变成第二个来源。
- CLI：`resguard status --json` 原样携带，不加新命令（§7）。

### 2.4 前端消费

- **网页**（`model.mjs`）：`nextTarget(control, step)` 改为从 `control.target_bounds` 取界；`TARGET_RANGE` 导出删除（连同它的测试）。`renderControl` 的置灰逻辑不变（`nextTarget` 返回 `null` 就灰）。
- **TUI**（`model.rs`）：`nudge` 改为从 `control.target_bounds` 取界；测试夹具 `at()` 带上边界。

## 3. `MemoryView.overridden`：语义

**定义**：`MemoryView.overridden = true` ⟺ 内存 `enabled` 的**生效值与配置文件里的值不一致**，即存在一次运行时修改还没有被确认写进文件。与 `ControlView.overridden` / `HttpView.overridden` 完全同一口径（settings.rs 模块注释的既有语义），实现为：

```rust
/// 内存开关的生效值与配置文件不一致（写回失败）。
pub fn memory_overridden(&self) -> bool {
    self.pending.memory_enabled.is_some()
}
```

**生命周期**（问过的三点都答）：

| 时刻 | overridden |
|---|---|
| `PUT /api/memory` 改了开关（写回成功与否） | true——pending 在，就是「不一致」 |
| 写回成功、调用方把写回的文件当一次重载交回（现行 Task 31 时序） | false——`after_reload` 发现文件值已变，丢弃 pending |
| 写回失败 | 保持 true，直到上述确认或显式放弃 |
| `SIGHUP` 重载，文件值与生效值一致 | false（`after_reload` 现行规则：文件键没变才保留 pending） |
| `Patch::Set(null)` 显式放弃修改 | false（`settle` 返回 `None`） |
| 重启 | false——pending 只在内存里 |

写回成功到重载确认之间的一秒级窗口里 overridden 仍为 true：这是 `ControlView` 现状同款时序，不改（写回成功后调用方马上交重载，窗口在实践中不可感知）。

## 4. overridden 的前端标记

**现状**：协议里 `ControlView` / `HttpView` 的 `overridden` 早就有，网页与 TUI 从未画过。本轮内存组拿到自己的字段，标记按三组统一补齐（待裁定 D1，推荐三组都标），避免「内存有标、CPU 没标」的不对称。

- **网页**：设置视图三组的状态行旁各加一枚标记，hidden 默认。DOM 与样式（文字一律正文色，图标带状态色——执行约定第六条）：

  ```html
  <span id="control-flag" class="flag" hidden><span class="flag-icon">!</span>运行时修改，未写回</span>
  ```

  `.flag-icon { color: var(--warning); font-weight: 700; }`——`--warning` 是 chip 警告色的既有变量（不随主题变）。「样式同现有徽标」即指这一套 chip 的状态色语言。`app.mjs` 的 `renderControl` / `renderMemory` / `renderHttp` 各按自己视图的 `overridden` 摘挂 `hidden`；`page.test.mjs` 的 id 清单核对自动覆盖新元素。
- **TUI**：设置视图三组的 detail 行尾部追加「（运行时修改，未写回）」，纯文本、不加色——警告色的加粗在 TUI 留给事件与提示行（`view.rs` 注释的既有约定：黄字在白底终端看不见），这里只是说明现状。

## 5. 视图偏好持久化：localStorage

**载体对比**（用户指定要写清的取舍）：

| 维度 | localStorage（选定） | URL hash |
|---|---|---|
| 持久性 | 同源跨会话保留 | 只随链接/书签走，不带就没有 |
| 无痕模式 | 会话内可用，会话结束清空——偏好回默认，无害 | 同样可用 |
| 分享链接 | 不进 URL，地址干净 | 能分享「设置视图 + 6 小时窗」的深链；但这是本机回环的管理页，分享场景几乎没有，且偏好会出现在截图/日志的 URL 里 |
| 监听端口改变 | 偏好丢失（origin 含端口） | 书签本身连不上，同样失效 |
| 实现复杂度 | 一次读写一个键 | 要处理 hashchange、history 交互、与 `renderView` 的时序 |

**结论**：localStorage。hash 的深链门留着——以后想加，按「hash 优先、localStorage 兜底」叠加即可，不冲突；本轮不做（YAGNI）。

**设计**：

- 新模块 `web/prefs.mjs`：`loadPrefs(storage)` 与 `savePrefs(storage, prefs)`，storage 作参数注入；`app.mjs` 传 `window.localStorage`。Node 测试用 `Map` 假体（执行约定：要真的浏览器的部分不在 Node 里测，纯逻辑要能测）。
- 键 `resguard.prefs.v1`，值 `{"view":"dash|settings","window":"min5|min15|hour1|hour6|day24"}`。读取时白名单校验，不认识的值丢弃该项、回到默认——存储里的东西是不可信输入。
- 保存时机：`switchView` 与 `chooseWindow`；载入时机：`start()` 首次渲染之前。
- 范围：只持久化视图与时间窗（brief 原文范围）。固定区间是一次性分析动作，不持久化；表格开关同理；TUI 不做（brief 明说）。

## 6. 生效配置可视化

### 6.1 协议

```rust
/// 生效配置的来源。只读；`/api/status` 随状态给出。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigView {
    /// 生效配置文件的路径；没有配置文件（全部取默认值）时为 null。
    pub path: Option<String>,
    /// 来源种类：`explicit` / `project` / `user` / `system` / `defaults`。
    /// 消费端遇到未知值时原样显示字符串（向后兼容：条目 10/11 并入后追加 `runtime-copy` / `managed-template`）。
    pub kind: String,
}
```

`StatusResponse` 加 `pub config: ConfigView`。kind 取英文 snake_case（协议层与 zone/phase 同风格），中文标签是各前端的展示层（§6.3）。

### 6.2 来源的判定（住在 config_file.rs）

```rust
/// 配置文件的来源种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin { Explicit, Project, User, System }

impl Origin {
    pub fn as_str(self) -> &'static str { … }
}
```

`Source::File` 加 `origin: Origin` 字段；`resolve` 的候选表带来源标记（`Vec<(PathBuf, Origin)>`），命中哪个桶就是哪种。`Source::Defaults` 不带路径。daemon 侧：`launch.rs` 把 `(path, origin)`（或 Defaults 时的 `None`）放进 `Parts` 新字段，`DaemonCore` 存下并在 `status()` 里给出 `ConfigView`。写回目标（`config_path`）的现行语义不变——本字段只描述「生效值从哪来」。

### 6.3 展示

- **网页**：设置视图加「配置来源」块（`.panel` + 一行状态文字），文案在 `view.mjs` 的纯函数 `configControlText(config)`（Node 可测）：

  | kind | 文案 |
  |---|---|
  | explicit | `配置文件 {path}（命令行指定）` |
  | project | `配置文件 {path}（项目级，仓库自带）` |
  | user | `配置文件 {path}（用户级）` |
  | system | `配置文件 {path}（系统级）` |
  | defaults | `没有配置文件：全部取默认值` |
  | 未知值 | `{kind}` 原样 |
  | runtime-copy（条目 10/11 之后） | `运行时副本 {path}；删掉副本并重启，回到仓库默认值` |

  「删副本回到仓库默认值」注记挂在 runtime-copy 上：main 上该取值不出现，文案规则先定好，条目 10/11 并入后自动生效。
- **TUI**：设置视图加一行 `settings_group("配置来源", 性质标签, 路径, "")`（defaults 时路径位是「没有配置文件」）。

## 7. 步进语义与 CLI

- **步进只落在整数**：向上 = `⌊target⌋ + 1`，向下 = `⌈target⌉ − 1`；候选出界（§2.2 的整数边界）→ 无请求、按钮灰。文件里的分数目标（如 30.5）在第一次步进后归整到整数（30.5 上→31、下→30）。现行实现是 `target ± 1.0` 保分数（30.5→31.5），本设计放弃这种累积：整数步进让「边界上按钮置灰」有唯一确定的判定（§2.2 等价性），分数步进的边界判定要在前端复刻实数谓词——那正是要消灭的第二个来源。分数目标只能来自配置文件，影响面小（待裁定 D2）。
- **CLI 不加命令**：现在没有目标步进子命令（`resguard memory` 只有 on/off，CPU 目标只能走网页/TUI/直接改配置文件）；`status --json` 自动带上边界与 config 段。按 brief「CLI 是否也用由我定」：不加。

## 8. 测试策略

五步 TDD，每任务一提交，测试失败改实现不改测试语义。分层测试点：

- **resguard-core config**：谓词单测；§2.2 等价性属性测试；`validate` 改写后消息逐字不变的回归（现有测试全绿即锚定）。
- **resguard-api proto**：serde 往返——`target_bounds` 的 JSON 形状（`{"low":6,"high":94}`）、`config.kind` 往返、缺字段时的 `Option` 语义。
- **daemon**：`memory_overridden` 三态（无 pending / 有 pending / 重载确认后清除）；`status()` 新字段（control/memory 的 bounds、memory overridden、config 段）；`launch` 的来源传递（Defaults → `kind = "defaults"`、`path = null`；explicit → `kind = "explicit"`）。
- **web**（Node）：`model.test.mjs` 的 `nextTarget(control, step)` 等价表（边界、缺界、分数归整）；`prefs.test.mjs`（合法值、非法值丢弃、缺项、坏 JSON）；`view.test.mjs` 的 `configControlText` kind 表。
- **TUI**：`model.rs` 的 `nudge` 改写测试（夹具带 bounds；缺界不发请求）；`view.rs` 渲染断言（标记文案、配置来源行）。
- **收尾门**：`cargo fmt --check`、`clippy -D warnings`、全 workspace `cargo test`、`node --test`（37 + 新增）、musl 交叉编译、llvm-cov 报 Lines 列。

## 9. 文档同步

| 文档 | 改动 |
|---|---|
| `docs/README.md` | 导航表加本规格与实现计划两行（状态「待复核放行」），阅读顺序追加条目 |
| `docs/architecture.md` §6 | `/api/status` 行补一句：应答携带 CPU/内存有效步进边界、overridden 标记与生效配置来源 |
| `README.md` 配置节 | 补一句：面板设置视图显示当前生效配置的来源与路径 |

`docs/DEVELOPMENT.md` 无前端模块清单，无必改项。

## 10. 与条目 10/11 的衔接

条目 10/11（`bbb3684`，待用户复核）并入 main 后，本批四处衔接点：

1. **内存目标步进**：该分支的网页/TUI 步进直接消费 `MemoryView.target_bounds`（本批已备好）；其内存校验规则（target + safety_floor + headroom）与本批 `memory_target_valid` 是同一条——若其实现带了第二个来源，合并后以本批谓词为准收编。
2. **`memory_overridden()`**：扩为 `pending.memory_enabled.is_some() || pending.memory_target_percent.is_some()`（该分支给 Overrides 加了内存目标 pending）——一行改动，语义定义不变（§3 的口径照套）。
3. **配置来源**：该分支的运行时副本/受管模板给 `Origin` 追加两个变体（`RuntimeCopy` / `ManagedTemplate`），`configControlText` 的 runtime-copy 文案行（§6.3）与「删副本」注记随之生效。
4. **重基**：本分支实现开始前若条目 10/11 已并入 main，实现计划的重基步骤里把 1–3 一并接上；否则按四类 kind 落地，副本 kind 留给该分支。

## 11. 待裁定（D-list）

| # | 事项 | 推荐 |
|---|---|---|
| D1 | overridden 标记的范围：只标内存组（brief 字面）还是三组统一标（控制与 HTTP 的字段协议里早已有、只是没画过） | **三组统一标**：同一口径、改动同样小，避免不对称 |
| D2 | 分数目标（只能来自配置文件）第一次步进后归整到整数，而不是 ±1.0 保分数累积 | **归整**：边界置灰才能有唯一确定的判定（§7）；现行分数步进在边界附近行为含混（30.5 上→31.5 合法、但 94.5 上→95.5 被 400） |

## 12. 不做什么

- URL hash 深链、路由集成（§5 只留门）
- 固定区间（range）与表格开关的持久化
- TUI 的偏好持久化
- CLI 目标步进命令
- 内存 deadband 与 target 的联动校验、`MemoryPatch.target_percent`（条目 10/11 的范围）
- deadband / safety_floor / listen 地址的运行时修改
- Windows（条目 12 范围）

## 13. 勘误

实现期发现本规格与代码事实不符处，按主计划 §11 勘误表记 E-103 起的条目，不在本文就地改写历史。
