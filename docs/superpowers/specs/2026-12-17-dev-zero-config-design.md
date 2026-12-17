# 开发环境零配置直启 —— 规格增量（条目 9）

> 状态：2026-12-17 起草（文档先行）。实现待用户复核放行；待裁定事项见 §9，放行时一并定案。
> 关联：总览规格 [2026-12-14-resguard-design.md](2026-12-14-resguard-design.md)（基线），实现计划 [2026-12-17-dev-zero-config.md](../plans/2026-12-17-dev-zero-config.md)。

## 1. 背景与目标

今天在开发机上起 daemon 要做三件手工事：`export XDG_RUNTIME_DIR=…`、`mkdir -p` 运行时目录、配置要么 `--config` 指定要么放在用户目录。IDE（RustRover 的 Cargo run，Command 只填 `run -p resguard -- daemon`）与终端 `cargo run` 都做不到「零参数、零环境变量、零手工建目录」直启。

目标：clone 之后两条路都能直接启动 daemon，运行产物落项目内的 `var/`；正式部署（systemd、装好的二进制）行为不变。

范围：

- 配置发现加入项目级候选（§2）；仓库自带开发默认配置与部署模板（§3）。
- 运行时目录由 cargo 注入 + daemon 自动创建末级（§4）。
- `store.path` 相对路径语义与父目录自动创建（§5）。
- 开发期日志薄封装 `scripts/dev.sh`（§6）；产品不加文件日志（已裁定，不变）。

## 2. 配置发现

### 2.1 新的查找顺序

1. `--config PATH`（显式指定；文件必须存在，否则报错——现状规则不变）
2. cwd 逐级向上找 `conf/resguard.toml`（项目级，最近者优先；细则 §2.2）
3. `$XDG_CONFIG_HOME/resguard/config.toml`（未设或为空则 `~/.config/resguard/config.toml`）
4. `/etc/resguard/config.toml`
5. 内置默认值（stderr 提示「没有找到配置文件，全部使用默认值」）

沿袭不变的规则：任一候选**存在**但读不了或不合法 → 报错退出，不往后找（悄悄换配置比启动失败更糟）；显式路径不存在 → 报错。

### 2.2 项目级查找的细则

- 起点 cwd（`std::env::current_dir()`）；取不到这一极端情形就不做项目级查找，继续后面的候选。
- 每级查 `<目录>/conf/resguard.toml`，是文件才读；**第一个命中的即用**（最近者优先），不再向上。
- 向上走到文件系统根为止；不设 `.git` 之类的提前边界（worktree、crate 子目录启动都要能命中，多余的边界规则没有收益）。
- 实现上由 `config_file::Env` 新增 `cwd` 字段承载（测试注入临时目录，不读真实 cwd）；`Env::from_env()` 读 `std::env::current_dir()`。
- **root 实例（euid==0）跳过项目级查找**（launch 层把 `cwd` 置空）：理由与边界见 §2.3。待裁定 D1。

### 2.3 安全考量

- **正式部署不触发**：systemd 单元（`packaging/resguard.service`）没有 `WorkingDirectory`，cwd 是 `/`，`/conf/resguard.toml` 不存在；就算手工设了 `WorkingDirectory`，也指向受控目录。
- **「项目级优先于用户级」的语义**：在某个检出目录树里启动时，树里带的 `conf/resguard.toml` 胜过机器上的用户全局配置。开发机这是想要的（clone 即跑、每个检出自带配置）；代价是「借到别人的配置」：在一个带了恶意 `conf/resguard.toml` 的目录树里以自己的用户身份启动，用的是它的配置而不是自己的。
- **为什么最坏影响限于本机**：`http_listen` 仍强制回环（校验拒绝非回环地址与 0 端口）；全部目标、死区、保留期字段仍有范围校验；HTTP 不对外；单实例锁按运行时目录隔离。最坏后果是以当前用户身份多拉 worker 耗 CPU、把库文件写到该用户可写的任意路径、面板绑到另一个回环端口。
- **root 跳过（D1）的理由**：root 可写全盘，root 实例加载来路不明的项目配置后果远大于用户实例；系统实例本来也不需要项目配置。
- 运行时目录与配置发现解耦：socket 与锁的位置不受配置内容影响。

