# ResGuard Windows 真机验证程序：入口与编排。
# 拓扑与顺序（规格 §7）：管理员=服务拓扑（C2a–C2f → C1a/C1b/C3/C4/C5a/C5b → C2i → C2g → C2h →
# C5c → C5d 条件）；非管理员=前台 daemon 拓扑（C1b/C3/C4/C5a，服务组 blocked）。
[CmdletBinding()]
param(
    # 被测 resguard.exe；不给则从脚本目录/父目录/PATH 探测（规格 §2）
    [string]$Exe,
    # ci=CI 冒烟（环境自动决定 skip）；full=真机全量。tier 记入报告元数据
    [ValidateSet('ci', 'full')]
    [string]$Tier = 'full',
    # 跨会话检查的第二本地账号（可选；不给→C1c/C1d skip）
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
    # SelfTest.ps1 把结果码当返回值给出（0=全绿，1=有红；5.1 里子脚本的 exit 只退自己、控制权会返回，
    # 所以这里必须捕获并自己 exit——ci.yml 的 run 行用 -File 调本脚本，-File 顶层 exit = 进程退出码）
    $selfTestExit = & (Join-Path $PSScriptRoot 'lib\SelfTest.ps1')
    exit $selfTestExit
}

# ---------- 模块导入 ----------
# 5.1 的 Import-Module 没有 -Path：路径走位置参数（第二轮 CI 抓到，与 SelfTest.ps1 同一条规则）
# -DisableNameChecking：Log-/Block-/Collect-/Quote- 等自用动词不进审批表，WARNING 是噪音
$libDir = Join-Path $PSScriptRoot 'lib'
foreach ($moduleFile in (Get-ChildItem -Path $libDir -Filter '*.psm1' | Sort-Object Name)) {
    Import-Module $moduleFile.FullName -Force -DisableNameChecking
}

# ---------- 小工具 ----------
$script:LogFile = $null
function Log-Step {
    param([string]$Message)
    $line = ("[{0}] {1}" -f (Format-UtcIso8601 -Time (Get-Date)), $Message)
    Write-Host $line
    if ($script:LogFile) {
        try { Add-Content -LiteralPath $script:LogFile -Value $line -Encoding UTF8 } catch { }
    }
}

function ConvertTo-JsonlEvent {
    # Direct 模式：一行 JSON 事件
    param([Parameter(Mandatory)]$Object)
    return ((ConvertTo-Json -InputObject $Object -Depth 10 -Compress))
}

function Emit-PendingChecks {
    # Direct 模式逐检查发 JSONL；Report 模式只推进度日志
    param([Parameter(Mandatory)]$State, [Parameter(Mandatory)][ref]$Emitted)
    while ($Emitted.Value -lt $State.Checks.Count) {
        $check = $State.Checks[$Emitted.Value]
        if ($Mode -eq 'Direct') {
            Write-Output (ConvertTo-JsonlEvent -Object ([ordered]@{ type = 'check'; check = $check }))
        }
        else {
            Log-Step ("{0} → {1}{2}" -f $check.id, $check.status, $(if ($check.reason) { "（$($check.reason)）" } else { '' }))
        }
        $Emitted.Value++
    }
}

function Block-Check {
    # 依存失败时把一个检查记 blocked（不跑）
    param([Parameter(Mandatory)]$State, [Parameter(Mandatory)][string]$Id, [Parameter(Mandatory)][string]$Title, [Parameter(Mandatory)][string]$SpecRef, [string]$Tier, [Parameter(Mandatory)][string]$Reason, [string[]]$Evidence = @())
    Add-Result -State $State -Id $Id -Title $Title -SpecRef $SpecRef -Tier $Tier -Status 'blocked' -Reason $Reason -Evidence $Evidence
}

