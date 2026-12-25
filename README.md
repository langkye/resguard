<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo-dark.png">
    <img src="docs/assets/logo.png" width="128" height="128" alt="ResGuard logo">
  </picture>
</p>

<h1 align="center">ResGuard</h1>

<p align="center">hold the line</p>

<p align="center">
  <strong><a href="README.md">中文</a> | <a href="README.en.md">English</a></strong>
</p>

<p align="center">
  <a href="https://github.com/langkye/resguard/actions/workflows/ci.yml"><img src="https://github.com/langkye/resguard/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS-informational" alt="Platform: Linux | macOS">
  <img src="https://img.shields.io/badge/rust-stable-orange?logo=rust" alt="Rust: stable">
</p>

**ResGuard（资源守望）** 把服务器的 CPU 与内存利用率维持在设定水平线上：利用率低于目标时，它拉起自己的负载子进程把利用率补上来；高于目标时，回收自己的子进程。它**只管自己的进程**，永远不会干预系统上的其他程序。

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/how-it-works-zh-dark.png">
    <img src="docs/assets/how-it-works-zh-light.png" width="880" alt="ResGuard 工作原理示意图：CPU 各核与内存水位低于目标线时，用自己的 worker 与 holder 把利用率补到线上；高于目标线时收回自己那份。只动自己的进程。">
  </picture>
</p>

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/panel-dark.png">
    <img src="docs/assets/panel-light.png" width="880" alt="ResGuard 网页面板：CPU 与内存趋势、各核负载与事件">
  </picture>
</p>

## 为什么需要它

很多场景下我们希望机器"看起来不空闲"：

- 云主机 / 弹性实例因长期空闲被回收、降配或标记为闲置
- 需要让机器保持"热"状态，避免冷启动延迟
- 需要在指定利用率下长时间运行，观察稳定性

ResGuard 就是为这些场景准备的：**低占用、单二进制、无外部依赖、装完即忘**。

## 特性

- **轻量常驻**：单个静态 musl 二进制，Linux 下稳态 RSS 约 3–5 MB，空闲采样 CPU < 0.3%
- **CPU 维持**：死区 + 比例步进控制，worker 按预算制占空比运行（低核数机器上也能细调），增益在线自适应，无需按机器调参
- **内存维持**：单 holder 进程，每秒只读自身 RSS、缺页才补页，稳态开销趋近于零
- **安全边界**：只 spawn/kill 自己的进程；内存 holder `oom_score_adj=1000`，内存紧张时无条件让位；HTTP 只绑 127.0.0.1；运行时目录 `flock` 单实例保护
- **面板**：TUI 和网页都是纯客户端，可随时开关，不影响守护进程工作
- **指标**：`GET /metrics` 输出 Prometheus 文本格式（0.0.4，统一 `resguard_` 前缀、全部 gauge），覆盖整机与各核 CPU、内存、自身占用与维持状态；暴露的信息与 `/api/status` 同集，监听地址由 `http_listen` 决定（默认仅本机），HTTP 关闭时端点随之不可达
- **运行时信息**：`resguard -V` 与网页页头弹窗给出版本 / 主机 / 实例三组只读快照，方便贴进 issue 排查环境
- **数据**：SQLite（WAL），1 秒采样，默认保留 7 天，自动降采样与清理
- **孤儿保护**：父进程崩溃也不会留下失控的 busy loop
- **无构建链网页**：纯静态 HTML + vendored uPlot，不需要 Node

## 安装

### 方式一：从 Releases 下载预编译二进制（推荐）