### 2.4 启动提示与写回目标

- 读到配置文件时，启动阶段向 stderr 打印一行 `resguard: 使用配置文件 <path>`，让零配置场景「到底用了哪份配置」一眼可见（`Source::Defaults` 沿用现有提示）。待裁定 D2。
- 写回规则不变：启动时读到的那个文件就是运行时修改（`PUT /api/control|http|memory`、`resguard http|memory on|off`）的写回目标。项目配置被写回 = 受版本控制的 `conf/resguard.toml` 会变脏，这是预期行为，DEVELOPMENT.md 说明（待裁定 D5 的备选是项目配置拒绝写回）。**2026-12-17 追记**：自「运行时副本」规格增量起，项目配置改为「首次使用复制出 `conf/resguard.runtime.toml` 副本、写回只落副本」，受管文件不再被写脏——本段与 D5 的原口径已被取代。

## 3. 仓库自带的配置文件

### 3.1 `conf/resguard.toml`（开发默认，随仓库走）

```toml
# ResGuard 开发默认配置：clone 后零配置直启用的就是这份（查找顺序见 README「配置」）。
# control 与 memory 都关着：只采样、不拉负载；要试维持行为看 conf/resguard.example.toml。
[control]
enabled = false
target_cpu = 30.0
deadband = 5.0
max_workers = 0
max_cpu_share = 0.0

[memory]
enabled = false
target_percent = 40.0
deadband_percent = 3.0
safety_floor_percent = 12.0

[store]
# 相对路径相对「本配置文件所在目录」解释：conf/../var/data/history.db = 仓库根的 var/data/history.db
path = "../var/data/history.db"
retention_days = 7
auto_cleanup = true

[api]
http_enabled = true
# 7789：避开 agent 验证流程占用的 7788
http_listen = "127.0.0.1:7789"
```

要点：clone 即跑不吃资源（维持全关）；HTTP 面板开着但用 7789；库落 `var/data`。

### 3.2 `conf/resguard.example.toml`（部署模板）

全字段中文注释模板，字段值 = README「配置」一节的默认值（维持全开、7788、`~/.local/share/resguard/history.db` 绝对路径）。首部注释说明：正式部署把它复制到 `~/.config/resguard/config.toml` 或 `/etc/resguard/config.toml` 再改，不要直接改仓库里这份。

### 3.3 锚定测试

新增集成测试解析两份文件并断言关键字段（`conf/resguard.toml`：维持全关、7789、`../var/data/history.db`；`resguard.example.toml`：维持全开、7788、`~` 开头路径）。任何人改坏「clone 即跑」的前提，测试先红。

## 4. 运行时目录

### 4.1 cargo 注入 `XDG_RUNTIME_DIR`

新增 `.cargo/config.toml`：

```toml
[env]
XDG_RUNTIME_DIR = { value = "var/run", relative = true }
```

语义（cargo 官方文档 + 本机 cargo 1.100.1 于 2026-12-17 实测）：

- cargo 在 build 脚本、rustc、`cargo run` / `cargo build` 的进程环境里，把该值替换为「`.cargo` 所在目录的父目录（= 仓库根）+ `var/run`」的**绝对路径**；从 crate 子目录运行同样命中。
- 环境里已有 `XDG_RUNTIME_DIR` 时已有值胜出（默认 `force = false`，本批不加 force）。
- `relative` 需要 cargo 1.74+（cargo 源码 0.74.0 标签已实现且无 nightly 门）；本机 1.100.1。
- IDE 的 Cargo run 走 cargo，注入同样生效。
- `cargo test` 的测试进程也继承注入值，但集成测试对子进程显式设 `XDG_RUNTIME_DIR`（`tests/support/mod.rs`），不受影响。

### 4.2 daemon 自动创建末级（已裁定的落地边界）

