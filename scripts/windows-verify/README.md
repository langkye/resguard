# ResGuard Windows 真机验证程序

对 Windows 真机上的 `resguard.exe` 做逐项验证并出报告。

## 运行要求

- Windows 10/11 或 Windows Server，PowerShell **5.1**（系统自带；不需要 PowerShell 7）
- 下载（或 CI 产物里）的 `resguard.exe` 与同目录的 sidecar `resguard.exe.sha256`
- 服务组检查（C2）与系统管道检查（C1a）需要**管理员** PowerShell 且交互会话
- 跨会话检查（C1c/C1d）可选：`-SecondAccount` 给一个**标准**本地账号，口令在控制台提示输入（不回显、不落盘）

## 用法

```powershell
# CI 冒烟子集（不需要交互）
powershell -ExecutionPolicy Bypass -File scripts\windows-verify\verify.ps1 -Tier ci -Exe resguard.exe -Commit <sha>

# 真机全量（管理员 PowerShell）
powershell -ExecutionPolicy Bypass -File scripts\windows-verify\verify.ps1 -Exe .\resguard.exe

# 带第二账号的跨会话检查
powershell -ExecutionPolicy Bypass -File scripts\windows-verify\verify.ps1 -Exe .\resguard.exe -SecondAccount SomeUser

# 开机自启两步法第二步：先 service install + 重启一次，重启后跑
powershell -ExecutionPolicy Bypass -File scripts\windows-verify\verify.ps1 -Exe .\resguard.exe -BootCheck

# 纯函数自测（CI 上跑；PowerShell 5.1）
powershell -ExecutionPolicy Bypass -File scripts\windows-verify\verify.ps1 -SelfTest
```

参数一览：`-Exe`（被测 exe，缺省从脚本目录/父目录探测）、`-Tier ci|full`、`-SecondAccount`、
`-Commit`（sidecar 缺席时的指纹兜底）、`-OutputDir`（报告目录）、`-BootCheck`、`-SelfTest`、
`-Mode Report|Direct`、`-KnownFail`（已知预期失败的检查 id，逗号分隔）、`-KeepFiles`（保留临时目录）。

## 产物

- `report.json` — 机读报告（`schema_version: 1`，字段见规格 §4.1）
- `report.md` — 人读摘要（判定、检查明细表、失败详情）
- `manual-checks.md` — 人工检查项说明
- `evidence/` — 各检查证据（sc.txt、events.txt、pipes.txt、pipe-acl-system.txt…，单文件超 256 KB 截头）
- `resguard-windows-verify-<时间戳>.zip` — 以上打包（< 5 MB）

退出码：`0` 通过（或仅已知预期失败）、`1` 有失败、`2` 无可判定结果或入口错误。

## 检查组速查

- **C0** 前置：exe 存在/SHA（C0a）、版本（C0b）、sidecar（C0c）、环境（C0d）
- **C1** 管道与隔离：系统管道 ACL（C1a）、自有 status（C1b）、第二账号（C1c/C1d real、C1e real-manual）
- **C2** 服务生命周期：安装/启动/管道/事件（C2a–C2d）、事件文案（C2e）、http 写回（C2f）、停止/卸载（C2g/C2h）、故障恢复（C2i）、开机自启第二步（C2j）
- **C3** 采样对照：CPU 总量/逐核/内存/页面文件（C3a–C3d，C3e real-manual）
- **C4** 面板：status 文本（C4a）、`--json`（C4b）、网页（C4c，C4d real-manual）
- **C5** 文件与配置：原子写（C5a）、服务 store 路径（C5b）、系统级配置（C5c）、系统环境证据（C5d 条件）
- **C6** 负载维持端到端（自带独立 daemon：独占 runtime base/回环端口/临时 store；`finally` 强杀）：
  开关拉起/回收 worker（C6a）、孤儿清理——强杀 daemon 后 worker 随 Job Object 消失（C6b）、
  holder 启停与驻留上报（C6c）、worker 优先级 BelowNormal（C6d）、状态 worker 数与进程实测一致（C6e）
- **C7** 负载维持真机组（`-Tier full`，CI 冒烟不跑）：稳态贴目标 10 分钟（C7a 主判据）、
  计时探针 TimeIncrement＋忙烧对拍（C7b）、Sleep(1ms) 精度（C7c）、duty 精度（C7d）、
  holder 长稳漂移（C7e）、底线触发（C7f，可用内存太少自动 skip）、混合架构增益观察（C7g，探测不到就 skip）

## 安全边界

- 只删本程序登记过的路径；SCM 已有 `resguard` 服务时服务组整体 blocked，不覆盖用户安装
- 口令只进内存（`Read-Host -AsSecureString`）；报告与日志不含口令
- 负载进程（C3）与第二账号 daemon 在 `finally` 里强杀
- 负载维持组（C6/C7）的 daemon/worker/holder 全部在独立工作目录与 runtime base 里，store 用临时路径，组结束强杀并清理
