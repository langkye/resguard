# ResGuard Windows 真机验证程序（条目 17）：入口与参数面。
# 设计规格：docs/superpowers/specs/2026-12-18-windows-verify-harness-design.md
# 本文件做参数解析与模式分派；检查编排主流程在 Task 8 落地。
[CmdletBinding()]
param(
    # 被测 resguard.exe；不给则从脚本目录/父目录/PATH 探测（规格 §2）
    [string]$Exe,
    # ci=CI 冒烟子集；full=当前环境能跑的全部
    [ValidateSet('ci', 'full')]
    [string]$Tier = 'full',
    # 跨会话检查的第二本地账号（可选；不给→相关项 skip）
    [string]$SecondAccount,
    # commit 指纹兜底来源（sidecar 缺席时用）
    [string]$Commit,
    # 报告目录
    [string]$OutputDir,
    # 开机自启两步法的第二步：只查不装（规格 §7.3）
    [switch]$BootCheck,
    # 纯函数自测（CI 跑；跑完即退）
    [switch]$SelfTest,
    # Direct=非交互契约：无提示、JSONL 进度流（规格 §10）
    [ValidateSet('Report', 'Direct')]
    [string]$Mode = 'Report',
    # 已知预期失败的检查 id（逗号分隔）：verdict 照实记 fail，但退出码按「无新问题」算（D4 实现注记）
    [string]$KnownFail,
    # 调试用：保留临时工作目录
    [switch]$KeepFiles
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

if ($SelfTest) {
    # SelfTest.ps1 自己 exit：0=全绿，1=有红（5.1 下 exit 会带出整个进程）
    & (Join-Path $PSScriptRoot 'lib\SelfTest.ps1')
}

# 以下编排主流程在 Task 8 落地；骨架阶段到此为止。
Write-Host 'resguard-windows-verify: 编排主流程尚未接入（Task 8）。'
exit 2
