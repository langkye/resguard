# ResGuard Windows 真机验证程序

对 Windows 真机上的 `resguard.exe` 做逐项验证并出报告（条目 17）。设计规格见
`docs/superpowers/specs/2026-12-18-windows-verify-harness-design.md`，任务分解见
`docs/superpowers/plans/2026-12-18-windows-verify-harness.md`。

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
`-Mode Report|Direct`、`-KnownFail`（已知预期失败的检查 id，如 `C2e`）、`-KeepFiles`（保留临时目录）。

## 产物

- `report.json` — 机读报告（`schema_version: 1`，字段见规格 §4.1）
- `report.md` — 人读摘要（判定、检查明细表、失败详情）
- `manual-checks.md` — 人工检查项说明
- `evidence/` — 各检查证据（sc.txt、events.txt、pipes.txt、pipe-acl-system.txt…，单文件超 256 KB 截头）
- `resguard-windows-verify-<时间戳>.zip` — 以上打包（< 5 MB）

退出码：`0` 通过（或仅已知预期失败）、`1` 有失败、`2` 无可判定结果或入口错误。

## 安全边界

- 只删本程序登记过的路径；SCM 已有 `resguard` 服务时服务组整体 blocked，不覆盖用户安装
- 口令只进内存（`Read-Host -AsSecureString`）；报告与日志不含口令
- 负载进程（C3）与第二账号 daemon 在 `finally` 里强杀