function Get-CheckMeta {
    # id → (title, specRef, tier) 速查：blocked 补记用。tier 是规格 §3 里该检查的固定标注
    # （§4.1 checks[].tier 只认 ci|real；运行模式另存 harness.tier，两者不能混——第五轮 CI 抓到 'full' 进了 Add-Result）
    return @{
        'C0b' = @('版本探测', 'C0b', 'ci')
        'C0c' = @('sidecar 完整性（哈希核对）', 'C0c', 'ci')
        'C0d' = @('环境前置（管理员/会话/控制台）', 'C0d', 'ci')
        'C1a' = @('系统管道在服务 RUNNING 时存在 + ACL 采证', 'windows-step1 §4 / C1a', 'ci')
        'C1b' = @('status 拿到应答且 os=windows', 'windows-step1 §11 / C1b', 'ci')
        'C1c' = @('第二账号实例隔离（独立管道+独立配置）', 'windows-step1 §11 / C1c', 'real')
        'C1d' = @('第二账号无实例时 status 清晰报错', 'windows-step1 §11 / C1d', 'real')
        'C2a' = @('服务安装：退出 0、Auto、LocalSystem、binPath 带对配置', 'windows-step1 §11 / C2a', 'ci')
        'C2b' = @('服务启动：Running 且进程映像是被测 exe', 'windows-step1 §11 / C2b', 'ci')
        'C2c' = @('系统管道应答且实例存活', 'windows-step1 §11 / C2c', 'ci')
        'C2d' = @('Event Log 里有 ResGuard 事件', 'windows-step1 §11 / C2d', 'ci')
        'C2e' = @('事件消息语言中立可读（无本地化样板文）', 'windows-step1 §11 / C2e', 'ci')
        'C2f' = @('http off 写回服务配置且不越界用户/系统配置', 'windows-step1 §11 / C2f', 'ci')
        'C2g' = @('服务停止：CLI 退出 0、Stopped、系统管道消失', 'windows-step1 §11 / C2g', 'ci')
        'C2h' = @('服务卸载：退出 0 且服务消失', 'windows-step1 §11 / C2h', 'ci')
        'C2i' = @('服务进程被杀后故障恢复自动拉回', 'windows-step1 §11 / C2i', 'ci')
        'C3a' = @('CPU 总量对照（负载相）', 'windows-step1 §11 / C3a', 'ci')
        'C3b' = @('逐核负载对照', 'windows-step1 §11 / C3b', 'ci')
        'C3c' = @('内存字段对照', 'windows-step1 §11 / C3c', 'ci')
        'C3d' = @('页面文件对照', 'windows-step1 §11 / C3d', 'ci')
        'C4a' = @('status 文本输出关键字段齐全', 'windows-step1 §11 / C4a', 'ci')
        'C4b' = @('status --json 解析与只读 platform 字段', 'windows-step1 §11 / C4b', 'ci')
        'C4c' = @('网页经服务实例 HTTP（CSP、api/status、静态资源）', 'windows-step1 §11 / C4c', 'ci')
        'C5a' = @('原子写 sharing violation 实况', 'windows-step1 §11 / C5a', 'ci')
        'C5b' = @('服务账户 store 默认路径', 'windows-step1 §11 / C5b', 'ci')
        'C5c' = @('服务经 %ProgramData% 找系统级配置', 'windows-step1 §11 / C5c', 'ci')
        'C6a' = @('开关拉起/回收 worker（PUT /api/control + worker_pids）', 'windows-step2 §11 / C6a', 'ci')
        'C6b' = @('孤儿清理：强杀 daemon 后 worker 随 Job Object 消失', 'windows-step2 §11 / C6b', 'ci')
        'C6c' = @('holder 启停与驻留上报（低目标）', 'windows-step2 §11 / C6c', 'ci')
        'C6d' = @('worker 进程优先级 BelowNormal', 'windows-step2 §11 / C6d', 'ci')
        'C6e' = @('状态 worker 数与进程实测一致', 'windows-step2 §11 / C6e', 'ci')
        'C7a' = @('稳态贴目标 10 分钟（主判据）', 'windows-step2 §11 / C7a', 'real')
        'C7b' = @('计时探针：TimeIncrement + 忙烧对拍', 'windows-step2 §11 / C7b', 'real')
        'C7c' = @('Sleep(1ms) 精度探针（timer resolution 生效性）', 'windows-step2 §11 / C7c', 'real')
        'C7d' = @('duty 精度（worker CPU/墙钟/命令占空比）', 'windows-step2 §11 / C7d', 'real')
        'C7e' = @('holder 长稳（5 分钟驻留漂移）', 'windows-step2 §11 / C7e', 'real')
        'C7f' = @('底线触发（高 floor 配置必触发）', 'windows-step2 §11 / C7f', 'real')
        'C7g' = @('混合架构增益波动观察', 'windows-step2 §11 / C7g', 'real')
    }
}

