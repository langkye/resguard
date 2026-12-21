# 开发指南

面向要在本机编译、运行、调试 ResGuard 的开发者。命令与路径都以当前代码为准（逐条实测通过）。

## 环境准备

- Rust stable（rustup 安装；实测 `rustc` / `cargo` 1.100.1）。
- 交叉编译用 zig 与 cargo-zigbuild（实测 zig 0.17.1、cargo-zigbuild 0.25.0），以及两个 musl 目标：

```bash
rustup target add aarch64-unknown-linux-musl x86_64-unknown-linux-musl
```

- macOS 上不需要额外系统库：CPU 采集走 Mach 接口（libSystem 自带）；Linux 采集走 `/proc`，也不需要额外依赖。三个 crate（`resguard-core`、`resguard-api`、`resguard`）都是纯 Rust 依赖。

## 编译与测试

```bash
cargo build --release                                            # 产物 target/release/resguard
cargo test --workspace                                           # 全部单元测试与集成测试
cargo clippy --workspace --all-targets -- -D warnings            # 提交前必须无 error
cargo fmt --check                                                # 提交前必须干净；不干净就 cargo fmt
```

网页没有构建链；CI 用显式文件清单运行 Node 测试：

```bash
node --test web/test/model.test.mjs web/test/csv.test.mjs web/test/chart.test.mjs \
  web/test/view.test.mjs web/test/api.test.mjs web/test/latest.test.mjs \
  web/test/page.test.mjs web/test/prefs.test.mjs
```

设置面板的人工验收清单：

- 初始页面中两个弹窗都处于关闭态，设置弹窗不参与页面自然高度，也没有滚动条穿透。
- 打开设置后修改 CPU、内存、HTTP 或运行计划；弹窗内先显示草稿值和「未保存」徽标，状态行仍显示生效值。
- 点击「放弃修改」恢复打开弹窗时的值；点击「保存」按控制、内存、HTTP、运行计划顺序提交，并在完成后显示保存组数。
- 让某组返回拒绝响应，确认后续组仍提交、被拒组错误留在组内；模拟连接失败，确认后续组停止且草稿保留。
- 有未保存修改时用 `Esc`、遮罩和「关闭」，确认条提供继续编辑、放弃并关闭、保存；用浏览器真实按键验证 `Esc`。
- 关闭弹窗后页面滚动锁解除；重新打开时建立新草稿会话。

提交前例程还包括两个 musl 目标连测试一起交叉编译（也当编译检查用）：

```bash
cargo zigbuild --workspace --tests --target aarch64-unknown-linux-musl
cargo zigbuild --workspace --tests --target x86_64-unknown-linux-musl
```

改了任何 `Cargo.toml` 之后 `Cargo.lock` 一起提交（`cargo metadata --format-version 1 --locked` 退出码 0 才算同步）。

## 运行守护进程（零配置直启）

clone 后零配置直启：`cargo run -p resguard -- daemon` 在仓库根、crate 子目录都能直接启动——

- 配置逐级向上找到仓库自带的 `conf/resguard.toml`（开发默认：维持全关只采样，HTTP 面板 `127.0.0.1:7789`）。查找顺序：`--config PATH` → cwd 逐级向上 `conf/resguard.toml`（最近者优先）→ `$XDG_CONFIG_HOME/resguard/config.toml`（未设则 `~/.config/resguard/config.toml`）→ `/etc/resguard/config.toml` → 内置默认值。启动时 stderr 打印实际使用的配置文件。
- 首次使用项目级配置时，daemon 会把 `conf/resguard.toml` 复制为同目录的 `conf/resguard.runtime.toml`（已加入 `.gitignore`）并改用副本：运行时修改（面板 / CLI / API）只写副本，`git status` 保持干净。模板后来改了不会自动同步到副本；想用仓库默认值就删掉副本再启动。
- 运行时目录由 `.cargo/config.toml` 注入 `XDG_RUNTIME_DIR`（仓库根 `var/run`；relative 需要 cargo 1.74+，IDE 的 Cargo run 走 cargo 同样生效），daemon 自动创建末级（0700）。
- 历史库落仓库根 `var/data`（`conf/resguard.toml` 的相对路径按「配置文件所在目录」解释）；库文件父目录缺失时 daemon 自动创建，创建失败按降级策略继续跑。

