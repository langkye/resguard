# ResGuard

**资源守望** —— 把服务器资源利用率维持在设定水平线的轻量守护进程。

ResGuard 持续监视 CPU 与内存利用率。当利用率低于目标时，它拉起自己的负载子进程把利用率补上来；当利用率高于目标时，它回收自己的子进程。它**只管自己的进程**，永远不会干预系统上其他程序。

## 为什么需要它

很多场景下我们希望机器"看起来不空闲"：

- 云主机 / 弹性实例因长期空闲被回收、降配或标记为闲置
- 需要让机器保持"热"状态，避免冷启动延迟
- 需要在指定利用率下长时间运行，观察稳定性

ResGuard 就是为这些场景准备的：**低占用、单二进制、无外部依赖、装完即忘**。

## 特性

- **守护进程**：单个静态二进制，Linux 下稳态 RSS 约 3–5 MB，空闲采样 CPU < 0.3%
- **CPU 维持**：死区 + 比例步进控制，worker 按预算制占空比运行（低核数机器上也能细调），增益在线自适应，无需按机器调参
- **内存维持**：单 holder 进程，每秒只读自身 RSS、缺页才补页，稳态开销趋近于零；安全底线优先，内存紧张时无条件让位
- **安全边界**：只 spawn/kill 自己的进程；holder `oom_score_adj=1000`；HTTP 只绑 127.0.0.1；运行时目录 `flock` 单实例保护
- **面板**：TUI 和网页都是纯客户端，可随时开关，不影响守护进程工作
- **数据**：SQLite（WAL），1 秒采样，默认保留 7 天，自动降采样与清理
- **孤儿保护**：父进程崩溃也不会留下失控的 busy loop
- **无构建链网页**：纯静态 HTML + vendored uPlot，不需要 Node

## 快速开始

**1. 安装**（构建产物为全静态 musl 二进制，不依赖系统库）：

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard-linux-amd64 -o resguard
chmod +x resguard
sudo mv resguard /usr/local/bin/
```

ARM64 机器把文件名换成 `resguard-linux-arm64`。

**2. 装成系统服务**（推荐）：

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard.service -o resguard.service
sudo install -m 644 resguard.service /etc/systemd/system/resguard.service
sudo systemctl daemon-reload
sudo systemctl enable --now resguard
```

系统服务以 root 运行，它的 socket 文件只有 root 能连：命令行与终端面板都要加 `sudo`。也可以不装系统服务，在用户会话里直接跑前台命令；系统实例与用户实例并存时，Phase 1 只探测并告警。

**3. 看面板**：

```bash
sudo resguard tui          # 终端面板
sudo resguard http on      # 打开网页，然后访问 http://127.0.0.1:7788
sudo resguard status       # 一次性查询，适合脚本
```

没有 systemd 的环境直接跑前台命令，用 `nohup`、`tmux` 一类工具挂着：

```bash
resguard daemon
```

## 命令

```
resguard daemon [--config PATH]     # 守护进程，前台运行，交给 systemd
resguard tui                         # 终端面板
resguard status [--json]             # 一次性查询，适合脚本
resguard http on|off                 # 开关 HTTP 服务
resguard memory on|off|target PERCENT # 开关内存维持或改内存目标
resguard cleanup [--older-than DAYS] # 手动清理历史数据
resguard worker --role cpu|mem       # 内部使用：负载子进程
```

## 配置

查找顺序：`--config PATH` → cwd 逐级向上找项目级配置：同目录已有 `conf/resguard.runtime.toml`（运行时副本）就直接用；遇到 `conf/resguard.toml`（仓库自带的开发默认配置，clone 即跑；`conf/resguard.example.toml` 是全字段中文注释模板，正式部署复制一份再改）时先复制出同目录副本再改用副本——运行时修改只写副本，受管的 `conf/resguard.toml` 永不被写（副本已加入 `.gitignore`；想用仓库默认值就删掉副本）→ `~/.config/resguard/config.toml`（或 `/etc/resguard/config.toml`，`--config` 覆盖）→ 内置默认值。`--config`、用户级与系统级配置仍直接读写原文件。`[store] path` 的相对路径相对「提供它的配置文件所在目录」解释。用户级配置的默认值：

```toml
[control]
enabled = true
target_cpu = 30.0          # 整机 CPU 利用率目标（%）
deadband = 5.0             # 死区半宽（%），target ± deadband 内不动作
max_workers = 0            # 0 = 跟随可见核数
max_cpu_share = 0.0        # Phase 2 起生效（可选 cgroup 硬上限）；Phase 1 忽略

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

修改配置后向守护进程发送 `SIGHUP` 即可热重载，非法配置会被拒绝并保留旧值。

## 文档

- [文档导航](docs/README.md) —— 全部文档与架构图的入口
- [开发指南](docs/DEVELOPMENT.md) —— 环境准备、编译与测试、本地运行 daemon、API 示例与常见问题
- [架构说明](docs/architecture.md) —— 模块划分、数据流、控制回路（含架构图 图1–图4）
- [技术路线图](docs/roadmap.md) —— 阶段与进入条件（图5）
- [设计规格](docs/superpowers/specs/2026-12-14-resguard-design.md) —— 完整设计与决策记录（已批准基线，2026-12-15：定案修订与 1b 已落入）
- [设计定案记录](docs/reviews/2026-12-15-design-decisions.md) —— 2026-12-15 用户对 H1、H2、M1、M3 的定案原文、落实位置与第二轮定案（1b、M1 退避）
- [设计审查摘要](docs/reviews/2026-12-15-design-review.md) —— 独立审查结论与问题清单（正文保留审查时的原始状态，文首有定案后的状态更新）
- [交接报告](docs/handover/2026-12-15-macbook-to-macmini.md) —— MacBook → Mac mini 迁移记录
- [阶段状态报告](docs/reports/2026-12-15-design-review-status.md) —— 「文档先行」任务的落盘与验证记录

## 路线图

| 阶段 | 内容 |
|---|---|
| **Phase 1（当前）** | CPU + 内存维持、SQLite 存储、TUI + 网页面板、配置热重载、systemd 集成 |
| Phase 2 | 磁盘 IO / 网络流量维度、Prometheus `/metrics`、`.deb`/`.rpm` |
| Phase 3 | 多机聚合面板、告警、Windows 支持 |

## 不做什么

- 不限制、不暂停、不杀死 ResGuard 以外的任何进程
- 本期不提供远程访问和鉴权（HTTP 只绑回环地址）
- 本期不在容器内自动识别 cgroup 配额

## 第三方声明

网页面板引带的 uPlot 1.6.32（`web/vendor/`）以 MIT 许可发布，许可原文见 [web/vendor/LICENSE.uplot](web/vendor/LICENSE.uplot)。本项目自身的许可见 [LICENSE](LICENSE)。

## License

MIT