到 [GitHub Releases](https://github.com/langkye/resguard/releases) 下载对应平台的预编译二进制（Linux 构建产物为全静态 musl 二进制，不依赖系统库；Windows 为 x86_64 exe）：

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard-linux-amd64 -o resguard
chmod +x resguard
sudo mv resguard /usr/local/bin/
```

ARM64 机器把文件名换成 `resguard-linux-arm64`。Windows（x86_64）机器：

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard-windows-amd64.exe -o resguard.exe
```

### 方式二：cargo install

```bash
cargo install --git https://github.com/langkye/resguard resguard
```

### 方式三：从源码构建

```bash
git clone https://github.com/langkye/resguard.git
cd resguard
cargo build --release    # 产物 target/release/resguard
```

Linux 下要产出全静态 musl 二进制（可选，交叉编译到 amd64/arm64）：

```bash
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
cargo install cargo-zigbuild
cargo zigbuild --release --target x86_64-unknown-linux-musl
```

Windows 上同样 `cargo build --release`（产物 `target\release\resguard.exe`，事件消息表自动嵌入）；从 macOS / Linux 交叉编译用 cargo-xwin。前置条件与产物差异见[开发指南的 Windows 产物](docs/DEVELOPMENT.md#windows-产物)。

## 快速开始

**1. 装成系统服务**（推荐，Linux + systemd）：

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard.service -o resguard.service
sudo install -m 644 resguard.service /etc/systemd/system/resguard.service
sudo systemctl daemon-reload
sudo systemctl enable --now resguard
```

系统服务以 root 运行，它的 socket 文件只有 root 能连：命令行与终端面板都要加 `sudo`。也可以不装系统服务，在用户会话里直接跑前台命令；系统实例与用户实例并存时会探测并告警。

**2. 看面板**：

```bash
sudo resguard tui          # 终端面板
sudo resguard http on      # 打开网页，然后访问 http://127.0.0.1:7788
sudo resguard status       # 一次性查询，适合脚本
```

没有 systemd 的环境直接跑前台命令，用 `nohup`、`tmux` 一类工具挂着：

```bash
resguard daemon
```

### 面板里的修改与保存

终端面板启动后先处于「查看」模式，配置键不会立即改变守护进程。按 `e` 进入「编辑」模式；编辑模式里的开关和目标步进先写入草稿，画面会标出原值与草稿值。按 `w` 才按控制、内存、HTTP、运行计划的顺序保存，保存后仍留在编辑模式，方便继续调整。

编辑模式中按 `Esc` 或 `q` 离开时，如果还有未保存的修改，面板会先要求确认。`Ctrl-C` 始终立即退出。`Tab` 仍可在趋势视图与设置视图之间切换，草稿会保留；时间窗按数字键 `1`–`5` 即时切换。

网页设置弹窗打开时会建立一次草稿会话。开关和目标步进只改变弹窗里的草稿，点击「保存」后才生效；「放弃修改」恢复打开弹窗时的生效值。关闭带有未保存修改的弹窗会先显示继续编辑、放弃并关闭、保存三个选项。弹窗底部常驻说明「修改先暂存，保存后生效」。

## 命令

`-h`（帮助）、`-v`（版本）、`-V`（运行时信息）是全局旗标，写在子命令之前或之后都行；`resguard help [COMMAND]` 与 `resguard -h` 等价，带子命令名则打印该子命令的帮助。

```
resguard -v                          # 一行版本号（--version 同义）
resguard -V                          # 完整运行时信息（--info 同义）：只读，守护进程没在运行也照常输出
resguard daemon [--config PATH]     # 守护进程，前台运行，交给 systemd
resguard tui                         # 终端面板
resguard status [--json]             # 一次性查询，适合脚本
resguard http on|off                 # 开关 HTTP 服务
resguard schedule on|off             # 开关运行计划
resguard memory on|off|target PERCENT # 开关内存维持或改内存目标
resguard cleanup [--older-than DAYS] # 手动清理历史数据
resguard config [--edit]             # 查看生效配置文件路径与来源级别；--edit 用编辑器打开它
resguard help [COMMAND]              # 打印帮助（与 -h/--help 等价）
resguard worker --role cpu|mem       # 内部使用：负载子进程
```

### 运行时信息

`resguard -V`（`--info` 同义）打印只读的运行时信息：首行是一行版本号（与 `-v` 相同），随后分三组，每行「键: 值」，路径原样输出、可直接复制：

- **版本与构建**：这条命令自己的版本、构建类型（debug / release）、目标平台
- **主机**：主机名、操作系统与内核、架构、CPU 型号、逻辑/物理核数、物理内存、非回环 IP 地址
- **实例（守护进程）**：守护进程的版本、PID、启动时间、工作目录、运行时目录、Socket、生效配置文件、HTTP 面板状态、数据目录，末尾附一条连上该实例的 `resguard tui` 命令

版本与主机两组本机就能取到，始终打印；实例组如实写明状态——守护进程没在运行时显示「未运行」与尝试过的 socket 路径，旧版本守护进程没有这个接口（404）时显示「守护进程版本过旧，不支持运行时信息接口」。两种情况都照常退出 0，把输出整段贴进 issue 就够排查环境。守护进程版本与本命令不同时另有一行「可能是升级后没有重启」的提示。

网页面板页头的「运行时信息」按钮在「设置」旁边：点开是同样三组的快照弹窗，每次打开取一次，不自动刷新。

## 配置

### 配置文件查找顺序

守护进程按下面的顺序取第一个命中的配置：

1. `--config PATH` 显式指定的文件
2. 项目级配置：从当前目录逐级向上找 `conf/`（最近者优先）
   - 同目录已有 `conf/resguard.runtime.toml`（运行时副本）时直接使用副本
   - 遇到 `conf/resguard.toml` 时先复制出同目录副本，再改用副本
3. 用户级配置 `~/.config/resguard/config.toml`
4. 系统级配置 `/etc/resguard/config.toml`
5. 内置默认值

补充说明：

- 仓库自带的 `conf/resguard.toml` 是开发默认配置（维持全关、只采样），clone 即跑；`conf/resguard.example.toml` 是全字段中文注释模板，正式部署复制一份再改
- 项目级配置的运行时修改（面板 / CLI / API）只写副本，受管的 `conf/resguard.toml` 永不被写；副本已加入 `.gitignore`，想重置就删掉副本
- `--config`、用户级与系统级配置直接读写原文件
- `resguard config` 查看当前生效的配置文件路径与来源级别（以运行中的守护进程报告为准）；`resguard config --edit` 用编辑器打开守护进程实际读写的那个文件，保存后自动热重载（编辑器依次取 `$VISUAL`、`$EDITOR`，都没有用 `vi`，需要终端）
- 网页的设置弹窗显示当前生效配置的来源与路径（与运行时信息弹窗同一份数据）；来源是项目级运行时副本时附「删掉副本并重启，回到仓库默认值」的提示
- `[store] path` 的相对路径相对「提供它的配置文件所在目录」解释

### 常用字段

用户级配置的默认值：

```toml
[control]
enabled = true
target_cpu = 30.0          # 整机 CPU 利用率目标（%）
deadband = 5.0             # 死区半宽（%），target ± deadband 内不动作
max_workers = 0            # 0 = 跟随可见核数
max_cpu_share = 0.0        # 预留字段（可选 cgroup 硬上限），当前版本忽略
# max_target_cpu = 90.0   # 目标软上限（%）：不写缺省 max(90, target_cpu)；面板/命令行/TUI 调目标不越过它，要更高就显式写它

[memory]
enabled = true
target_percent = 40.0      # 内存占用目标（% of total）
deadband_percent = 3.0
safety_floor_percent = 12.0  # MemAvailable 低于此值时 holder 立即全释放

[store]
path = "~/.local/share/resguard/history.db"
retention_days = 7
auto_cleanup = true

[api]
http_enabled = true
http_listen = "127.0.0.1:7788"
```

### 运行计划

可选的单条窗口计划，触发方式为 `every`、`cron`、`at` 三选一：

```toml
[[schedule]]
enabled = true
every = "2h"               # 每两小时开一个窗口
# cron = "0 8 * * 1-5"     # 或：工作日 08:00 开始
# at = "2030-01-01T08:00"  # 或：绝对本地时刻，只执行一次
duration = "15m"           # 窗口时长；省略时为 "1h"
```

窗口内按 CPU / 内存各自的手动开关与目标维持；窗口外回收 worker、释放 holder，采样、历史、事件和面板继续运行。手动关闭维持始终优先；停用计划则恢复基础配置的维持行为。没有 `[[schedule]]` 时行为与原来相同。

- `every` 使用整数加 `m/h/d/w`，范围 1 分钟至 31 天，其中分钟／小时步长不能超过一天（更长周期请用 d/w 单位）；分钟／小时从本地零点排当日网格，天按本地日历日编号取模（1970-01-01 为 0），周从周一起算。指定开始钟点请用 cron。
- `duration` 使用整数加 `s/m/h/d/w`，范围 1 秒至 7 天；固定速率时必须小于 `every`。
- cron 按 [croner 5.1](https://docs.rs/croner/5.1.0/croner/) 支持的范围解析：5 字段从分钟起，6 字段从秒起，支持别名和可选年份。全部使用守护进程的系统本地时区。
- 夏令时中不存在的开始时刻跳过，重复的 every/at 墙钟时刻取较早的一次；建议避开夏令时切换点。错过的窗口不补跑，启动或唤醒时仍在窗口内就接续；一次性计划结束后显示已过期。

`resguard schedule on|off`、TUI 的 `p` 键、网页设置弹窗和 `PUT /api/schedule {"enabled":true}` 可切换计划并写回配置；写回失败时状态的 `overridden` 表示仅在内存生效。API 补丁省略字段表示保持，`null` 表示放弃未写回的修改。计划参数通过配置文件编辑，`resguard status` 和 `/api/status` 的 `schedule` 段显示窗口与下一次开始时间；未配置时该段为 `null`。

### 热重载

配置文件保存后自动重载，也可发送 `SIGHUP`（Windows 无此信号：保存文件即自动重载）；非法配置会被拒绝并保留旧值。计划的所有字段均可热重载，下一拍重新判定窗口，无需重启。

## 平台状态

| 平台 | 状态 | 说明 |
|---|---|---|
| Linux x86_64 / arm64（musl 静态二进制） | ✅ 可用 | 生产目标 |
| macOS（x86_64 / Apple Silicon） | ✅ 可用 | 开发与日常使用；CPU 采集走 Mach 接口，与 Linux 同语义 |
| Windows | 🚧 第一步已实现 | 只读监控（采样、面板、历史）+ 服务化（`resguard service install\|start\|stop\|uninstall`）；负载维持不可用——配置开着维持会被拒绝启动；第二步待做 |

## 文档

- [文档导航](docs/README.md) —— 全部文档与架构图的入口
- [架构说明](docs/architecture.md) —— 模块划分、数据流、控制回路（含架构图 图1–图4）
- [开发指南](docs/DEVELOPMENT.md) —— 环境准备、编译与测试、本地运行 daemon、API 示例与常见问题
- [技术路线图](docs/roadmap.md) —— 工作流阶段与进入条件（图5）

## 社区

- 发现安全问题请按 [SECURITY.md](SECURITY.md) 走 GitHub 私密安全报告，不要开公开 issue
- 贡献代码先看 [CONTRIBUTING.md](CONTRIBUTING.md)（构建、测试与 PR 流程）
- Bug 与功能建议请到 [GitHub Issues](https://github.com/langkye/resguard/issues)

## 路线图

- 磁盘 IO / 网络流量维度
- `.deb` / `.rpm` 安装包
- 多机聚合面板与告警
- Windows 支持（第一步已实现：只读监控 + 服务化；负载维持第二步待做）

## 不做什么

- 不限制、不暂停、不杀死 ResGuard 以外的任何进程
- 不提供远程访问和鉴权（HTTP 只绑回环地址）
- 不在容器内自动识别 cgroup 配额

## 第三方声明

网页面板引带的 uPlot 1.6.32（`web/vendor/`）以 MIT 许可发布，许可原文见 [web/vendor/LICENSE.uplot](web/vendor/LICENSE.uplot)。本项目自身的许可见 [LICENSE](LICENSE)。

## License

MIT
