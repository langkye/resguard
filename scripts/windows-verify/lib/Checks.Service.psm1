# C2 服务生命周期检查组（规格 §3 C2，windows-step1 §11 真机清单映射）。
# 顺序由编排决定：C2a 安装 → C2b 启动 → C2c 管道应答 → C2d/C2e 事件 → C2f 写回 →
# C2i 故障恢复 → C2g 停止 → C2h 卸载。C2j（开机自启两步法第二步）走 -BootCheck 分支。
Set-StrictMode -Version 2.0

$script:ServiceName = 'resguard'

function Get-ServiceExpectation {
    # 纯函数：对照期望（exe/config 路径、Auto、LocalSystem）逐项判定 binPath/StartMode/StartName
    param(
        [string]$PathName,
        [string]$StartMode,
        [string]$StartName,
        [string]$ExpectedExePath,
        [string]$ExpectedConfigPath
    )
    $binaryOk = $false
    $configOk = $false
    if ($PathName) {
        # windows-service 组装的 binPath：引号 exe + 参数（含空格的参数加引号）
        $lower = $PathName.ToLowerInvariant()
        $exeLower = ''
        if ($ExpectedExePath) { $exeLower = $ExpectedExePath.ToLowerInvariant() }
        $configLower = ''
        if ($ExpectedConfigPath) { $configLower = $ExpectedConfigPath.ToLowerInvariant() }
        $binaryOk = ($exeLower -and $lower.StartsWith('"' + $exeLower + '"'))
        $configOk = ($configLower -and $lower.Contains('--config') -and $lower.Contains('"' + $configLower + '"'))
        $binaryOk = $binaryOk -and $lower.Contains(' service run ')
    }
    return [ordered]@{
        binary_ok = [bool]$binaryOk
        config_ok = [bool]$configOk
        start_mode_ok = ($StartMode -eq 'Auto')
        account_ok = ($StartName -ieq 'LocalSystem')
        path_name = $PathName
        start_mode = $StartMode
        start_name = $StartName
    }
}

function Test-EventMessageClean {
    # 纯函数：语言中立判据——渲染后的 Message（去空白）与插入串（Properties[0]，去空白）一致。
    # 提供商未注册（E-145）时 Message 是本地化样板文，判不洁。
    param([string]$Message, [string]$InsertionText)
    $message = ''
    if ($Message) { $message = $Message.Trim() }
    $insertion = ''
    if ($InsertionText) { $insertion = $InsertionText.Trim() }
    if (-not $insertion) { return $false }
    if (-not $message) { return $false }
    return ($message -eq $insertion)
}

function Test-BootConditions {
    # 纯函数：C2j 判据（规格 §7.3）——服务在、Auto、运行中、进程启动时间在本次开机后 2 分钟内
    param(
        [bool]$ServiceExists,
        [string]$StartMode,
        [bool]$IsRunning,
        [datetime]$ProcessStartTime,
        [datetime]$LastBootTime
    )
    if (-not $ServiceExists) { return $false }
    if ($StartMode -ne 'Auto') { return $false }
    if (-not $IsRunning) { return $false }
    if ($ProcessStartTime -lt $LastBootTime) { return $false }
    if (($ProcessStartTime - $LastBootTime).TotalMinutes -gt 2) { return $false }
    return $true
}

function Get-ResguardEvents {
    # 事件读取：ProviderName=ResGuard（语言中立取数）；没有记录或读不了都给空数组
    param([datetime]$Since)
    try {
        return @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; ProviderName = 'ResGuard'; StartTime = $Since } -ErrorAction Stop)
    }
    catch {
        return @()
    }
}