- **触发**：`$XDG_RUNTIME_DIR` 已设置且非空、目录不存在。
- **动作**：只创建末级这一层（不递归），权限 `0700`；目录已存在时不动、不收紧已有目录的权限。
- **失败**：报错拒绝启动。运行时目录承载单实例锁与 socket，宁可失败不静默换地方。
- **`$XDG_RUNTIME_DIR` 未设（回退 `/run`）：绝不创建**。`/run` 由系统提供；macOS 上维持现状（报「无法打开锁文件」）。
- 实现位置：launch 层拿锁之前调用新增的 `paths::ensure_runtime_dir`；`lock::acquire` 本身语义不变（仍不创建，现有测试不动）。
- systemd 部署不受影响：用户实例的 `/run/user/<uid>` 由 systemd 提供且已存在；系统实例回退 `/run`，不触发创建。
- 仓库侧：`.gitignore` 把 `var/` 改为 `/var/*` 加 `!/var/README.md`，仓库带 `var/README.md` 说明文件保证 clone 后 `var/` 存在（末级的父目录必须已存在）。待裁定 D3。

### 4.3 注意事项（写进 DEVELOPMENT.md）

- 开发 shell 里不要 `export XDG_RUNTIME_DIR`：已有值优先于 `[env]` 注入，会让 daemon 与 client 落到不同 socket。
- 装好的二进制（不经 cargo）没有注入：开发期 client 命令也用 `cargo run -p resguard -- status` 这类形式跑，保证同一运行时目录。
- unix socket 路径长度有上限（macOS 约 104 字节）：检出目录嵌套过深时 `<仓库根>/var/run/resguard.sock` 可能绑不上；把检出挪浅。本批不做显式检查（YAGNI）。

## 5. 数据目录与 `store.path`

### 5.1 相对路径的语义（待裁定 D4，产品语义变更）

- 校验放宽：`[store] path` 允许**绝对路径、`~` 开头、相对路径**三种形式；空串仍拒绝。原校验（「必须是绝对路径，或以 ~ 开头」）与对应测试随本规格重写——这是规格驱动的语义变更，不是改测试凑实现。
- 相对路径的基准 = **提供这份配置的文件所在目录**：
  - `conf/resguard.toml` 写 `../var/data/history.db` → 仓库根 `var/data/history.db`，与启动时的 cwd 无关（IDE 从 crate 子目录、终端从任何子目录都一致）；
  - `--config` 显式指定时，基准 = 那个文件所在目录（同一规则）；
  - 无配置文件（Defaults）时默认路径是 `~` 开头，不会出现相对；极端情形下相对路径而无文件可作基准 → 报错（不猜 cwd）。
- 用 join 不做 canonicalize：库文件可能尚不存在（canonicalize 要求路径存在）；join 保留 `..` 由文件系统解释，错误信息里路径带 `..` 可接受。
- 备选不采用的理由：以运行时 cwd 为基准（用户原话的回退口径）——IDE 与终端 cwd 不一致时落点不同，违背零配置目标；维持现状拒绝相对——仓库无法带可移植的开发配置。

### 5.2 父目录自动创建与降级的不对称

- `Store::open` 现已 `create_dir_all(parent)`（阶段 2 落地）：行为即「自动创建全部父级」，本批不改代码，只把语义写进文档。
- 失败时按总览规格 §7 降级：daemon 照常启动 + error 事件（只丢历史，采样、控制、面板照常）。
- 与运行时目录的不对称是刻意的：运行时目录没有 → 单实例保护失控（必须拒绝启动）；库文件没有 → 只是历史不可用（可以降级）。

## 6. 日志

产品不写文件日志（已裁定，不变）。新增 `scripts/dev.sh` 薄封装给终端场景：

```sh
#!/bin/sh
# 开发期前台起 daemon，把输出落一份到 var/logs/daemon.log，方便翻看。
# 产品不写文件日志：这只在开发期用；IDE 里跑 daemon 直接看 Run 窗口。
set -e
cd "$(dirname "$0")/.."
mkdir -p var/logs
cargo run -p resguard -- daemon 2>&1 | tee var/logs/daemon.log
```

注意：仓库里此前**没有** `scripts/dev.sh`（也无任何引用），本批是新建而非保留，见待裁定 D6。

## 7. 文档同步清单

