# 规格增量：项目配置的运行时副本（条目 10）与内存目标运行时修改（条目 11）

> 2026-12-17 文档先行轮。状态：**待复核放行**——放行前不写任何实现代码。实现计划见 [2026-12-17-runtime-copy-and-memory-target.md](../plans/2026-12-17-runtime-copy-and-memory-target.md)。本文件是总览（[2026-12-14-resguard-design.md](2026-12-14-resguard-design.md)）与「开发环境零配置直启」「内存开关与两视图」两个规格增量的增量；与其冲突之处以本文件为准（并在各原文件的相应位置追记）。

## 0. 背景

两条用户原话（Orca 条目 10、11）：

1. 「现在 ide 启动用的配置文件，是收到 git 管理的，ide 运行时能不能 copy 一份 runtime 配置并加到 git 忽略中」
2. 「另外，web 控制面板，没有针对内存占用率配置的表单？」

条目 11 的范围已确认：**四端一起做**——API、网页、CLI、TUI。此前裁定（内存开关规格 §8-1，2026-12-17）把 `target_percent` 推迟到 Phase 2，本轮提前实现；原裁定在内存开关规格 §8 追记，总览 §9 Phase 2 行改写。

---

# 第一部分 条目 10：项目配置的运行时副本

## 1. 问题与目标

`conf/resguard.toml` 受版本控制，而运行时修改（`PUT /api/*`、`resguard memory|http`、TUI 按键）写回启动时读到的那个文件（零配置直启规格 D5）。开发期改目标、关开关都会把受管文件写脏，`git status` 变脏，还可能被顺手提交进仓库。

目标：用到项目级配置时，首次自动复制为运行时副本 `conf/resguard.runtime.toml` 并加入 `.gitignore`；之后启动优先用副本；运行时写回只写副本；**受管的 `conf/resguard.toml` 永不被 daemon 写**。

## 2. 查找顺序（更新后）

```
--config PATH
  → cwd 逐级向上：每一级先看 conf/resguard.runtime.toml（存在即用，写回目标 = 它）
    → 同目录的 conf/resguard.toml（还没有副本时：先复制出副本，再改用副本）
  → $XDG_CONFIG_HOME/resguard/config.toml（未设则 ~/.config/resguard/config.toml）
  → /etc/resguard/config.toml
  → 内置默认值
```

两条既有规则原样保留：

- **最近者优先**（git 风格逐级向上，命中即停，不再向上）；
- **存在但不可用即报错，不向后找**（「存在但非法拒启」）。

## 3. 副本的生成与使用语义

1. **逐级「同目录」配对**：向上走的每一层目录里，先查 `conf/resguard.runtime.toml`，再查 `conf/resguard.toml`；同一层里副本优先，命中任一即停。副本只与**同目录**的模板配对：内层只有模板、外层恰有别的副本时，命中的是内层模板，副本也就建在内层——不跨级借用（理由：副本从同目录模板派生，跨级配对会把两个目录的基准搅在一起，`store.path` 相对基准也随之错位）。
2. **复制是字节级复制**：注释、排版原样保留，用户可以在副本与模板之间 diff。
3. **先校验后复制**：模板先过一遍解析与校验（与「存在但非法拒启」同一套规则）；不合法的模板直接报错退出，**不留下坏副本**。合法才写副本，之后走正常的「读文件 → 解析」路径（副本被再读一遍，内容就是刚校验过的模板）。
4. **副本已存在**：直接用，不再碰模板（模板后来改了什么与本轮启动无关，见 §4-D2）。
5. **副本存在但不可用**（读不了、解析失败、校验失败）：报错退出，报的是副本的路径与原因。恢复办法：修好或删掉副本。这与「任何候选存在但非法 → 拒启」是同一条规则，副本没有特权。
6. **副本存在而模板消失**：副本照用（它已经是生效配置；模板只是它的出生证明）。
7. **副本的写入**：走 `config_write` 的原子写（同目录临时文件 + 改名 + fsync），新建文件权限 0644。
8. **`.gitignore`**：追加精确路径 `/conf/resguard.runtime.toml`。walk-up 在**别的**检出里生成的副本由那个仓库自己忽略；给模板仓库的文档（README）会写明这一行。