function Get-ChildPipeNames {
    # 管道枚举：\\.\pipe\ 根下所有名字（Get-Acl 直开命名管道会独占它，所以这里只列名）
    try {
        return @([System.IO.Directory]::GetFiles('\\.\pipe\') | ForEach-Object { [System.IO.Path]::GetFileName($_) })
    }
    catch {
        return @()
    }
}

function Collect-ServiceEvidence {
    # 证据：sc qc+query、事件、管道、进程；各文件独立成败，返回写成的文件名数组
    param(
        [Parameter(Mandatory)][string]$EvidenceDir,
        [datetime]$Since
    )
    $written = New-Object System.Collections.Generic.List[string]

    $scText = (& sc.exe qc $script:ServiceName 2>&1 | Out-String) + "`n" + (& sc.exe query $script:ServiceName 2>&1 | Out-String)
    Write-EvidenceFile -Path (Join-Path $EvidenceDir 'sc.txt') -Text $scText | Out-Null
    $written.Add('evidence/sc.txt')

    $eventLines = New-Object System.Collections.Generic.List[string]
    foreach ($event in (Get-ResguardEvents -Since $Since)) {
        $insertion = ''
        if ($event.Properties.Count -gt 0 -and $event.Properties[0].Value) { $insertion = [string]$event.Properties[0].Value }
        $eventLines.Add(("[{0}] id={1} level={2}" -f $event.TimeCreated.ToString('yyyy-MM-ddTHH:mm:ss'), $event.Id, $event.LevelDisplayName))
        $eventLines.Add("  message: $($event.Message)")
        $eventLines.Add("  insertion0: $insertion")
    }
    Write-EvidenceFile -Path (Join-Path $EvidenceDir 'events.txt') -Text ($eventLines -join "`n") | Out-Null
    $written.Add('evidence/events.txt')

    $pipeNames = @(Get-ChildPipeNames | Where-Object { $_ -like 'resguard*' })
    Write-EvidenceFile -Path (Join-Path $EvidenceDir 'pipes.txt') -Text ($pipeNames -join "`n") | Out-Null
    $written.Add('evidence/pipes.txt')

    $procLines = @()
    try {
        $procLines = @(Get-Process -Name 'resguard' -ErrorAction SilentlyContinue | ForEach-Object { "pid=$($_.Id) path=$($_.Path)" })
    }
    catch { $procLines = @() }
    Write-EvidenceFile -Path (Join-Path $EvidenceDir 'processes.txt') -Text ($procLines -join "`n") | Out-Null
    $written.Add('evidence/processes.txt')

    return $written.ToArray()
}

function Invoke-C2aInstall {
    # C2a：service install --config <harness 配置> → 退出 0、服务在、binPath/StartMode/账号符合
    param([Parameter(Mandatory)]$Ctx)
    $raw = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('service', 'install', '--config', $Ctx.ConfigPath) -TimeoutSeconds 60
    $measurements = @{
        exit_code = $raw.ExitCode
        stderr = $raw.Stderr.Trim()
    }
    $svc = $null
    $expectation = $null
    if ($raw.ExitCode -eq 0) {
        $svc = Get-ResguardService
        if ($svc) {
            $expectation = Get-ServiceExpectation -PathName $svc.PathName -StartMode $svc.StartMode -StartName $svc.StartName -ExpectedExePath $Ctx.ExePath -ExpectedConfigPath $Ctx.ConfigPath
            $measurements.path_name = $svc.PathName
            $measurements.start_mode = $svc.StartMode
            $measurements.start_name = $svc.StartName
        }
    }
    $status = 'pass'
    $reason = ''
    $detail = ''
    if ($raw.ExitCode -ne 0) {
        $status = 'fail'; $reason = "install 退出码 $($raw.ExitCode)（期望 0）"; $detail = $raw.Stderr.Trim()
    }
    elseif (-not $svc) {
        $status = 'fail'; $reason = 'install 退出 0 但 SCM 里查不到 resguard 服务'
    }
    elseif (-not ($expectation.binary_ok -and $expectation.config_ok -and $expectation.start_mode_ok -and $expectation.account_ok)) {
        $status = 'fail'
        $reason = ('服务注册项不符：binary_ok={0} config_ok={1} start_mode={2} account={3}' -f $expectation.binary_ok, $expectation.config_ok, $expectation.start_mode, $expectation.start_name)
    }
    Add-Result -State $Ctx.State -Id 'C2a' -Title '服务安装：退出 0、Auto、LocalSystem、binPath 带对配置' -SpecRef 'windows-step1 §11 / C2a' -Tier 'ci' -Status $status -Reason $reason -Detail $detail -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-C2bStart {
    # C2b：service start → 服务 Running、进程映像 = 被测 exe
    param([Parameter(Mandatory)]$Ctx)
    $raw = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('service', 'start') -TimeoutSeconds 30
    $status = 'fail'
    $reason = ''
    $measurements = @{ exit_code = $raw.ExitCode }
    if ($raw.ExitCode -ne 0) {
        $reason = "service start 退出码 $($raw.ExitCode)（期望 0）"; $measurements.stderr = $raw.Stderr.Trim()
    }
    else {
        $running = $false
        $svc = $null
        $deadline = (Get-Date).AddSeconds(30)
        while ((Get-Date) -lt $deadline) {
            $svc = Get-ResguardService
            if ($svc -and $svc.State -eq 'Running' -and $svc.ProcessId -gt 0) { $running = $true; break }
            Start-Sleep -Milliseconds 500
        }
        $measurements.state = if ($svc) { $svc.State } else { 'missing' }
        if (-not $running) {
            $reason = "start 后 30 秒服务未到 Running（最后状态 $($measurements.state)）"
        }
        else {
            try {
                $proc = Get-Process -Id $svc.ProcessId -ErrorAction Stop
                $measurements.process_path = $proc.Path
                if ($proc.Path -and ($proc.Path -ieq $Ctx.ExePath)) { $status = 'pass' }
                else { $reason = "服务进程映像不符：$($proc.Path)" }
            }
            catch {
                $reason = "服务进程 pid $($svc.ProcessId) 打不开：$($_.Exception.Message)"
            }
        }
    }
    Add-Result -State $Ctx.State -Id 'C2b' -Title '服务启动：Running 且进程映像是被测 exe' -SpecRef 'windows-step1 §11 / C2b' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-C2cPipeAnswer {
    # C2c：系统管道应答——status --json 拿到 Ok，且 uptime 在涨（证明答话的是活实例）
    param([Parameter(Mandatory)]$Ctx)
    $first = Wait-PipeAnswer -ExePath $Ctx.ExePath -TimeoutSeconds 20
    $measurements = @{ first_ok = $first.Ok }
    $status = 'fail'
    $reason = '20 秒内系统管道没有应答（status --json 不 Ok）'
    if ($first.Ok) {
        $measurements.os = $first.Status.platform.os
        $measurements.uptime_ms_1 = $first.Status.uptime_ms
        Start-Sleep -Seconds 2
        $second = Read-StatusJson -ExePath $Ctx.ExePath
        $measurements.uptime_ms_2 = $second.Status.uptime_ms
        if (-not $second.Ok) {
            $reason = '第一次应答后第二次 status 失败（实例不稳定）'
        }
        elseif ($second.Status.uptime_ms -le $first.Status.uptime_ms) {
            $reason = 'uptime 没有增长：管道答话的不是正在跑的实例'
        }
        else {
            $status = 'pass'; $reason = ''
        }
    }
    Add-Result -State $Ctx.State -Id 'C2c' -Title '系统管道应答且实例存活' -SpecRef 'windows-step1 §11 / C2c' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-C2dEventsExist {
    # C2d：启动至今 Application 日志里 ProviderName=ResGuard 的事件 ≥ 1
    param([Parameter(Mandatory)]$Ctx)
    $events = @(Get-ResguardEvents -Since $Ctx.ReportStart)
    $measurements = @{ event_count = $events.Count }
    $status = 'fail'
    $reason = '启动以来没有读到 ProviderName=ResGuard 的事件（注册或写入失败，证据见 evidence/events.txt）'
    if ($events.Count -ge 1) { $status = 'pass'; $reason = '' }
    Add-Result -State $Ctx.State -Id 'C2d' -Title 'Event Log 里有 ResGuard 事件' -SpecRef 'windows-step1 §11 / C2d' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-C2eEventMessageClean {
    # C2e：D4 裁定——E-145 未裁定前 Event Log 源未注册，判 fail 并注明；裁定后此检查自然转正
    param([Parameter(Mandatory)]$Ctx)
    $events = @(Get-ResguardEvents -Since $Ctx.ReportStart)
    $measurements = @{ event_count = $events.Count }
    $status = 'fail'
    $reason = '没有可检验的事件（依赖 C2d）'
    if ($events.Count -ge 1) {
        $first = $events[0]
        $insertion = ''
        if ($first.Properties.Count -gt 0 -and $first.Properties[0].Value) { $insertion = [string]$first.Properties[0].Value }
        $messageText = ''
        if ($first.Message) { $messageText = [string]$first.Message }
        $measurements.message_head = $messageText.Substring(0, [Math]::Min(160, $messageText.Length))
        $clean = Test-EventMessageClean -Message $messageText -InsertionText $insertion
        if ($clean) { $status = 'pass'; $reason = '' }
        else {
            $reason = '渲染 Message 与插入串不一致：Event Log 源未注册（勘误 E-145，D4 预期失败，裁定注册方案后转正）'
        }
    }
    Add-Result -State $Ctx.State -Id 'C2e' -Title '事件消息语言中立可读（无本地化样板文）' -SpecRef 'windows-step1 §11 / C2e' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Get-ConfigFingerprint {
    # 文件指纹：存在→SHA256；不存在→'missing'
    param([string]$Path)
    if ($Path -and (Test-Path -LiteralPath $Path)) {
        return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    return 'missing'
}

function Get-ConfigText {
    param([string]$Path)
    if (Test-Path -LiteralPath $Path) {
        return [System.IO.File]::ReadAllText($Path)
    }
    return ''
}

function Invoke-C2fHttpWriteBack {
    # C2f：http off → 服务进程配的文件（harness-config.toml）被写回 http_enabled=false，
    # 且用户级/系统级配置字节不动（边界不越界）
    param([Parameter(Mandatory)]$Ctx)
    $userConfig = Join-Path $env:APPDATA 'resguard\config.toml'
    $systemConfig = Join-Path $env:ProgramData 'resguard\config.toml'
    $beforeUser = Get-ConfigFingerprint -Path $userConfig
    $beforeSystem = Get-ConfigFingerprint -Path $systemConfig
    $beforeSelf = Get-ConfigFingerprint -Path $Ctx.ConfigPath

    $raw = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('http', 'off') -TimeoutSeconds 30
    $measurements = @{
        exit_code = $raw.ExitCode
        user_config_before = $beforeUser
        system_config_before = $beforeSystem
        self_config_before = $beforeSelf
    }
    $status = 'fail'
    $reason = ''
    if ($raw.ExitCode -ne 0) {
        $reason = "http off 退出码 $($raw.ExitCode)（期望 0）"; $measurements.stderr = $raw.Stderr.Trim()
    }
    else {
        # 写回可能异步：有界轮询 10 秒
        $changed = $false
        $deadline = (Get-Date).AddSeconds(10)
        while ((Get-Date) -lt $deadline) {
            if ((Get-ConfigFingerprint -Path $Ctx.ConfigPath) -ne $beforeSelf) { $changed = $true; break }
            Start-Sleep -Milliseconds 500
        }
        $afterSelf = Get-ConfigFingerprint -Path $Ctx.ConfigPath
        $measurements.self_config_after = $afterSelf
        if (-not $changed) {
            $reason = 'http off 后 10 秒内服务配置文件没被写回'
        }
        elseif (-not ((Get-ConfigText -Path $Ctx.ConfigPath) -match 'http_enabled\s*=\s*false')) {
            $reason = '写回发生但内容没有 http_enabled = false'
        }
        else {
            $afterUser = Get-ConfigFingerprint -Path $userConfig
            $afterSystem = Get-ConfigFingerprint -Path $systemConfig
            $measurements.user_config_after = $afterUser
            $measurements.system_config_after = $afterSystem
            if ($afterUser -ne $beforeUser) { $reason = "越界写：用户级配置字节变了（$beforeUser → $afterUser）" }
            elseif ($afterSystem -ne $beforeSystem) { $reason = "越界写：系统级配置字节变了（$beforeSystem → $afterSystem）" }
            else { $status = 'pass' }
        }
    }
    Add-Result -State $Ctx.State -Id 'C2f' -Title 'http off 写回服务配置且不越界用户/系统配置' -SpecRef 'windows-step1 §11 / C2f' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-C2iRecovery {
    # C2i：杀掉服务进程 → SC_ACTION_RESTART 把服务拉回（≤30 秒），新 pid ≠ 旧 pid
    param([Parameter(Mandatory)]$Ctx)
    $svc = Get-ResguardService
    $status = 'fail'
    $reason = '服务不在或没在跑（依赖 C2a/C2b）'
    $measurements = @{}
    if ($svc -and $svc.State -eq 'Running' -and $svc.ProcessId -gt 0) {
        $oldPid = [int]$svc.ProcessId
        $measurements.old_pid = $oldPid
        $killOk = $false
        try {
            Stop-Process -Id $oldPid -Force -ErrorAction Stop
            $killOk = $true
        }
        catch {
            $reason = "杀不掉服务进程 ${oldPid}：$($_.Exception.Message)"
            $measurements.kill_error = $_.Exception.Message
        }
        if ($killOk) {
            $reason = ''
            $recovered = $false
            $deadline = (Get-Date).AddSeconds(30)
            while ((Get-Date) -lt $deadline) {
                Start-Sleep -Milliseconds 1000
                $svc = Get-ResguardService
                if ($svc -and $svc.State -eq 'Running' -and $svc.ProcessId -gt 0 -and [int]$svc.ProcessId -ne $oldPid) {
                    $recovered = $true
                    break
                }
            }
            $measurements.new_pid = if ($svc) { $svc.ProcessId } else { $null }
            if ($recovered) { $status = 'pass' } else { $reason = '杀掉服务进程后 30 秒内没有被故障恢复动作拉回' }
        }
    }
    Add-Result -State $Ctx.State -Id 'C2i' -Title '服务进程被杀后故障恢复自动拉回' -SpecRef 'windows-step1 §11 / C2i' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-C2gStop {
    # C2g：service stop → CLI 退出 0（内部至多等 10 秒）、服务 Stopped、系统管道消失
    param([Parameter(Mandatory)]$Ctx)
    $raw = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('service', 'stop') -TimeoutSeconds 40
    $measurements = @{ exit_code = $raw.ExitCode }
    $status = 'fail'
    $reason = ''
    if ($raw.ExitCode -ne 0) {
        $reason = "service stop 退出码 $($raw.ExitCode)（期望 0）"; $measurements.stderr = $raw.Stderr.Trim()
    }
    else {
        $stopped = $false
        $svc = $null
        $deadline = (Get-Date).AddSeconds(25)
        while ((Get-Date) -lt $deadline) {
            $svc = Get-ResguardService
            if (-not $svc -or $svc.State -eq 'Stopped') { $stopped = $true; break }
            Start-Sleep -Milliseconds 500
        }
        $measurements.state = if ($svc) { $svc.State } else { 'missing' }
        if (-not $stopped) { $reason = "stop 后 25 秒服务未停（最后状态 $($measurements.state)）" }
        else {
            $pipeGone = $false
            $deadline = (Get-Date).AddSeconds(15)
            while ((Get-Date) -lt $deadline) {
                $names = @(Get-ChildPipeNames | Where-Object { $_ -ieq 'resguard' })
                if ($names.Count -eq 0) { $pipeGone = $true; break }
                Start-Sleep -Milliseconds 500
            }
            $measurements.pipe_gone = $pipeGone
            if (-not $pipeGone) { $reason = '服务已停但系统管道 15 秒内未消失' }
            else { $status = 'pass' }
        }
    }
    Add-Result -State $Ctx.State -Id 'C2g' -Title '服务停止：CLI 退出 0、Stopped、系统管道消失' -SpecRef 'windows-step1 §11 / C2g' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-C2hUninstall {
    # C2h：service uninstall → CLI 退出 0、服务从 SCM 消失
    param([Parameter(Mandatory)]$Ctx)
    $raw = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('service', 'uninstall') -TimeoutSeconds 30
    $measurements = @{ exit_code = $raw.ExitCode }
    $status = 'fail'
    $reason = ''
    if ($raw.ExitCode -ne 0) {
        $reason = "service uninstall 退出码 $($raw.ExitCode)（期望 0）"; $measurements.stderr = $raw.Stderr.Trim()
    }
    else {
        $gone = $false
        $deadline = (Get-Date).AddSeconds(20)
        while ((Get-Date) -lt $deadline) {
            if (-not (Get-ResguardService)) { $gone = $true; break }
            Start-Sleep -Milliseconds 500
        }
        if (-not $gone) { $reason = 'uninstall 后 20 秒服务仍在 SCM（标记删除未落）' }
        else { $status = 'pass' }
    }
    Add-Result -State $Ctx.State -Id 'C2h' -Title '服务卸载：退出 0 且服务消失' -SpecRef 'windows-step1 §11 / C2h' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-C2Group {
    # 服务组编排（顺序敏感，见文件头注释）。护栏由编排层先跑（Assert-NoExistingService）。
    param([Parameter(Mandatory)]$Ctx)
    Invoke-C2aInstall -Ctx $Ctx
    Invoke-C2bStart -Ctx $Ctx
    Invoke-C2cPipeAnswer -Ctx $Ctx
    Invoke-C2dEventsExist -Ctx $Ctx
    Invoke-C2eEventMessageClean -Ctx $Ctx
    Invoke-C2fHttpWriteBack -Ctx $Ctx
    Invoke-C2iRecovery -Ctx $Ctx
    Invoke-C2gStop -Ctx $Ctx
    Invoke-C2hUninstall -Ctx $Ctx
}

function Invoke-BootConditionsCheck {
    # C2j：开机自启两步法第二步（-BootCheck，规格 §7.3）：只查不装。
    # 需要先手动 install + 重启一次；本函数判定当前环境条件。
    param([Parameter(Mandatory)]$Ctx)
    $svc = Get-ResguardService
    $exists = [bool]$svc
    $startMode = if ($svc) { $svc.StartMode } else { '' }
    $isRunning = $false
    $procStart = $null
    if ($svc -and $svc.State -eq 'Running' -and $svc.ProcessId -gt 0) {
        $isRunning = $true
        try {
            $proc = Get-Process -Id $svc.ProcessId -ErrorAction Stop
            $procStart = $proc.StartTime
        }
        catch { $isRunning = $false }
    }
    $lastBoot = (Get-CimInstance -ClassName Win32_OperatingSystem).LastBootUpTime
    $ok = $false
    if ($exists -and $isRunning -and $procStart) {
        $ok = Test-BootConditions -ServiceExists $exists -StartMode $startMode -IsRunning $isRunning -ProcessStartTime $procStart -LastBootTime $lastBoot
    }
    $measurements = @{
        service_exists = $exists
        start_mode = $startMode
        is_running = $isRunning
        last_boot = (Format-UtcIso8601 -Time $lastBoot)
        process_start = if ($procStart) { Format-UtcIso8601 -Time $procStart } else { $null }
    }
    $status = if ($ok) { 'pass' } else { 'fail' }
    $reason = if ($ok) { '' } else { '开机自启条件不满足（服务在/Auto/运行中/进程启动时间在本次开机后 2 分钟内），见 measurements' }
    Add-Result -State $Ctx.State -Id 'C2j' -Title '开机自启：重启后服务在跑且刚启动' -SpecRef 'windows-step1 §11 / C2j' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-ServiceChecksSelfTests {
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # Get-ServiceExpectation：全对 → 四项全 ok
    $exe = 'C:\work\resguard.exe'
    $cfg = 'C:\work\harness-config.toml'
    $good = Get-ServiceExpectation -PathName ('"{0}" service run --config "{1}"' -f $exe, $cfg) -StartMode 'Auto' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: 全对' ($good.binary_ok -and $good.config_ok -and $good.start_mode_ok -and $good.account_ok)

    $wrongExe = Get-ServiceExpectation -PathName ('"C:\other\resguard.exe" service run --config "{0}"' -f $cfg) -StartMode 'Auto' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: exe 不符' (-not $wrongExe.binary_ok -and $wrongExe.config_ok)

    $wrongCfg = Get-ServiceExpectation -PathName ('"{0}" service run --config "C:\other\cfg.toml"' -f $exe) -StartMode 'Auto' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: 配置不符' ($wrongCfg.binary_ok -and -not $wrongCfg.config_ok)

    $manual = Get-ServiceExpectation -PathName ('"{0}" service run --config "{1}"' -f $exe, $cfg) -StartMode 'Manual' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: Manual 不放行' ($manual.binary_ok -and -not $manual.start_mode_ok)

    $noRun = Get-ServiceExpectation -PathName ('"{0}" daemon --config "{1}"' -f $exe, $cfg) -StartMode 'Auto' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: 没有 service run 不放行' (-not $noRun.binary_ok)

    $localSvc = Get-ServiceExpectation -PathName ('"{0}" service run --config "{1}"' -f $exe, $cfg) -StartMode 'Auto' -StartName 'NT AUTHORITY\LocalService' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: 账号不符' ($localSvc.binary_ok -and -not $localSvc.account_ok)

    # Test-EventMessageClean：一致/不一致/空插入串
    # 「一致判洁」在第六轮 CI 意外判否且静态对不出因（字节逐一对过：两字面量同串、实现就是 trim+比较）——
    # Detail 带运行时事实（函数结果/直接比较/两侧码点序列），失败时打印供定位
    $cleanMsg = '  resguard: 配置加载成功  '
    $cleanIns = 'resguard: 配置加载成功'
    $cleanFn = Test-EventMessageClean -Message $cleanMsg -InsertionText $cleanIns
    & $assert '事件洁检: 一致判洁' $cleanFn ('fn=' + $cleanFn + '; direct_eq=' + ($cleanMsg.Trim() -eq $cleanIns.Trim()) + '; msg_codes=' + (($cleanMsg.Trim().ToCharArray() | ForEach-Object { [int]$_ }) -join ' ') + '; ins_codes=' + (($cleanIns.Trim().ToCharArray() | ForEach-Object { [int]$_ }) -join ' '))
    & $assert '事件洁检: 样板文判不洁' (-not (Test-EventMessageClean -Message 'The description for Event ID 0 from source ResGuard cannot be found.' -InsertionText 'resguard: 配置加载成功'))
    & $assert '事件洁检: 空插入串判不洁' (-not (Test-EventMessageClean -Message 'anything' -InsertionText ''))

    # Test-BootConditions：逐条件拆
    $boot = [datetime]::new(2026, 12, 18, 8, 0, 0)
    $start1 = $boot.AddSeconds(30)
    & $assert '开机条件: 全满足' (Test-BootConditions -ServiceExists $true -StartMode 'Auto' -IsRunning $true -ProcessStartTime $start1 -LastBootTime $boot)
    & $assert '开机条件: 服务不在' (-not (Test-BootConditions -ServiceExists $false -StartMode 'Auto' -IsRunning $true -ProcessStartTime $start1 -LastBootTime $boot))
    & $assert '开机条件: 非 Auto' (-not (Test-BootConditions -ServiceExists $true -StartMode 'Manual' -IsRunning $true -ProcessStartTime $start1 -LastBootTime $boot))
    & $assert '开机条件: 没在跑' (-not (Test-BootConditions -ServiceExists $true -StartMode 'Auto' -IsRunning $false -ProcessStartTime $start1 -LastBootTime $boot))
    $beforeBoot = $boot.AddMinutes(-5)
    & $assert '开机条件: 进程早于开机' (-not (Test-BootConditions -ServiceExists $true -StartMode 'Auto' -IsRunning $true -ProcessStartTime $beforeBoot -LastBootTime $boot))
    $tooLate = $boot.AddMinutes(3)
    & $assert '开机条件: 进程启动晚于开机 2 分钟窗' (-not (Test-BootConditions -ServiceExists $true -StartMode 'Auto' -IsRunning $true -ProcessStartTime $tooLate -LastBootTime $boot))

    return $results
}

Export-ModuleMember -Function @(
    'Get-ServiceExpectation',
    'Test-EventMessageClean',
    'Test-BootConditions',
    'Get-ResguardEvents',
    'Get-ChildPipeNames',
    'Collect-ServiceEvidence',
    'Invoke-C2aInstall',
    'Invoke-C2bStart',
    'Invoke-C2cPipeAnswer',
    'Invoke-C2dEventsExist',
    'Invoke-C2eEventMessageClean',
    'Get-ConfigFingerprint',
    'Get-ConfigText',
    'Invoke-C2fHttpWriteBack',
    'Invoke-C2iRecovery',
    'Invoke-C2gStop',
    'Invoke-C2hUninstall',
    'Invoke-C2Group',
    'Invoke-BootConditionsCheck',
    'Invoke-ServiceChecksSelfTests'
)