**IDE（RustRover）**：Cargo 运行配置的 Command 填 `run -p resguard -- daemon`，其余留默认。默认工作目录无论落在仓库根还是 crate 子目录，配置查找都能命中。

**终端**：

```bash
cargo run -p resguard -- daemon   # 前台跑，输出直接看终端
scripts/dev.sh                     # 同上，另把输出落一份到 var/logs/daemon.log
```

注意事项：

- 开发 shell 里不要 `export XDG_RUNTIME_DIR`：shell 里已有的值优先于 `.cargo/config.toml` 的注入（`force = false`），daemon 与 client 会落到不同 socket。开发期 client 命令也用 `cargo run -p resguard -- status` 这类形式跑。
- 检出目录嵌套过深时 `var/run/resguard.sock` 可能超过 unix socket 路径长度上限（macOS 约 104 字节）绑不上：把检出挪浅。
- 常驻交给 systemd（单元文件 `packaging/resguard.service`，安装步骤见 README「快速开始」）：部署不受本节影响——cwd=/ 命不中 conf，运行时目录由系统提供。

启动后：

- Unix socket 在 `$XDG_RUNTIME_DIR/resguard.sock`，权限 `0600`；同目录的 `resguard.lock` 用 flock 保证单实例。
- 配置文件存在但不合法会拒绝启动（退出码 1，报出文件与出错字段）；运行中修改文件（或发 `SIGHUP`）触发热重载，非法改动被拒绝并保留旧值。
- 事件（启动、HTTP 监听、控制动作、重载……）按 `2026-12-16 15:45:44 [info] ResGuard 已启动` 这样的格式打到 stderr（`本地时间 [级别] 内容`），同时写进库，可经 `/api/events` 查看。
- `SIGTERM` / `SIGINT` 干净退出（退出码 0），退出时删掉 socket 文件；库与配置保留。`SIGHUP` 只重载。

## 查看数据与 API

SQLite 库默认在 `~/.local/share/resguard/history.db`（WAL 模式，运行中旁边有 `-wal` / `-shm`）。默认路径是配置 `[store] path` 的字面值、只按 `~` 展开到 `$HOME`；要改就改配置，本仓库不读 `$XDG_DATA_HOME`。

九个 API 端点。方法不符回答 405；`PUT` / `POST` 必须带 JSON 请求体，不带参数就传 `{}`；请求体里没写的字段保持不变：

```bash
SOCK="$XDG_RUNTIME_DIR/resguard.sock"

# 当前状态（GET）
curl --silent --unix-socket "$SOCK" http://localhost/api/status

# 历史采样点：半开区间 [from, to)，Unix 毫秒（GET）
curl --silent --unix-socket "$SOCK" "http://localhost/api/history?from=$(( $(date +%s) * 1000 - 60000 ))&to=$(( $(date +%s) * 1000 ))"

# 最近事件：limit 默认 100、上限 1000，越界是 400（GET）
curl --silent --unix-socket "$SOCK" "http://localhost/api/events?limit=10"

# 运行时信息：版本与构建 / 主机 / 实例三组只读元数据，不含配置内容与凭证（GET）
curl --silent --unix-socket "$SOCK" http://localhost/api/info

# 修改运行时目标：只带要改的字段（PUT；改成功会写回配置文件并记一条事件）
curl --silent -X PUT --unix-socket "$SOCK" http://localhost/api/control \
  -H 'Content-Type: application/json' -d '{"target_cpu": 45.0}'

# 开关 HTTP 面板（PUT；改成功写回配置文件；再关掉时面板监听随之拆除）
curl --silent -X PUT --unix-socket "$SOCK" http://localhost/api/http \
  -H 'Content-Type: application/json' -d '{"enabled": false}'

# 开关内存维持（PUT；改成功写回配置文件并记一条事件）
curl --silent -X PUT --unix-socket "$SOCK" http://localhost/api/memory \
  -H 'Content-Type: application/json' -d '{"enabled": false}'

# 改内存目标（PUT；按配置校验，越界回 400 并带字段与原因）
curl --silent -X PUT --unix-socket "$SOCK" http://localhost/api/memory \
  -H 'Content-Type: application/json' -d '{"target_percent": 45}'

# 开关已配置的运行计划（PUT；无计划时回 400，参数编辑走配置文件）
curl --silent -X PUT --unix-socket "$SOCK" http://localhost/api/schedule \
  -H 'Content-Type: application/json' -d '{"enabled": true}'

# 手动清理：older_than_days 省略时用配置里的保留期（POST）
curl --silent -X POST --unix-socket "$SOCK" http://localhost/api/cleanup \
  -H 'Content-Type: application/json' -d '{}'
```