## 4. 设计裁定

- **D1 复制失败 → 拒启报错**（推荐，与用户倾向一致）。错误信息给出三条出路：把检出设为可写、`--config` 指一份可写的配置、或改用用户级配置。
  评估过的场景：
  - *CI 与测试*：不受影响。现有集成测试全部显式传 `--config`，不走项目级查找；e2e 容器同样显式传。
  - *真正只读的检出*（只读挂载、部分沙箱）：`.cargo/config.toml` 注入的 `XDG_RUNTIME_DIR` 指向检出内的 `var/run`，daemon 随后就会在创建运行时目录这一步失败——检出只读时 daemon 本来就跑不起来，配置一步提前报错只是把失败点提前、原因说得更明确。
  - *备选（未采纳）*：副本建不出来就退化成「模板只在内存、没有写回目标」（现有 `WriteError::Nowhere` 语义）。多出一种运行状态，且「为什么我的修改重启后丢了」远不如启动时报错直白。
- **D2 副本不自动同步**（推荐）。模板后来改了字段，副本保持原样——副本的用途就是「本地的运行时差异」，自动同步会覆盖用户在副本里的修改，违背用途。文档写明：**想用仓库默认值就删掉副本**。
- **D3 副本在拿单实例锁之前创建**（推荐，即放在配置查找阶段）。零配置直启规格 M3 的「不留痕迹」针对**运行时目录**（socket、锁文件）；副本是内容与模板一致的幂等派生文件，且首个实例启动时已经创建——第二个实例再启动时副本已存在，不会重复创建。换来的是 `Source::File` 保持单一形态，watch / 重载 / 写回零改动。
- **D4 创建副本时打一行启动提示**（推荐）。副本是凭空多出的文件，说明来龙去脉（「运行时修改只写副本；想用仓库默认值就删掉它」），避免「这是什么文件」的困惑。打印在零配置直启 D2 的「使用配置文件」行之前。
- **D5 `.gitignore` 用精确路径**（推荐）：`/conf/resguard.runtime.toml`，不用 `*.runtime.toml` 通配——精确路径不会误伤将来别的同名意图，也不依赖目录层级。

## 5. 不变的行为

- **零配置直启 D1**：root 实例跳过项目级查找 → root 不创建副本、不写任何项目文件。
- **零配置直启 D2**：启动 stderr 打印实际使用的文件——用了副本时打印的就是副本的路径。
- **`--config`、用户级、系统级配置**：行为不变，仍直接读写原文件。文档注明：显式 `--config conf/resguard.toml` 指向受管模板时仍会写它——这是使用者的显式选择。
- **watch 与热重载**：文件监听仍是「配置文件所在目录」（= `conf/`，副本与模板同目录）；重载读的是副本。改模板不触发生效内容的变化（副本没变，L3 去重不动）。
- **`store.path` 相对基准**（零配置直启 D4）：副本与模板同目录，基准不变。
- **受管模板的权限与内容**：daemon 对它只读；`std::fs` 层面不设只读位（那会妨碍用户自己编辑），语义约束在 daemon 的行为里。

## 6. 文档同步清单（条目 10）