function Add-ManualChecks {
    # 人工检查项（real-manual）：C1e/C3e/C4d/C4e，写 manual_checks + manual-checks.md
    #（§4.1 结构 {id,title,how,expect}）
    param([Parameter(Mandatory)]$State)
    $state.ManualChecks.Add([ordered]@{
        id = 'C1e'; title = '第二账号真实交互登录跑 status'
        how = '用第二个本地账号真实登录（RDP 或切换用户），跑 resguard status。'
        expect = '应答来自该账号自己的实例（resguard-<SID> 管道），文案清晰、不悬挂。'
    })
    $state.ManualChecks.Add([ordered]@{
        id = 'C3e'; title = '任务管理器 CPU 口径人工对照'
        how = '负载相期间开任务管理器，与 harness 采样值对照。'
        expect = '两者数量级一致即可（任务管理器是 utility 口径、含周期性系统活动，轻载/睿频下有出入属正常）。'
    })
    $state.ManualChecks.Add([ordered]@{
        id = 'C4d'; title = '网页视觉核对（浏览器）'
        how = '浏览器打开报告里的 http://127.0.0.1:<端口>/。'
        expect = '瓦片/图表渲染正常；设置弹窗四组开关齐全（运行计划、CPU 控制、内存控制、HTTP 服务），CPU 与内存维持开关可点（文案「开启维持／暂停维持」「开启内存维持／关闭内存维持」，不出现「本平台不支持维持」禁用态）；F12 控制台无报错。'
    })
    $state.ManualChecks.Add([ordered]@{
        id = 'C4e'; title = 'TUI 在 Windows 终端'
        how = 'Windows 终端跑 resguard tui。'
        expect = '布局正常、中文不乱码、q 退出后终端状态还原（清屏/光标恢复）。CI 已有管道拒绝用例兜底。'
    })
}

# ---------- 报告目录与工作区 ----------
$reportStart = Get-Date
if (-not $OutputDir) {
    $OutputDir = Join-Path $env:TEMP ("resguard-verify-{0}" -f (Get-Date -Format 'yyyyMMdd-HHmmss'))
}
New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
# evidence 目录在 OutputDir 顶层（§4.3/§5 产物布局）——不放 workspace，Cleanup-Registry 会把 workspace 整个删掉
#（第八轮 CI 抓到：证据写在 workspace\evidence 里，收尾清理后 zip 与 artifact 里都没有 evidence/）
$evidenceDir = Join-Path $OutputDir 'evidence'
New-Item -ItemType Directory -Path $evidenceDir -Force | Out-Null
$script:LogFile = Join-Path $evidenceDir 'harness.log'
Log-Step ("harness 启动（tier={0} mode={1}）" -f $Tier, $Mode)

# §5：manual-config.toml——给人工项用的现成配置（http 固定回环端口 21437、维持全关）；
# 两步法 C2j 的重启步也用它装服务（规格 §7.3）
Write-Utf8NoBomFile -Path (Join-Path $OutputDir 'manual-config.toml') -Text (New-HarnessConfig -HttpPort 21437)

$state = New-ReportState -Mode $Mode -Tier $Tier
$state.Harness.started_at = (Format-UtcIso8601 -Time $reportStart)
$emitted = 0

# 预检快照（C5b/C5c 清理判定、§7.1 护栏）——store 存在性按全部候选路径判（不止 %ProgramData%）
$systemConfigBefore = (Test-Path -LiteralPath (Join-Path $env:ProgramData 'resguard\config.toml'))
$storeExistedBefore = $false
foreach ($candidate in (Get-DefaultStoreCandidates -SystemRoot $env:SystemRoot -ProgramDataDir $env:ProgramData)) {
    if (Test-Path -LiteralPath $candidate[1]) { $storeExistedBefore = $true }
}
$serviceExistedBefore = [bool](Get-ResguardService)
Log-Step ("快照：system_config={0} store={1} service_existed={2}" -f $systemConfigBefore, $storeExistedBefore, $serviceExistedBefore)

