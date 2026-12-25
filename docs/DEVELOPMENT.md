# 开发指南

面向要在本机编译、运行、调试 ResGuard 的开发者。命令与路径都以当前代码为准（逐条实测通过）。

## 环境准备

唯一硬前置是 rustup。工具链版本由仓库根 [rust-toolchain.toml](../rust-toolchain.toml) 全仓库统一钉定：当前 `1.100.1`，profile `minimal`，`rustfmt` / `clippy` / `llvm-tools-preview` 三个组件直接写在文件里。rustup 的目录级覆盖优先于 `rustup default`——在仓库目录内跑 `cargo` / `rustc` 都解析到钉定版本，组件随工具链自动装齐，CI 各作业与本机开发因此使用同一版本，产物可复现。日常原生构建不需要 `rustup target add`（host 目标随工具链自带）；仓库显式使用的交叉目标是两个 musl（见下）与 `x86_64-pc-windows-msvc`（Windows 交叉构建，见[多平台产物构建](#多平台产物构建)）。

各开发机器在 rustup 之外的差异只有采集来源与交叉工具：

- **Linux**：零系统库依赖——CPU / 内存采集走 `/proc`，三个 crate（`resguard-core`、`resguard-api`、`resguard`）都是纯 Rust 依赖。与 CI 大体同构：`ci.yml` 常规推送共六个作业（build / windows / e2e / lint / coverage / test），除 windows 跑在 Windows runner 上，其余全在 Linux；另有 selftest 快速通道只在手动 `workflow_dispatch` 触发时执行（常规推送里按 skip 显示，不计结果）。
- **macOS（Apple Silicon）**：原生目标 `aarch64-apple-darwin`，编译、运行、调试都在本机原生进行；CPU 采集走 Mach 接口（libSystem 自带），同样零系统库依赖。
- **两个平台产 musl 静态产物时**（本地跑 `scripts/build-static.sh` 或做提交前例程都需要）：zig 与 cargo-zigbuild（与 CI 对齐的实测版本 zig 0.17.1、cargo-zigbuild 0.25.0；Homebrew 装到的 cargo-zigbuild 可能更新，实测 0.25.1 搭 zig 0.17.1 同样可用），加两个 musl 目标：

```bash
rustup target add aarch64-unknown-linux-musl x86_64-unknown-linux-musl
```

安装途径：zig 在 CI 由 `scripts/ci-install-zig.sh` 安装（`bash scripts/ci-install-zig.sh 0.17.1 <绝对安装目录>`：取官方发行包，按官方 index.json 的 sha256 校验；依赖 curl、jq、tar、sha256sum，装完把目录加进 PATH），macOS 上也可用 Homebrew（formula `zig`，实测 0.17.1）；cargo-zigbuild 可 `cargo install cargo-zigbuild` 或 Homebrew（formula `cargo-zigbuild`）。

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

## 多平台产物构建

进 Releases 的发布产物是 Linux musl 全静态二进制与 Windows x86_64 exe，加上 systemd 单元与校验和清单（Windows 侧构建与来源细节见下文 [Windows 产物](#windows-产物)）：

| 产物 | 说明 | 产出途径 |
|---|---|---|
| `resguard-linux-amd64` | x86_64 musl 全静态二进制 | 本地：`scripts/build-static.sh` → `dist/`；CI：build 作业 artifact `resguard`（`dist/` 整目录） |
| `resguard-linux-arm64` | aarch64 musl 全静态二进制 | 同上 |
| `resguard.service` | systemd 单元（构建时从 `packaging/` 复制） | 同上 |
| `SHA256SUMS` | 上面四资产的 sha256 清单 | 仅 `release.yml`（推 `v*` tag 时） |
| `resguard-windows-amd64.exe` | Windows x86_64 二进制（exe 内嵌事件消息表） | `release.yml` 的 build-windows 作业（进草稿 release，v0.4.0 起）；CI windows 作业 artifact `resguard-windows-amd64`（exe 与 `.sha256` sidecar 两个文件，开发用途） |

macOS 没有发布产物：CI 没有面向 macOS 的作业，macOS 只作开发机原生目标（平台语义见下文[平台支持](#平台支持)）。

本地静态构建（脚本先跑 `rustup target add`，目标已装则幂等）：

```bash
bash scripts/build-static.sh             # 产出 dist/resguard-linux-amd64、dist/resguard-linux-arm64、dist/resguard.service
bash scripts/build-static.sh --dry-run   # 只打印将执行的命令，不执行
```

脚本内部逐目标 `cargo zigbuild --release --target <目标>`，二进制经 `install` 落 `dist/`；单独手动交叉编译时，产物是全静态二进制 `target/<目标>/release/resguard`：

```bash
cargo zigbuild --release --target aarch64-unknown-linux-musl
cargo zigbuild --release --target x86_64-unknown-linux-musl
```

与 CI 是同一条 pipeline：`ci.yml` 的 build 作业与 `release.yml` 都用同一 zig 版本（0.17.1，经 `scripts/ci-install-zig.sh` 安装）、同一 cargo-zigbuild、同一 `scripts/build-static.sh`；Windows 侧 `release.yml` 的 build-windows 作业与 `ci.yml` 的 windows 作业同一套 `cargo build --release`，含同一道消息表字节断言。产物去向：ci 的 build 作业把 `dist/` 整目录传为 artifact `resguard`；`release.yml` 在推 `v*` tag 时分三个作业——两个 build 作业各传自己的 artifact（`release-linux`、`release-windows`），draft 作业汇总到 `dist/` 后生成 `SHA256SUMS`（显式按固定顺序列出四个文件名，文件名 ASCII 升序、逐字节可复现），创建草稿 release 并上传五个资产（四个产物加清单本身），由人工逐项核对资产指纹与 `SHA256SUMS` 一致后再手动 publish——工作流里没有任何非 draft 的创建路径。`SHA256SUMS` 随该工作流引入（晚于现有各 release 的发布时间），历史 release 资产因此只有三件、没有这份清单；Windows exe 同样自 v0.4.0 起才进 Releases。下次推 `v*` tag 生成的草稿会带上全部五件。

### Windows 产物

三个来源；对外提供的正式分发渠道是 Releases（v0.4.0 起 Windows exe 随其余资产一起进草稿 release），CI artifact 仍是开发用途，本地构建用于开发调试。

**CI artifact（开发用途）**：windows 作业在 Windows runner 上 `cargo build --release`，产物改名为 `resguard-windows-amd64.exe`，连同 `.sha256` sidecar（三行：`sha256 <hex>`、`commit <提交号>`、`run <run id>`）上传为 artifact `resguard-windows-amd64`。上传前有一道消息表字节断言：exe 的 `.rsrc` 段必须恰好一次嵌有 `crates/resguard/windows/resguard.msg.bin` 的 26 字节事件消息表（Windows Event Log 靠它把日志行渲染成消息本身；缺了消息表，查看器只会给「找不到事件 ID 描述」的样板文）。获取：仓库 Actions 页对应 run 的 Artifacts 区下载，或 `gh run download <run-id> -n resguard-windows-amd64`。

**Windows 本机构建（原生 MSVC）**：前置 rustup（host 目标 `x86_64-pc-windows-msvc`）与 Visual Studio 2022 Build Tools 的「使用 C++ 的桌面开发」工作负载（提供 `link.exe` 与 `rc.exe`；SQLite 随 crate bundled 编译，不依赖系统库）。命令与 CI windows 作业相同：

```powershell
cargo build --release    # 产物 target\release\resguard.exe（事件消息表已嵌入）
```

**从 macOS / Linux 交叉构建**（目标 `x86_64-pc-windows-msvc`；macOS 实测途径，Linux 装好 llvm/lld 后同命令）：

```bash
brew install llvm lld                      # 提供 lld-link 与 llvm-rc
cargo install cargo-xwin                   # 构建时自动拉取 Windows SDK / CRT 头与库
rustup target add x86_64-pc-windows-msvc   # 必须在仓库目录内执行，原因见下
cargo xwin build --release --target x86_64-pc-windows-msvc
# 产物 target/x86_64-pc-windows-msvc/release/resguard.exe
```

`rustup target add` 的坑：仓库 [rust-toolchain.toml](../rust-toolchain.toml) 钉 `1.100.1`，而 rustup 的目标包按工具链各装各的——在仓库目录外执行会装到当时生效的默认工具链上，回到仓库目录内 cargo 仍报目标未安装。要么进仓库目录再执行，要么显式带 `--toolchain 1.100.1`。

**本地构建与 CI 产物的差异（如实）**：

- 事件消息表：`build.rs` 按「编译目标是 windows-msvc」门控嵌入，与构建宿主无关。Windows 本机宿主用 VS 工具链里的 `rc.exe`；交叉时 cargo-xwin 自动把 Homebrew llvm 的 `bin` 目录前置进 build script 的 `PATH`，`llvm-rc` 免配置可用。宿主找不到资源编译器时，构建打 `cargo:warning=未嵌入事件消息表…` 并照常成功——产物诚实缺席 `.rsrc` 段，Event Log 渲染退回样板文；这不是正式产物该有的形态（CI 上传前的字节断言就是拦它的）。
- 本地构建没有 `.sha256` sidecar：喂真机验证程序（见下文[Windows 真机验证程序](#windows-真机验证程序)）时用 `-Commit <该产物对应的提交号>` 兜底。
- 本地构建环境与 CI runner 不同：本地产物只用于开发调试，对外提供的产物以 Releases 为准。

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

## 平台支持

- Linux（生产目标）：CPU / 内存采集走 `/proc`，真采集。
- macOS（开发机）：CPU 采集走 Mach `host_statistics`，与 Linux 同语义；只用于开发调试（产物现状见上文[多平台产物构建](#多平台产物构建)）。
- Windows（第一步）：只读监控 + 服务化。采样走 Win32（`NtQuerySystemInformation` / `GlobalMemoryStatusEx` 等）；本地通道是命名管道（系统实例 `\\.\pipe\resguard`，用户实例 `\\.\pipe\resguard-<SID>`，语义同 Unix socket）；负载维持不可用（见「常见问题」）；无 SIGHUP，热重载只靠文件监听；单实例锁是命名互斥量。CI 有独立 Windows 作业（clippy/test/build + 产物 `resguard-windows-amd64.exe`）。
- 容器端到端测试（容器 e2e）已在 CI 运行（`#[ignore]` 标记，本地 `cargo test --workspace` 不会跑到它）。

## Windows 服务（第一步）

管理员权限下（CI 产物 `resguard-windows-amd64.exe` 重命名为 `resguard.exe` 使用）：

```powershell
resguard service install    # 装成自动启动的系统服务（默认配置 %ProgramData%\resguard\config.toml；--config 指定其他文件）
resguard service start      # 启动（另有 stop / uninstall）
```

- **安装前预检（硬要求）**：`resguard service install` 之前，`%ProgramData%\resguard\config.toml` 必须先存在且能通过校验——文件不存在或内容非法都会被 install 拒绝；开着负载维持的配置（`[control] enabled` 或 `[memory] enabled` 为 `true`）同样被拒（Windows 第一步不支持维持，只做只读监控）。
- 服务以本地系统身份运行，本地通道是 `\\.\pipe\resguard`；日志写 Windows Event Log（源 `ResGuard`），不再打到 stderr。
- 故障恢复：进程异常退出 2 秒后自动重启（对齐 systemd `Restart=always` / `RestartSec=2`）。
- 运行时修改写回配置文件与 unix 是同一套「写临时文件再改名」的原子写；Windows 没有 POSIX mode 位，替换后的文件继承所在目录的 ACL（unix 上照搬原文件的 mode 位）。
- `resguard service run` 是服务内部入口，不手动调用。

先放一份能通过预检的最小配置（维持全关、只开回环 HTTP 面板；管理员的 PowerShell）：

```powershell
New-Item -ItemType Directory -Force "$env:ProgramData\resguard" | Out-Null
@'
[control]
enabled = false

[memory]
enabled = false

[api]
http_enabled = true
http_listen = "127.0.0.1:7788"
'@ | Set-Content -Encoding UTF8 "$env:ProgramData\resguard\config.toml"
```

装好服务后按需再改配置：文件保存即热重载（有去抖），被拒绝的改动会在 Event Log 与 `/api/events` 里留下 error 事件。

### Windows 真机验证程序

`scripts/windows-verify/verify.ps1`（PowerShell **5.1**）：对真机上的 `resguard.exe` 逐项验证并出报告（report.json / report.md / manual-checks.md / evidence/ / zip）。

```powershell
# CI 冒烟子集（不需要交互；CI 上由 windows 作业自动跑）
powershell -ExecutionPolicy Bypass -File scripts\windows-verify\verify.ps1 -Tier ci -Exe resguard.exe -Commit <sha>

# 真机全量（管理员 PowerShell；跨会话检查加 -SecondAccount <标准账号>，口令控制台输入不落盘）
powershell -ExecutionPolicy Bypass -File scripts\windows-verify\verify.ps1 -Exe .\resguard.exe

# 开机自启两步法第二步：先 service install + 重启一次，重启后跑
powershell -ExecutionPolicy Bypass -File scripts\windows-verify\verify.ps1 -Exe .\resguard.exe -BootCheck

# 纯函数自测（CI 的 workflow_dispatch 快速通道只跑这一步）
powershell -ExecutionPolicy Bypass -File scripts\windows-verify\verify.ps1 -SelfTest
```

- 判定矩阵：任一 fail → `fail`；全 pass → `pass`；pass + skip/blocked → `pass_with_skips`；无 pass 无 fail → `inconclusive`。退出码 0/1/2；`-KnownFail <id>` 让已知预期失败不翻红。
- CI 里 `resguard-windows-verify-report` artifact 就是样例报告；schema_version=1，逐字段定义在规格 §4.1。

## 当前边界（如实标注）

已实现并可用：

- `resguard daemon`（以及内部子命令 `resguard worker`）、Unix socket 与 HTTP 的九个 API 端点
- 命令行 `resguard status`、`resguard http on|off`、`resguard memory on|off|target PERCENT`、`resguard schedule on|off`、`resguard cleanup`、`resguard config [--edit]`（查看或编辑当前生效的配置文件）；运行时信息 `resguard -V`（`resguard -v` 一行版本，守护进程未运行时实例段如实标注）；TUI `resguard tui`（`p` 键切换计划）；网页面板与 `GET /`
- 单条运行计划（固定速率 / cron / 一次性时刻 + 窗口时长）、完整热重载；配置和语义见 [README 的运行计划](../README.md#运行计划)
- 配置热重载（SIGHUP 与文件监听）、SQLite 存储、自动清理
- systemd 单元文件 `packaging/resguard.service`（已在真装 systemd 的容器里按真实安装路径逐项检查）

还没有的：macOS 发布产物——CI 现状只在 Linux 构建，macOS 仅作开发机原生目标；发布渠道现状：GitHub Releases 已提供预编译二进制（v0.3.0 资产为 `resguard-linux-amd64`、`resguard-linux-arm64`、`resguard.service` 三件，[README 的安装](../README.md#安装)），产物构成见上文[多平台产物构建](#多平台产物构建)。

## 常见问题

- **再起一个实例立刻退出**：`resguard: 无法启动：运行时目录里已有 ResGuard 实例在运行（…/resguard.sock），不重复启动`，退出码 1——flock 单实例保护。先停旧的：`kill -TERM <pid>`。
- **运行时目录建不出来**：`resguard: 无法启动：无法创建运行时目录 …（只建末级这一层，更上层请先存在；正式部署的目录由 systemd 提供）`，退出码 1。父目录不存在时先补上父目录；`$XDG_RUNTIME_DIR` 没设（回退 `/run`）时 daemon 不创建，请按部署方式提供。
- **彻底停止与清理**：`kill -TERM <pid>`（socket 文件随之删掉）；运行时目录里残留的锁文件无害；数据在 `[store] path` 指向的位置（默认 `~/.local/share/resguard/`），不想要了删掉即可；配置在 `~/.config/resguard/config.toml`，删掉后下次以默认值启动。
- **改了配置不生效**：确认改的是守护进程实际用的那个文件（启动信息会打印路径）；保存后等文件监听自动重载（有去抖），或直接发 `SIGHUP`；被拒绝的重载会在 `/api/events` 里有 error 事件说明原因。项目级场景还要注意：实际生效的是副本 `conf/resguard.runtime.toml`，改受管的 `conf/resguard.toml` 不会触发重载。
- **Windows：起不来，报「不支持负载维持」**：Windows 第一步只做只读监控。把配置里 `[control] enabled` 与 `[memory] enabled` 设为 `false` 再启动；运行中的实例经 API/面板打开维持也会被拒绝（400）。
- **Windows：改了配置不生效**：Windows 无 SIGHUP，保存文件即自动重载（有去抖）；被拒绝的重载在 Event Log（服务模式）与 `/api/events` 里有 error 事件说明原因。