| 文件 | 改什么 |
| --- | --- |
| `README.md` 配置节 | 查找顺序句加入副本语义；受管文件永不被写；删副本回到仓库默认值 |
| `docs/DEVELOPMENT.md` | 「运行守护进程（零配置直启）」加一条副本说明；FAQ「改了配置不生效」补一句：项目级场景生效的是副本 |
| 总览 `docs/superpowers/specs/2026-12-14-resguard-design.md` §6 | 查找句（2026-12-17 增量）加入副本；写回句去掉「会被运行时修改写脏，属预期」，改为副本语义 |
| `docs/superpowers/specs/2026-12-17-dev-zero-config-design.md` | §D5 与相关段落追记「2026-12-17 起被本增量取代」 |
| `docs/architecture.md` §5「零配置直启与目录自建」 | 追加副本一句 |
| `crates/resguard/src/cli.rs` | `daemon --config` 的文档注释更新查找描述 |
| `.gitignore` | 追加 `/conf/resguard.runtime.toml` |
| `docs/README.md` | 导航与本规格/计划的行、阅读顺序 |

---

# 第二部分 条目 11：内存目标运行时修改

## 7. 范围（已确认：四端一起做）

| 端 | 内容 |
| --- | --- |
| API | `MemoryPatch` 加 `target_percent: Patch<f32>`；校验复用 `config::validate`；越界 400 |
| 网页 | 内存组加 − / 目标值 / + 步进（与 CPU 组同样式）；去掉「内存目标只读」提示 |
| CLI | `resguard memory on|off|target <PERCENT>` |
| TUI | 设置视图内存组步进键（`←/→`，与 CPU 的 `+/-` 对称）；去掉只读提示文案 |

维持 Phase 2 不扩范围：步进按钮按有效边界（headroom 联动）置灰——本轮置灰边界仍是 1 / 99，headroom 越界由后端 400 报在提示行，与 CPU 目标行为一致。

## 8. API 与协议

`MemoryPatch`（`crates/resguard-api/src/proto.rs`）：

```rust
pub struct MemoryPatch {
    pub enabled: Patch<bool>,
    pub target_percent: Patch<f32>,
}
```

- 沿用 `Patch<T>` 与手写 `Serialize`：只输出请求里已设的字段；`null` 仍表示「放弃这个字段上写回失败的修改」。
- `deny_unknown_fields` 不变：`{"target":"30"}`、`{"extra":1}` 仍是 400（field `body`）。
- `Backend::set_memory` 签名不变；`MemoryView` 不加字段（`target_percent` 本来就在应答里；`overridden` 徽标维持 Phase 2 候选）。

## 9. 校验与写回（settings 层）

`set_memory` 从「布尔开关，无校验」升级为与 `set_control` 同构：

1. `Overrides` 加 `memory_target_percent: Option<Pending<f32>>`；`Settings::memory()` 的生效 `target_percent` 现在叠加未写回的修改；`after_reload` 按同一条 `keeps` 规则让位或保留。
2. 校验**复用 `config::validate` 同一条规则**：`target_percent` 在 1–99（`limits::TARGET_PERCENT`），且 `target_percent + safety_floor_percent + MEMORY_HEADROOM_PERCENT ≤ 100`（safety_floor 不动，随文件里的值参与校验）。构造候选 `Config`（生效值含本次请求）跑全量校验——不满足时返回 `ConfigError { field: "memory.target_percent", message: … }`，core 层转成 400，**与 CPU 目标被拒同款**（字段名 + 原因，错误文案来自 `config::validate`，API 与配置文件报的是同一套错）。
3. 写回 `memory.target_percent`（`toml_edit` 按原文改值，注释排版保留；`f64_for_toml` 保证 `45.0` 不写成 `45.299…`）。写回后走同一条「配置重载」路（L3 去重），下一拍生效。
4. `candidate` 泛化为吃整个 `Overrides`（control 与 memory 两个 section 各自叠加），`set_control` / `set_memory` 共用——校验看到的永远是完整生效配置。
5. 开关关着时改目标：允许，写回并生效（控制律关着时不拉 holder；重开后按新目标走）。这与配置文件语义一致：文件里的 `target_percent` 与开关本来就是独立字段。

## 10. CLI

```text
resguard memory on|off|target <PERCENT>
```