$port = Get-FreeLoopbackPort
$ws = New-HarnessWorkspace -Root (Join-Path $OutputDir 'workspace') -HttpPort $port
$ctx = @{
    ExePath = ''
    ConfigPath = $ws.ConfigPath
    EvidenceDir = $evidenceDir
    HttpPort = $port
    State = $state
    # 检查行 evidence 不再泛写 'evidence/' 占位——只列具体文件名
    #（检查内写证据的自己带名单，采集器写的由编排侧 Add-EvidenceToCheck 归属）
    Evidence = @()
    ReportStart = $reportStart
    SecondAccount = $SecondAccount
    Credential = $null
    MarkerDir = $ws.Root
    StoreExistedBefore = $storeExistedBefore
}

$foregroundProc = $null
$serviceTouched = $false

try {
    # ---------- C0 ----------
    Log-Step 'C0：被测物与环境'
    $resolvedExe = $Exe
    if (-not $resolvedExe) {
        $candidates = @(
            (Join-Path $PSScriptRoot 'resguard.exe'),
            (Join-Path (Split-Path -Parent $PSScriptRoot) 'resguard.exe'),
            (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'resguard.exe')
        )
        foreach ($candidate in $candidates) {
            if (Test-Path -LiteralPath $candidate) { $resolvedExe = $candidate; break }
        }
        if (-not $resolvedExe) {
            $fromPath = Get-Command 'resguard.exe' -ErrorAction SilentlyContinue
            if ($fromPath) { $resolvedExe = $fromPath.Source }
        }
    }
    if ($resolvedExe -and (Test-Path -LiteralPath $resolvedExe)) {
        # 绝对化：SCM PathName 与服务进程映像都是绝对路径，相对 -Exe 比不上（第八轮 CI 抓到：
        # C2a binary_ok=False、C2b 映像不符，全是「resguard-windows-amd64.exe」相对路径惹的）
        $resolvedExe = (Resolve-Path -LiteralPath $resolvedExe).ProviderPath
    }
    $ctx.ExePath = $resolvedExe
    $checkMeta = Get-CheckMeta

    $exeOk = $false
    $sha256 = $null
    $c0aStart = Get-Date
    if ($resolvedExe -and (Test-Path -LiteralPath $resolvedExe)) {
        $exeOk = $true
        $sha256 = Get-ExeSha256 -ExePath $resolvedExe
        Add-Result -State $state -Id 'C0a' -Title 'exe 存在并记 SHA-256' -SpecRef 'C0a' -Tier 'ci' -Status 'pass' -Measurements @{ sha256 = $sha256; exe_path = $resolvedExe } -StartedAt $c0aStart
    }
    else {
        Add-Result -State $state -Id 'C0a' -Title 'exe 存在并记 SHA-256' -SpecRef 'C0a' -Tier 'ci' -Status 'fail' -Reason ('找不到被测 exe（给了 "{0}"；探测过脚本目录/父目录/PATH）' -f $Exe) -StartedAt $c0aStart
    }

    if (-not $exeOk) {
        # 没有被测物：其余全部 blocked，直接出报告
        foreach ($id in @('C0b', 'C0c', 'C0d', 'C1a', 'C1b', 'C1c', 'C1d', 'C2a', 'C2b', 'C2c', 'C2d', 'C2e', 'C2f', 'C2g', 'C2h', 'C2i', 'C3a', 'C3b', 'C3c', 'C3d', 'C4a', 'C4b', 'C4c', 'C5a', 'C5b', 'C5c', 'C6a', 'C6b', 'C6c', 'C6d', 'C6e', 'C7a', 'C7b', 'C7c', 'C7d', 'C7e', 'C7f', 'C7g')) {
            $meta = $checkMeta[$id]
            Block-Check -State $state -Id $id -Title $meta[0] -SpecRef $meta[1] -Tier $meta[2] -Reason '没有被测 exe（C0a 失败）'
        }
    }
    else {
        # C0b 版本探测
        $c0bStart = Get-Date
        $probe = Invoke-VersionProbe -ExePath $resolvedExe
        # 版本行两种历史形态都认：`resguard 0.3.0` 与 `resguard version: 0.3.0`（版本子命令现行格式）
        $versionOk = ($probe.exit_code -eq 0 -and $probe.output -match '^resguard(\s+version:)?\s+\d+\.\d+\.\d+')
        Add-Result -State $state -Id 'C0b' -Title '版本探测' -SpecRef 'C0b' -Tier 'ci' -Status $(if ($versionOk) { 'pass' } else { 'fail' }) -Reason $(if ($versionOk) { '' } else { "退出码 $($probe.exit_code)，输出「$($probe.output)」" }) -Measurements @{ exit_code = $probe.exit_code; output = $probe.output } -StartedAt $c0bStart

        # C0c sidecar 完整性
        $c0cStart = Get-Date
        $commitInfo = Resolve-CommitSource -ExePath $resolvedExe -CommitParameter $Commit
        if ($commitInfo.source -eq 'sidecar') {
            $computed = Get-ExeSha256 -ExePath $resolvedExe
            $match = ($computed -eq $commitInfo.sha256)
            Add-Result -State $state -Id 'C0c' -Title 'sidecar 完整性（哈希核对）' -SpecRef 'C0c' -Tier 'ci' -Status $(if ($match) { 'pass' } else { 'fail' }) -Reason $(if ($match) { '' } else { 'sidecar 登记哈希与实测不一致：分发完整性问题' }) -Measurements @{ sidecar_sha256 = $commitInfo.sha256; computed_sha256 = $computed; commit = $commitInfo.commit; source = $commitInfo.source } -StartedAt $c0cStart
        }
        else {
            Add-Result -State $state -Id 'C0c' -Title 'sidecar 完整性（哈希核对）' -SpecRef 'C0c' -Tier 'ci' -Status 'skip' -Reason $(if ($commitInfo.source -eq 'parameter') { "sidecar 不在（$($resolvedExe).sha256）；commit 取自 -Commit 参数" } else { "sidecar 不在且未给 -Commit：commit 源 none" }) -Measurements @{ source = $commitInfo.source; commit = $commitInfo.commit } -StartedAt $c0cStart
        }

        # C0d 环境前置（只记录不判）
        $c0dStart = Get-Date
        $isAdmin = Test-IsAdmin
        $session = Get-SessionInfo
        $psVersion = Get-PowerShellVersion
        $osFp = Get-OsFingerprint
        Add-Result -State $state -Id 'C0d' -Title '环境前置（管理员/会话/控制台）' -SpecRef 'C0d' -Tier 'ci' -Status 'pass' -Measurements @{ is_admin = $isAdmin; session_id = $session.session_id; is_interactive = $session.is_interactive; console_input_redirected = $session.console_input_redirected } -StartedAt $c0dStart

        # subject/environment 落位（§4.1 字段序与命名）
        $exeSize = $null
        if (Test-Path -LiteralPath $resolvedExe) { $exeSize = (Get-Item -LiteralPath $resolvedExe).Length }
        $state.Subject = [ordered]@{
            exe_path = $resolvedExe
            exe_sha256 = $sha256
            file_size_bytes = $exeSize
            version_output = $probe.output
            version = (Get-VersionStringFromOutput -Output $probe.output)
            commit = $commitInfo.commit
            commit_source = $commitInfo.source
        }
        $cultureName = $null
        try { $cultureName = (Get-Culture).Name } catch { }
        $totalMemBytes = $null
        try { $totalMemBytes = [uint64](Get-CimInstance -ClassName Win32_ComputerSystem -ErrorAction Stop | Select-Object -First 1 -ExpandProperty TotalPhysicalMemory) } catch { }
        $state.Environment = [ordered]@{
            os = $osFp
            powershell = $psVersion
            is_admin = $isAdmin
            session_id = $session.session_id
            is_interactive = $session.is_interactive
            culture = $cultureName
            logical_processors = [int]$env:NUMBER_OF_PROCESSORS
            total_physical_memory_bytes = $totalMemBytes
            hostname = $env:COMPUTERNAME
            service_existed_before = $serviceExistedBefore
            system_config_existed_before = $systemConfigBefore
            store_existed_before = $storeExistedBefore
        }

        # ---------- 口令（唯一入口；Direct/非交互不给） ----------
        if ($SecondAccount -and $Mode -eq 'Report' -and [Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
            $ctx.Credential = Get-CredentialFromConsole -AccountName $SecondAccount
        }

        if ($BootCheck) {
            # ---------- C2j（开机自启两步法第二步） ----------
            Log-Step '-BootCheck：只查开机自启条件'
            Invoke-BootConditionsCheck -Ctx $ctx
        }
        elseif (-not $isAdmin) {
            # ---------- 前台 daemon 拓扑（非管理员） ----------
            Log-Step '拓扑：非管理员 → 前台 daemon'
            foreach ($id in @('C2a', 'C2b', 'C2c', 'C2d', 'C2e', 'C2f', 'C2g', 'C2h', 'C2i', 'C1a', 'C5b', 'C5c')) {
                $meta = $checkMeta[$id]
                Block-Check -State $state -Id $id -Title $meta[0] -SpecRef $meta[1] -Tier $meta[2] -Reason '需要管理员（服务拓扑）'
            }
            $stderrFile = Join-Path $evidenceDir 'daemon.stderr.txt'
            $foregroundProc = Start-ForegroundDaemon -ExePath $resolvedExe -ConfigPath $ws.ConfigPath -StderrFile $stderrFile
            Start-Sleep -Seconds 3
            $up = Wait-PipeAnswer -ExePath $resolvedExe -TimeoutSeconds 20
            if (-not $up.Ok) {
                foreach ($id in @('C1b', 'C3a', 'C3b', 'C3c', 'C3d', 'C4a', 'C4b', 'C4c', 'C5a')) {
                    $meta = $checkMeta[$id]
                    Block-Check -State $state -Id $id -Title $meta[0] -SpecRef $meta[1] -Tier $meta[2] -Reason '前台 daemon 20 秒内没起来（见 harness-config 与 daemon.stderr）'
                }
            }
            else {
                Invoke-C1bOwnStatus -Ctx $ctx
                Invoke-C3Group -Ctx $ctx
                Invoke-C4Group -Ctx $ctx
                Invoke-C5aWriteBackLock -Ctx $ctx
            }
        }
        else {
            # ---------- 服务拓扑（管理员） ----------
            Log-Step '拓扑：管理员 → 服务生命周期'
            if ($serviceExistedBefore) {
                # §7.1 护栏：不覆盖用户安装
                foreach ($id in @('C2a', 'C2b', 'C2c', 'C2d', 'C2e', 'C2f', 'C2g', 'C2h', 'C2i', 'C1a', 'C5b', 'C5c')) {
                    $meta = $checkMeta[$id]
                    Block-Check -State $state -Id $id -Title $meta[0] -SpecRef $meta[1] -Tier $meta[2] -Reason 'SCM 已有 resguard 服务（§7.1 护栏：不覆盖用户安装）'
                }
                # 前台 daemon 兜底跑互不干扰的检查
                $stderrFile = Join-Path $evidenceDir 'daemon.stderr.txt'
                $foregroundProc = Start-ForegroundDaemon -ExePath $resolvedExe -ConfigPath $ws.ConfigPath -StderrFile $stderrFile
                Start-Sleep -Seconds 3
                $up = Wait-PipeAnswer -ExePath $resolvedExe -TimeoutSeconds 20
                if ($up.Ok) {
                    Invoke-C1bOwnStatus -Ctx $ctx
                    Invoke-C3Group -Ctx $ctx
                    Invoke-C4Group -Ctx $ctx
                    Invoke-C5aWriteBackLock -Ctx $ctx
                }
                else {
                    foreach ($id in @('C1b', 'C3a', 'C3b', 'C3c', 'C3d', 'C4a', 'C4b', 'C4c', 'C5a')) {
                        $meta = $checkMeta[$id]
                        Block-Check -State $state -Id $id -Title $meta[0] -SpecRef $meta[1] -Tier $meta[2] -Reason '前台 daemon 20 秒内没起来'
                    }
                }
            }
            else {
                $serviceTouched = $true
                Invoke-C2aInstall -Ctx $ctx
                Emit-PendingChecks -State $state -Emitted ([ref]$emitted)
                Invoke-C2bStart -Ctx $ctx
                Invoke-C2cPipeAnswer -Ctx $ctx
                Invoke-C2dEventsExist -Ctx $ctx
                Invoke-C2eEventMessageClean -Ctx $ctx
                # C2 窗口取证（服务活着时）：事件/管道/进程/sc 快照（第八轮前根本没人调它，evidence 是空的）
                $c2eEvidence = Collect-ServiceEvidence -EvidenceDir $evidenceDir -Since $reportStart -Prefix 'c2e'
                # 快照归属到 C2e 行（检查行 evidence 列具体文件名）
                Add-EvidenceToCheck -State $state -Id 'C2e' -Files $c2eEvidence
                # 服务活着 + HTTP 还开着（harness 配置 http_enabled=true）的窗口：C1/C3/C4/C5a/C5b
                Invoke-C1aSystemPipeAcl -Ctx $ctx
                Invoke-C1bOwnStatus -Ctx $ctx
                Invoke-C4Group -Ctx $ctx
                Invoke-C3Group -Ctx $ctx
                Invoke-C5aWriteBackLock -Ctx $ctx
                Invoke-C5bServiceStoreDefault -Ctx $ctx
                # C2f（先 on 再 off，结束时 http 关）：放这里避免把 C4c 的 HTTP 断在前头
                Invoke-C2fHttpWriteBack -Ctx $ctx
                # 故障恢复 → 停止 → 卸载
                Invoke-C2iRecovery -Ctx $ctx
                Invoke-C2gStop -Ctx $ctx
                Invoke-C2hUninstall -Ctx $ctx
                # 服务不在窗口：C5c（自带安装/卸载），C5d 条件
                Invoke-C5cSystemConfigMarker -Ctx $ctx
                # 收尾取证：停止/卸载/C5c 之后的最终 SCM 状态；快照归属到 C2h/C5c
                $finalEvidence = Collect-ServiceEvidence -EvidenceDir $evidenceDir -Since $reportStart -Prefix 'final'
                Add-EvidenceToCheck -State $state -Id 'C2h' -Files $finalEvidence
                Add-EvidenceToCheck -State $state -Id 'C5c' -Files $finalEvidence
                $bFailed = @($state.Checks | Where-Object { $_.id -eq 'C5b' -and $_.status -eq 'fail' }).Count -gt 0
                $cFailed = @($state.Checks | Where-Object { $_.id -eq 'C5c' -and $_.status -eq 'fail' }).Count -gt 0
                if ($bFailed -or $cFailed) {
                    Invoke-C5dSystemEnvEvidence -Ctx $ctx
                }
            }
        }

        # 跨会话 C1c/C1d（两拓扑都试；无账号/非交互自动 skip）
        if (-not $BootCheck) {
            Invoke-C1cSecondUserIsolation -Ctx $ctx
            Invoke-C1dSecondUserNoDaemon -Ctx $ctx
        }

        # 负载维持 C6/C7（自带独立 daemon：独占 runtime base/端口/临时 store，与拓扑 daemon 互不干扰）
        if (-not $BootCheck) {
            Invoke-LoadChecksGroup -Ctx $ctx -RunReal ($Tier -ne 'ci')
        }
    }

    # ---------- 人工检查项 ----------
    Add-ManualChecks -State $state
}
catch {
    Log-Step ("编排异常：{0}" -f $_.Exception.Message)
    Add-Result -State $state -Id 'H1' -Title 'harness 自身异常' -SpecRef '§7' -Tier 'ci' -Status 'fail' -Reason $_.Exception.Message -Detail ($_.ScriptStackTrace + '')
}
finally {
    if ($foregroundProc) { Stop-Daemon -Process $foregroundProc }
    Stop-BusyLoops
    if ($serviceTouched) {
        # 服务组中途断掉时兜底还原
        try {
            if (Get-ResguardService) {
                [void](Invoke-Resguard -ExePath $ctx.ExePath -Arguments @('service', 'stop') -TimeoutSeconds 40)
                [void](Invoke-Resguard -ExePath $ctx.ExePath -Arguments @('service', 'uninstall') -TimeoutSeconds 30)
                # 兜底强杀：停止控制失效时（产品缺陷，停止信号丢失），标记删除要等进程真停才落地
                $svc = Get-ResguardService
                if ($svc -and $svc.State -eq 'Running' -and $svc.ProcessId -gt 0) {
                    try { Stop-Process -Id $svc.ProcessId -Force -ErrorAction Stop } catch { }
                }
            }
        }
        catch { }
    }
    if (-not $KeepFiles) { Cleanup-Registry }
}

# ---------- 报告与产物 ----------
# harness.log 在索引定稿前写完（判定/新失败/已知集日志先行）——索引记录的字节数才与落盘一致
Emit-PendingChecks -State $state -Emitted ([ref]$emitted)
$summaryNow = Get-SummaryCounts -State $state
if ($Mode -eq 'Direct') {
    Write-Output (ConvertTo-JsonlEvent -Object ([ordered]@{ type = 'verdict'; verdict = $summaryNow.verdict; summary = $summaryNow }))
}
Log-Step ("判定：{0}" -f $summaryNow.verdict)

# 退出码判定提前算好、日志先落盘（§4.2 + D4 实现注记）；exit 本体在产物齐套之后
$knownIds = @()
if ($KnownFail) {
    $knownIds = @($KnownFail -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
}
$unknownFails = @($state.Checks | Where-Object { $_.status -eq 'fail' -and $knownIds -notcontains $_.id })
if ($unknownFails.Count -gt 0) {
    Log-Step ("新失败：{0}" -f (($unknownFails | ForEach-Object { $_.id }) -join ', '))
}
elseif ($summaryNow.verdict -eq 'fail') {
    Log-Step ("失败全在已知集（{0}）：退出码按 0" -f ($knownIds -join ', '))
}

Save-ReportMd -State $state -Path (Join-Path $OutputDir 'report.md')
Save-ManualChecksMd -State $state -Path (Join-Path $OutputDir 'manual-checks.md')

# evidence_index（§4.1：file/bytes/truncated——第八轮前字段名是 path、没有 truncated）。
# report.json 与 zip 不入索引：索引本身在 report.json 里，写索引必改其字节数（自指不可自洽）；
# zip 又含 report.json，同理。§4.1 样例本就只列 evidence/* 文件。system-env-raw.tmp 防御性排除
# （C5d 的原始转储不该存在，见 Checks.Files.psm1）。
$zipName = "resguard-windows-verify-{0}.zip" -f (Get-Date -Format 'yyyyMMdd-HHmmss')
# 报告产物路径打出来（目录 / report.md / zip），失败排查直接定位文件——必须在下面的索引枚举之前：
# harness.log 自身按字节数入索引，索引定稿后就不再写它
Log-Step ("报告目录：{0}" -f $OutputDir)
Log-Step ("report.md：{0}" -f (Join-Path $OutputDir 'report.md'))
Log-Step ("zip：{0}" -f (Join-Path $OutputDir $zipName))
$indexEntries = @()
$truncMap = Get-EvidenceTruncationMap
$excludedFromIndex = @('report.json', $zipName, 'system-env-raw.tmp')
foreach ($file in (Get-ChildItem -Path $OutputDir -File -ErrorAction SilentlyContinue)) {
    if ($excludedFromIndex -contains $file.Name) { continue }
    $indexEntries += [ordered]@{ file = $file.Name; bytes = $file.Length; truncated = $false }
}
if (Test-Path -LiteralPath $evidenceDir) {
    foreach ($file in (Get-ChildItem -Path $evidenceDir -File -ErrorAction SilentlyContinue)) {
        $truncated = $false
        if ($truncMap.ContainsKey($file.FullName)) { $truncated = [bool]$truncMap[$file.FullName] }
        $indexEntries += [ordered]@{ file = "evidence/$($file.Name)"; bytes = $file.Length; truncated = $truncated }
    }
}
$state.EvidenceIndex.Clear()
foreach ($entry in $indexEntries) { $state.EvidenceIndex.Add($entry) }

# report.json 只写一次（带终版索引）——zip 打的就是这一份，不再出现 zip 内旧版无索引 report.json 的不一致
[void](Save-ReportJson -State $state -Path (Join-Path $OutputDir 'report.json'))

# zip（<5 MB 期望；超限记进 evidence_index 注记，不判）。失败只上控制台：harness.log 已定稿，
# 索引之后不再写入
$zipPath = Join-Path $OutputDir $zipName
try {
    Compress-Archive -Path (Join-Path $OutputDir 'report.json'), (Join-Path $OutputDir 'report.md'), (Join-Path $OutputDir 'manual-checks.md'), (Join-Path $OutputDir 'manual-config.toml'), (Join-Path $OutputDir 'evidence') -DestinationPath $zipPath -Force
}
catch {
    Write-Host ("zip 失败：{0}" -f $_.Exception.Message)
}

# ---------- 退出码（§4.2 + D4 实现注记） ----------
if ($summaryNow.verdict -eq 'inconclusive') { exit 2 }
if ($unknownFails.Count -gt 0) {
    exit 1
}
exit 0