| 文档 | 改动 |
|---|---|
| `docs/DEVELOPMENT.md` | 「运行守护进程」整节改写为零配置流程（IDE Cargo run 配置说明、终端 `cargo run` 与 `scripts/dev.sh` 两种跑法）；配置查找顺序与 `[store] path` 相对语义；注意事项（不 export、socket 长度、cargo 1.74+）；FAQ 的运行时目录条目按新行为改口径 |
| `README.md` | 「配置」节开头补查找顺序（含仓库自带 `conf/` 两份文件的角色）与相对路径一句话 |
| 总览规格 §5.1、§6 | 运行时目录末级自动创建一句；配置查找顺序与写回目标补项目级 |
| `docs/architecture.md` §5 | 生命周期要点补「零配置直启与目录自建」一条 |
| `crates/resguard/src/cli.rs` | daemon 子命令的 `--config` doc comment 更新查找顺序 |
| `docs/README.md` | 导航表加本规格与实现计划两行；阅读顺序加一步 |

## 8. 测试策略

- **单元**（config_file / paths / launch / config）：
  - 项目级查找：最近命中、逐级向上到仓库根、cwd 无命中落到用户级、项目文件不合法报错不 fall-through、`cwd = None` 完全跳过；
  - `ensure_runtime_dir`：末级创建且 0700、幂等、父级缺失报错且不建上层、`create=false` 不创建；
  - 校验：相对路径放行、空串仍拒绝；
  - `resolve_store_path`：绝对原样、`~` 展开、相对 join 配置文件目录（join 保留 `..`）、无文件可作基准时报错。
- **集成**（新 `tests/zero_config.rs`，`--config` 显式路径不受影响的现有测试不动）：
  - 启动 stderr 打印「使用配置文件 <path>」（显式路径与项目级各一例）；
  - 零参数启动命中项目级配置（伪仓库树 + cwd 指进子目录）；
  - 运行时目录末级自动创建（`XDG_RUNTIME_DIR` 指向不存在的目录也能起，目录 0700）；
  - 相对 `store.path` 落在配置文件目录的相对位置；
  - 仓库自带 `conf/` 两份文件的锚定断言（§3.3）。
- **手工冒烟**（实现轮收尾）：仓库根与 crate 子目录各跑一次 `cargo run -p resguard -- daemon`，确认 stderr 出现 `conf/resguard.toml` 路径行、socket 在 `var/run`、`http://127.0.0.1:7789/api/status` 可访问、退出后 `git status` 干净（产物都被忽略）。
- **不受影响面**：现有集成测试全部显式 `--config` 且显式设 `XDG_RUNTIME_DIR`；`packaging.rs` 只查单元文件文本；web/TUI/commands 用例不动。

## 9. 待裁定事项

| # | 事项 | 推荐 | 备选 |
|---|---|---|---|
| D1 | root 实例跳过项目级查找 | 是（安全考量 §2.3） | 不跳过（行为更统一，但 root 加载来路不明配置的风险更大） |
| D2 | 启动 stderr 打印「使用配置文件 <path>」 | 是 | 不打印（维持只有 Defaults 才有提示） |
| D3 | `var/` 占位方案：`.gitignore` 改 `/var/*` + `!/var/README.md`，仓库带 `var/README.md` | 是（末级语义严格：只建 var/run 这一层，父目录必须已存在） | daemon 对运行时目录 `create_dir_all`（连父级一起建），`.gitignore` 直接 `var/`、无需占位——但 XDG_RUNTIME_DIR 配错时会替用户在任意位置造目录树 |
| D4 | `store.path` 相对路径：允许，基准 = 配置文件所在目录（conf 里写 `../var/data/history.db`） | 是 | B：以运行时 cwd 为基准（IDE/终端 cwd 不同则落点不同）；C：维持拒绝相对（仓库无法带可移植配置） |
| D5 | 写回目标 = 启动读到的文件（含项目配置，开发期 `conf/resguard.toml` 会变脏）。**2026-12-17 追记：已被「运行时副本」规格增量取代——写回只落副本，受管文件永不被写** | 是（规则不变，文档说明） | 项目配置拒绝写回（新政策） |
| D6 | `scripts/dev.sh` 仓库里不存在：新建薄封装（用户口径「保留」基于它已存在的假设） | 新建 | 不建脚本（终端场景自己重定向） |
| D7 | 本批不新增架构图 | 是（配置查找是有序列表，文字足够） | 给查找顺序画图 |