- `Memory` 子命令从「一个 `Switch` 位置参数」改为**子命令组**：`MemoryAction { On, Off, Target { percent: f32 } }`。用户可见的 `resguard memory on` / `resguard memory off` 完全兼容。
- `target` 的 `percent` 是 `f32` 位置参数（`value_name = "PERCENT"`）。**CLI 不做本地范围检查**：范围唯一事实来源在守护进程的 `config::validate`，越界时守护进程回 400，CLI 把 `memory.target_percent：原因` 打到 stderr、退出码 1（与 `cleanup --older-than` 的模式一致：clap 只管类型，范围在服务端）。
- 输出：`target` 用新的一行文案（`内存目标已改为 45.0%…`，开关关着时注明当前关闭、开启后生效）；`on|off` 输出不变（`memory_text`）。

## 11. TUI

- 键位：**`←` 调低内存目标、`→` 调高内存目标**，每次 1 个百分点，全局生效（与 `↑/↓` 调 CPU 目标同模式）。理由：与 `↑/↓` 成对，方向语义零学习成本；现有键位（q/Esc、Ctrl-C、s、+/=、-/_、↑/↓、1–5、Tab、m、h）无一冲突。
- `Key` 枚举加 `MemoryUp` / `MemoryDown`；`Request` 加 `SetMemoryTarget(f32)`；`run.rs` 分派为 `MemoryPatch { enabled: Keep, target_percent: Set(Some(v)) }`，应答 `apply_memory` / 失败写提示行（「内存请求失败：memory.target_percent：…」）。
- 设置视图内存组：详情从「目标 40.0%（只读，改目标请编辑配置文件）」改为与 CPU 组同构的「目标 40.0%（死区 3.0%）」；键位提示行 `m 启停    ←/→ 目标`。
- **全局快捷键行不加字**：现行为 68 列，加「←/→ 内存目标」约 83 列，80 列终端会被截断、丢掉行尾的 `q 退出`。键位只在设置视图内存组的提示里展示（这本来就是使用这些键的地方）。
- 目标夹取用 `limits::TARGET_PERCENT`（1–99），与 `nudge` 的 CPU 版同构（抽一个共用的 `nudged(target, delta, range)`）。

## 12. 网页

- `index.html` 内存组复制 CPU 组的步进结构：`#memory-target-down`（−）、`#memory-target`（目标值）、`#memory-target-up`（+），`role="group" aria-label="目标内存"`；删除 `<p class="note">内存目标只读…</p>`。
- `app.mjs`：`renderMemory` 同时管步进（到 1 / 99 置灰，复用 `nextTarget`——它已经按 `TARGET_RANGE [1,99]` 夹取）；发送走统一的 `sendMemory(patch)`（开关与目标共用，应答换掉状态里的 memory 段、撤提示、失败写提示行）。
- `api.mjs`：`setMemory` 的注释更新为 `{{ enabled?, target_percent? }}`。
- `view.mjs`：`memoryControlText` 去掉「只读」措辞（`内存控制已开启，目标 40.0%`），与 TUI 同口径。
- 读屏与键盘可达性与 CPU 组一致（原生 `button`，同一样式类）。

## 13. 事件文案（用户可见，故意变更）

`core.set_memory` 的 control 事件从「内存开关：开/关」改为与 CPU 的「CPU 控制更新：…」同构的：

```text
内存控制更新：enabled = true，target_percent = 40.0
```

理由：现在一个端点管两个字段，一条事件报告两个生效值，与 CPU 完全对称；旧文案只覆盖开关。受影响的既有测试随之更新（属计划内变更，不是改测试凑通过）。

## 14. 文档同步清单（条目 11）