`http_listen` 只允许回环地址（`127.0.0.1` 或 `[::1]`），配别的会被校验拒绝。默认监听开着时，同样的端点也能 `curl http://127.0.0.1:7788/api/status`。

九个 `/api` 端点之外，HTTP 侧还有 `GET /metrics`：输出 Prometheus 文本格式（0.0.4），统一 `resguard_` 前缀、全部 gauge，覆盖整机与各核 CPU、内存、自身占用、维持状态与构建信息。它只挂在 HTTP 那一侧（Unix socket 上没有），与 `/api/status` 同一信任模型；HTTP 关闭时监听器整体拆除，`/metrics` 随之不可达：

```bash
curl --silent http://127.0.0.1:7788/metrics
```

输出格式由测试内置的严格解析器校验（`resguard-api` 的 `metrics` 模块，逐行查 HELP/TYPE、命名、转义与重复组）。本机装有 promtool 时可以再手动复核一次（可选说明，不进 CI）：

```bash
curl --silent http://127.0.0.1:7788/metrics | promtool check metrics
```

## 跨平台

- Linux（生产目标）：CPU / 内存采集走 `/proc`，真采集。
- macOS（开发机）：CPU 采集走 Mach `host_statistics`，与 Linux 同语义；只用于开发调试。
- musl 静态构建，产物是全静态二进制 `target/<目标>/release/resguard`：

```bash
cargo zigbuild --release --target aarch64-unknown-linux-musl
cargo zigbuild --release --target x86_64-unknown-linux-musl
```

- 容器端到端测试（容器 e2e）已在 CI 运行（`#[ignore]` 标记，本地 `cargo test --workspace` 不会跑到它）。

## 当前边界（如实标注）

已实现并可用：

- `resguard daemon`（以及内部子命令 `resguard worker`）、Unix socket 与 HTTP 的九个 API 端点
- 命令行 `resguard status`、`resguard http on|off`、`resguard memory on|off|target PERCENT`、`resguard schedule on|off`、`resguard cleanup`、`resguard config [--edit]`（查看或编辑当前生效的配置文件）；运行时信息 `resguard -V`（`resguard -v` 一行版本，守护进程未运行时实例段如实标注）；TUI `resguard tui`（`p` 键切换计划）；网页面板与 `GET /`
- 单条运行计划（固定速率 / cron / 一次性时刻 + 窗口时长）、完整热重载；配置和语义见 [README 的运行计划](../README.md#运行计划)
- 配置热重载（SIGHUP 与文件监听）、SQLite 存储、自动清理
- systemd 单元文件 `packaging/resguard.service`（已在真装 systemd 的容器里按真实安装路径逐项检查）

还没有的：预编译二进制的 Releases 下载——首个 release 发布后提供，在那之前请从源码构建（见上文）。

## 常见问题

- **再起一个实例立刻退出**：`resguard: 无法启动：运行时目录里已有 ResGuard 实例在运行（…/resguard.sock），不重复启动`，退出码 1——flock 单实例保护。先停旧的：`kill -TERM <pid>`。
- **运行时目录建不出来**：`resguard: 无法启动：无法创建运行时目录 …（只建末级这一层，更上层请先存在；正式部署的目录由 systemd 提供）`，退出码 1。父目录不存在时先补上父目录；`$XDG_RUNTIME_DIR` 没设（回退 `/run`）时 daemon 不创建，请按部署方式提供。
- **彻底停止与清理**：`kill -TERM <pid>`（socket 文件随之删掉）；运行时目录里残留的锁文件无害；数据在 `[store] path` 指向的位置（默认 `~/.local/share/resguard/`），不想要了删掉即可；配置在 `~/.config/resguard/config.toml`，删掉后下次以默认值启动。
- **改了配置不生效**：确认改的是守护进程实际用的那个文件（启动信息会打印路径）；保存后等文件监听自动重载（有去抖），或直接发 `SIGHUP`；被拒绝的重载会在 `/api/events` 里有 error 事件说明原因。项目级场景还要注意：实际生效的是副本 `conf/resguard.runtime.toml`，改受管的 `conf/resguard.toml` 不会触发重载。
