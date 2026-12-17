# 开发指南

面向要在本机编译、运行、调试 ResGuard 的开发者。命令与路径都以当前代码为准（2026-12-16，Phase 1 实现期逐条实测通过）。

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

提交前例程还包括两个 musl 目标连测试一起交叉编译（也当编译检查用）：

```bash
cargo zigbuild --workspace --tests --target aarch64-unknown-linux-musl
cargo zigbuild --workspace --tests --target x86_64-unknown-linux-musl
```

改了任何 `Cargo.toml` 之后 `Cargo.lock` 一起提交（`cargo metadata --format-version 1 --locked` 退出码 0 才算同步）。

## 运行守护进程

前台跑（常驻交给 systemd；单元文件在 `packaging/resguard.service`，安装步骤见 [README](../README.md)「快速开始」）：

```bash
# macOS 没有 /run：先给一个运行时目录（守护进程不会替你创建）
export XDG_RUNTIME_DIR=/tmp/resguard-run
mkdir -p "$XDG_RUNTIME_DIR"

cargo run --release -- daemon
```

启动后：

- Unix socket 在 `$XDG_RUNTIME_DIR/resguard.sock`，权限 `0600`；同目录的 `resguard.lock` 用 flock 保证单实例。
- 配置文件依次找 `--config PATH`、`$XDG_CONFIG_HOME/resguard/config.toml`（未设则 `~/.config/resguard/config.toml`）、`/etc/resguard/config.toml`；都没有也能启动，stderr 提示「没有找到配置文件，全部使用默认值」，默认值见 [README](../README.md)「配置」一节。
- 默认值下 HTTP 面板开着，监听 `127.0.0.1:7788`（`[api] http_enabled`）；socket API 与 HTTP API 是同一组端点。
- 事件（启动、HTTP 监听、控制动作、重载……）按 `2026-12-16 15:45:44 [info] ResGuard 已启动` 这样的格式打到 stderr（`本地时间 [级别] 内容`），同时写进库，可经 `/api/events` 查看。
- 配置文件存在但不合法会拒绝启动（退出码 1，报出文件与出错字段）；运行中修改文件（或发 `SIGHUP`）触发热重载，非法改动被拒绝并保留旧值。
- `SIGTERM` / `SIGINT` 干净退出（退出码 0），退出时删掉 socket 文件；库与配置保留。`SIGHUP` 只重载。

## 查看数据与 API

SQLite 库默认在 `~/.local/share/resguard/history.db`（WAL 模式，运行中旁边有 `-wal` / `-shm`）。默认路径是配置 `[store] path` 的字面值、只按 `~` 展开到 `$HOME`；要改就改配置，本仓库不读 `$XDG_DATA_HOME`。

七个 API 端点。方法不符回答 405；`PUT` / `POST` 必须带 JSON 请求体，不带参数就传 `{}`；请求体里没写的字段保持不变：

```bash
SOCK="$XDG_RUNTIME_DIR/resguard.sock"

# 当前状态（GET）
curl --silent --unix-socket "$SOCK" http://localhost/api/status

# 历史采样点：半开区间 [from, to)，Unix 毫秒（GET）
curl --silent --unix-socket "$SOCK" "http://localhost/api/history?from=$(( $(date +%s) * 1000 - 60000 ))&to=$(( $(date +%s) * 1000 ))"

# 最近事件：limit 默认 100、上限 1000，越界是 400（GET）
curl --silent --unix-socket "$SOCK" "http://localhost/api/events?limit=10"

# 修改运行时目标：只带要改的字段（PUT；改成功会写回配置文件并记一条事件）
curl --silent -X PUT --unix-socket "$SOCK" http://localhost/api/control \
  -H 'Content-Type: application/json' -d '{"target_cpu": 45.0}'

# 开关 HTTP 面板（PUT；改成功写回配置文件；再关掉时面板监听随之拆除）
curl --silent -X PUT --unix-socket "$SOCK" http://localhost/api/http \
  -H 'Content-Type: application/json' -d '{"enabled": false}'

# 开关内存维持（PUT；改成功写回配置文件并记一条事件）
curl --silent -X PUT --unix-socket "$SOCK" http://localhost/api/memory \
  -H 'Content-Type: application/json' -d '{"enabled": false}'

# 手动清理：older_than_days 省略时用配置里的保留期（POST）
curl --silent -X POST --unix-socket "$SOCK" http://localhost/api/cleanup \
  -H 'Content-Type: application/json' -d '{}'
```

`http_listen` 只允许回环地址（`127.0.0.1` 或 `[::1]`），配别的会被校验拒绝。默认监听开着时，同样的端点也能 `curl http://127.0.0.1:7788/api/status`。

## 跨平台

- Linux（生产目标）：CPU / 内存采集走 `/proc`，真采集。
- macOS（开发机）：CPU 采集走 Mach `host_statistics`，与 Linux 同语义；只用于开发调试。
- musl 静态构建，产物是全静态二进制 `target/<目标>/release/resguard`：

```bash
cargo zigbuild --release --target aarch64-unknown-linux-musl
cargo zigbuild --release --target x86_64-unknown-linux-musl
```

- 容器端到端测试（容器 e2e）已在 CI 运行（`#[ignore]` 标记，本地 `cargo test --workspace` 不会跑到它）。

## 当前边界（2026-12-16 更新：Phase 1 已实现完毕，如实标注）

已实现并可用：

- `resguard daemon`（以及内部子命令 `resguard worker`）、Unix socket 与 HTTP 的七个 API 端点
- 命令行 `resguard status`、`resguard http on|off`、`resguard memory on|off`、`resguard cleanup`；TUI `resguard tui`；网页面板与 `GET /`
- 配置热重载（SIGHUP 与文件监听）、SQLite 存储、自动清理
- systemd 单元文件 `packaging/resguard.service`（已在真装 systemd 的容器里按真实安装路径逐项检查）

还没有的：releases 下载链接——阶段 8 发布时才有，在那之前请从源码构建（见上文）。

## 常见问题

- **再起一个实例立刻退出**：`resguard: 无法启动：运行时目录里已有 ResGuard 实例在运行（…/resguard.sock），不重复启动`，退出码 1——flock 单实例保护。先停旧的：`kill -TERM <pid>`。
- **macOS 上没设 `XDG_RUNTIME_DIR`**：`resguard: 无法启动：无法打开锁文件 /run/resguard.lock：…（运行时目录由系统提供；macOS 上请设置 XDG_RUNTIME_DIR）`，退出码 1。设好并 `mkdir -p` 后重试。
- **彻底停止与清理**：`kill -TERM <pid>`（socket 文件随之删掉）；运行时目录里残留的锁文件无害；数据在 `[store] path` 指向的位置（默认 `~/.local/share/resguard/`），不想要了删掉即可；配置在 `~/.config/resguard/config.toml`，删掉后下次以默认值启动。
- **改了配置不生效**：确认改的是守护进程实际用的那个文件（`--config` 优先，其次是用户目录、系统目录）；保存后等文件监听自动重载（有去抖），或直接发 `SIGHUP`；被拒绝的重载会在 `/api/events` 里有 error 事件说明原因。