| 文件 | 改什么 |
| --- | --- |
| 总览 §5.2 | 写回句与 API 表的 `/api/memory` 行加入目标；§5.3 TUI 快捷键加 `←/→` |
| 总览 §9 Phase 2 行 | 改写：内存目标运行时修改已提前实现，条目余下部分（floor/headroom 联动置灰、`MemoryView.overridden`）仍留 Phase 2 |
| 内存开关规格 §8 | 裁定 ① 追记「已提前实现（2026-12-17）」 |
| `docs/architecture.md` §6 API 表 | `/api/memory` 行加 `target_percent` |
| `docs/DEVELOPMENT.md` | API 示例加一条改目标的 curl |
| `README.md` 命令表 | `resguard memory on|off|target PERCENT` |
| `docs/README.md` | 同第一部分（一条导航行覆盖两条目） |

## 15. 测试策略

- **单元**：`proto.rs`（补丁解析/序列化/拒绝）；`settings.rs`（目标写回保注释、等于文件值不写、越界拒绝不动文件、写回失败留在内存、重载让位/保留）；`config_file.rs`（副本生成/优先/不合法模板不留副本/复制失败报错/逐级配对）；`commands/text.rs`（`memory_target_text`）；TUI `model`/`console`/`view`/`run`（键位、夹取、补丁、文案）。
- **集成**：`tests/zero_config.rs` 加一条端到端：伪仓库里不传 `--config` 启动 → 副本生成、stderr 提示、启动信息用副本 → 经 socket 改目标 → **副本变了、受管模板一个字节没动**。
- **网页**：`node --test web/test/*.test.mjs`——`api.test.mjs`（`target_percent` 请求体）、`view.test.mjs`（`memoryControlText` 新文案）、`page.test.mjs`（新元素 id 自动核对 + 显式断言）。
- **门**：整轮 `cargo test` / `clippy -D warnings` / `fmt`、node 全绿、`cargo llvm-cov --workspace --fail-under-lines 80`（**覆盖率看 Lines 列**）、CI 五作业全绿。

## 16. 待裁定事项

| # | 事项 | 推荐 | 备选 |
| --- | --- | --- | --- |
| D1 | 副本创建失败（只读检出等） | **拒启报错**，错误信息给三条出路 | 退化为模板只在内存、写回目标 None |
| D2 | 副本落后于模板（模板改了字段） | **不自动同步**；文档写明「删副本回到仓库默认值」 | 启动时检测字段差异并同步（会覆盖本地修改） |
| D3 | 副本创建的时机 | **配置查找阶段（先于单实例锁）**；M3 的「不留痕迹」指运行时目录，副本幂等且首个实例必已创建 | 拿锁之后再复制（`Source` 要拆出「待复制」形态，watch/写回连带改动） |
| D4 | 创建副本时的提示 | **打一行 stderr**（说明副本用途与删除办法） | 静默 |
| D5 | `.gitignore` 模式 | **精确路径 `/conf/resguard.runtime.toml`** | `*.runtime.toml` 通配 |
| D6 | 「同目录」的逐级解释 | **每级先副本后模板，不跨级借用** | 先全链找副本、再全链找模板 |
| D7 | 内存事件文案 | **改为「内存控制更新：enabled = …，target_percent = …」**（与 CPU 对称；既有测试随之更新） | 保留「内存开关：开/关」，改目标时另发一条 |
| D8 | CLI 形态 | **`resguard memory on|off|target <PERCENT>`**（子命令组，`on|off` 用户面兼容） | 位置参数扩展（`resguard memory target 45` 与 Switch 枚举混排，解析歧义） |
| D9 | TUI 键位 | **`←/→` 内存目标**（全局生效；全局快捷键行不加字防 80 列截断，键位在设置视图内存组提示） | `,` / `.`（无方向联想） |
| D10 | 网页/TUI 步进置灰边界 | **维持 1 / 99**；headroom 越界由后端 400 报在提示行（与 CPU 一致） | 按 `safety_floor` 联动置灰（Phase 2 候选，本轮不扩） |
