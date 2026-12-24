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
        # windows-service 0.8.1 组装的 binPath 不加引号（第八轮 CI 实测：SCM PathName 是裸路径）。
        # 比对前剥引号，加/不加两种形态都认；带空格路径加不加引号都会坏，是产品侧风险（验证报告另列）
        $unquoted = $PathName.Replace('"', '').ToLowerInvariant()
        $exeLower = ''
        if ($ExpectedExePath) { $exeLower = $ExpectedExePath.ToLowerInvariant() }
        $configLower = ''
        if ($ExpectedConfigPath) { $configLower = $ExpectedConfigPath.ToLowerInvariant() }
        $binaryOk = ($exeLower -and $unquoted.StartsWith($exeLower) -and $unquoted.Contains(' service run '))
        $configOk = ($configLower -and $unquoted.Contains('--config') -and $unquoted.Contains($configLower))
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
    # 事件源未注册时 Message 是本地化样板文，判不洁。
    # 注意：PowerShell 变量名大小写不敏感——局部名不能与参数只差大小写
    # （$message = '' 会覆写参数 $Message，函数恒返回 false；第七轮 CI 的码点诊断抓到）
    param([string]$Message, [string]$InsertionText)
    $trimmedMessage = ''
    if ($Message) { $trimmedMessage = $Message.Trim() }
    $trimmedInsertion = ''
    if ($InsertionText) { $trimmedInsertion = $InsertionText.Trim() }
    if (-not $trimmedInsertion) { return $false }
    if (-not $trimmedMessage) { return $false }
    return ($trimmedMessage -eq $trimmedInsertion)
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

function Filter-ResguardEvents {
    # 纯函数：从事件列表里留 ProviderName=ResGuard 的（缺属性的对象剔除、不炸——严格模式下直取属性会抛）
    param($Events)
    return @($Events | Where-Object { $_.PSObject.Properties['ProviderName'] -and $_.ProviderName -eq 'ResGuard' })
}

function Get-ResguardEvents {
    # 事件读取：窗口内 Application 日志整体读进来后客户端过滤 ProviderName=ResGuard。
    # 不能用 FilterHashtable 的 ProviderName 过滤——Event Log 源未注册时该过滤按注册表
    # 枚举 provider，未注册源不在枚举里，查询恒空（第九轮 CI 实测：事件确实写进去了，主查询读 0）。
    # MaxEvents 2000 只是窗口上限防日志洪泛（CI 窗口约 2 分钟，实际量远小于此）。
    # 读 0 不轻信：服务重启/写回测试的写入洪峰里日志文件会轮转，wevtapi 报 file changed、
    # -ErrorAction Stop 整个抛掉。改 SilentlyContinue 收部分结果，空了再重试两轮
    #（run 50977580461：主查询 0、两毫秒后的诊断查询读到 2、收尾快照读到全量）。
    param([datetime]$Since)
    $recent = @()
    for ($attempt = 1; $attempt -le 3; $attempt++) {
        $recent = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = $Since } -MaxEvents 2000 -ErrorAction SilentlyContinue)
        if ($recent.Count -gt 0) { break }
        Start-Sleep -Seconds 2
    }
    return (Filter-ResguardEvents -Events $recent)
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
    # 证据：sc qc+query、事件、管道、进程；各文件独立成败，返回写成的文件名数组。
    # -Prefix 给文件名加前缀（c2e=服务活着时的窗口快照，final=收尾快照），同名快照互不覆盖
    param(
        [Parameter(Mandatory)][string]$EvidenceDir,
        [datetime]$Since,
        [string]$Prefix = ''
    )
    $written = New-Object System.Collections.Generic.List[string]
    $fileOf = { param($Stem) if ($Prefix) { "$Prefix-$Stem.txt" } else { "$Stem.txt" } }

    $scText = (& sc.exe qc $script:ServiceName 2>&1 | Out-String) + "`n" + (& sc.exe query $script:ServiceName 2>&1 | Out-String)
    $scName = & $fileOf 'sc'
    Write-EvidenceFile -Path (Join-Path $EvidenceDir $scName) -Text $scText | Out-Null
    $written.Add("evidence/$scName")

    $eventLines = New-Object System.Collections.Generic.List[string]
    foreach ($event in (Get-ResguardEvents -Since $Since)) {
        $insertion = ''
        if ($event.Properties.Count -gt 0 -and $event.Properties[0].Value) { $insertion = [string]$event.Properties[0].Value }
        $eventLines.Add(("[{0}] id={1} level={2}" -f $event.TimeCreated.ToString('yyyy-MM-ddTHH:mm:ss'), $event.Id, $event.LevelDisplayName))
        $eventLines.Add("  message: $($event.Message)")
        $eventLines.Add("  insertion0: $insertion")
    }
    $eventsName = & $fileOf 'events'
    Write-EvidenceFile -Path (Join-Path $EvidenceDir $eventsName) -Text ($eventLines -join "`n") | Out-Null
    $written.Add("evidence/$eventsName")

    $pipeNames = @(Get-ChildPipeNames | Where-Object { $_ -like 'resguard*' })
    $pipesName = & $fileOf 'pipes'
    Write-EvidenceFile -Path (Join-Path $EvidenceDir $pipesName) -Text ($pipeNames -join "`n") | Out-Null
    $written.Add("evidence/$pipesName")

    $procLines = @()
    try {
        $procLines = @(Get-Process -Name 'resguard' -ErrorAction SilentlyContinue | ForEach-Object { "pid=$($_.Id) path=$($_.Path)" })
    }
    catch { $procLines = @() }
    $procName = & $fileOf 'processes'
    Write-EvidenceFile -Path (Join-Path $EvidenceDir $procName) -Text ($procLines -join "`n") | Out-Null
    $written.Add("evidence/$procName")

    return $written.ToArray()
}

function Collect-EventDiagnostics {
    # C2d fail 时的三路取证：modern 视图（窗口内任意 provider 前 30 条）、legacy 视图（Get-EventLog 的
    # Source 字段能匹配未注册源）、注册表已注册源键——回答「事件没写出去」还是「查询没读进来」
    param([Parameter(Mandatory)][string]$EvidenceDir, [datetime]$Since)
    $lines = New-Object System.Collections.Generic.List[string]
    $lines.Add('== modern: Application 窗口内事件（任意 provider，前 30） ==')
    try {
        $recent = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = $Since } -MaxEvents 30 -ErrorAction SilentlyContinue)
        if ($recent.Count -eq 0) { $lines.Add('（窗口内没有任何事件）') }
        foreach ($event in $recent) {
            $lines.Add(("[{0}] provider={1} id={2} level={3}" -f $event.TimeCreated.ToString('yyyy-MM-ddTHH:mm:ss'), $event.ProviderName, $event.Id, $event.LevelDisplayName))
        }
    }
    catch { $lines.Add("modern 查询失败：$($_.Exception.Message)") }
    $lines.Add('')
    $lines.Add('== legacy: Get-EventLog Source 含 resguard（大小写不敏感） ==')
    try {
        $legacyAll = @(Get-EventLog -LogName Application -Newest 200 -After $Since -ErrorAction SilentlyContinue)
        $legacyHits = @($legacyAll | Where-Object { $_.Source -match 'resguard' })
        $lines.Add(("窗口内事件总数（最新 200 条里）: {0}；Source 含 resguard: {1}" -f $legacyAll.Count, $legacyHits.Count))
        foreach ($event in $legacyHits) {
            $lines.Add(("[{0}] source={1} index={2}" -f $event.TimeGenerated.ToString('yyyy-MM-ddTHH:mm:ss'), $event.Source, $event.Index))
            $lines.Add("  message: $($event.Message)")
        }
    }
    catch { $lines.Add("legacy 查询失败：$($_.Exception.Message)") }
    $lines.Add('')
    $lines.Add('== registry: Application 日志已注册源（含 resguard 的行） ==')
    try {
        $sourceKeys = @(Get-ChildItem 'HKLM:\SYSTEM\CurrentControlSet\Services\EventLog\Application' -ErrorAction SilentlyContinue | ForEach-Object { $_.PSChildName })
        $lines.Add(("源总数: {0}" -f $sourceKeys.Count))
        $hits = @($sourceKeys | Where-Object { $_ -match 'resguard' })
        if ($hits.Count -gt 0) { $lines.Add(("resguard 相关: {0}" -f ($hits -join ', '))) } else { $lines.Add('resguard 相关: （无——事件源未注册）') }
    }
    catch { $lines.Add("registry 查询失败：$($_.Exception.Message)") }
    Write-EvidenceFile -Path (Join-Path $EvidenceDir 'events-diag.txt') -Text ($lines -join "`n") | Out-Null
    return 'evidence/events-diag.txt'
}

function Invoke-C2aInstall {
    # C2a：service install --config <harness 配置> → 退出 0、服务在、binPath/StartMode/账号符合
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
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
    Add-Result -State $Ctx.State -Id 'C2a' -Title '服务安装：退出 0、Auto、LocalSystem、binPath 带对配置' -SpecRef 'windows-step1 §11 / C2a' -Tier 'ci' -Status $status -Reason $reason -Detail $detail -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C2bStart {
    # C2b：service start → 服务 Running、进程映像 = 被测 exe
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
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
    Add-Result -State $Ctx.State -Id 'C2b' -Title '服务启动：Running 且进程映像是被测 exe' -SpecRef 'windows-step1 §11 / C2b' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C2cPipeAnswer {
    # C2c：系统管道应答——status --json 拿到 Ok，且 uptime 在涨（证明答话的是活实例）
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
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
    Add-Result -State $Ctx.State -Id 'C2c' -Title '系统管道应答且实例存活' -SpecRef 'windows-step1 §11 / C2c' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C2dEventsExist {
    # C2d：启动至今 Application 日志里 ProviderName=ResGuard 的事件 ≥ 1；fail 时落三路事件取证
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $events = @(Get-ResguardEvents -Since $Ctx.ReportStart)
    $measurements = @{ event_count = $events.Count }
    $status = 'fail'
    $reason = '启动以来没有读到 ProviderName=ResGuard 的事件（注册或写入失败，证据见 evidence/events-diag.txt）'
    $evidence = @($Ctx.Evidence)
    if ($events.Count -ge 1) {
        $status = 'pass'
        $reason = ''
    }
    elseif ($Ctx.EvidenceDir) {
        # 三路取证：产品「没写出去」还是 harness「没读进来」，下一轮见分晓
        $diagName = Collect-EventDiagnostics -EvidenceDir $Ctx.EvidenceDir -Since $Ctx.ReportStart
        $evidence = @($Ctx.Evidence) + @($diagName)
    }
    Add-Result -State $Ctx.State -Id 'C2d' -Title 'Event Log 里有 ResGuard 事件' -SpecRef 'windows-step1 §11 / C2d' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $evidence -StartedAt $checkStartedAt
}

function Invoke-C2eEventMessageClean {
    # C2e：服务安装注册事件源后，渲染 Message 应与插入串一致；未注册源的本地化样板文判不洁
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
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
            $reason = '渲染 Message 与插入串不一致（消息渲染异常）'
        }
    }
    Add-Result -State $Ctx.State -Id 'C2e' -Title '事件消息语言中立可读（无本地化样板文）' -SpecRef 'windows-step1 §11 / C2e' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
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
    $checkStartedAt = Get-Date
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
    Add-Result -State $Ctx.State -Id 'C2f' -Title 'http off 写回服务配置且不越界用户/系统配置' -SpecRef 'windows-step1 §11 / C2f' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C2iRecovery {
    # C2i：杀掉服务进程 → SC_ACTION_RESTART 把服务拉回（≤30 秒），新 pid ≠ 旧 pid
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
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
    Add-Result -State $Ctx.State -Id 'C2i' -Title '服务进程被杀后故障恢复自动拉回' -SpecRef 'windows-step1 §11 / C2i' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C2gStop {
    # C2g：service stop → CLI 退出 0（内部至多等 10 秒）、服务 Stopped、系统管道消失。
    # CLI 失败时不只记退出码：再等 15 秒并采状态/管道/TCP 现场——判「停止信号没送达」还是「shutdown 卡住」
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $raw = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('service', 'stop') -TimeoutSeconds 40
    $measurements = @{ exit_code = $raw.ExitCode }
    $status = 'fail'
    $reason = ''
    $evidence = @()
    if ($raw.ExitCode -ne 0) {
        $reason = "service stop 退出码 $($raw.ExitCode)（期望 0）"
        $measurements.stderr = $raw.Stderr.Trim()
        # 停止失败后的现场取证
        $finalState = ''
        $pipeStill = $false
        $deadline = (Get-Date).AddSeconds(15)
        while ((Get-Date) -lt $deadline) {
            $svcNow = Get-ResguardService
            if (-not $svcNow -or $svcNow.State -eq 'Stopped') { break }
            $finalState = $svcNow.State
            $names = @(Get-ChildPipeNames | Where-Object { $_ -ieq 'resguard' })
            $pipeStill = ($names.Count -gt 0)
            Start-Sleep -Milliseconds 1000
        }
        $measurements.state_after_wait = if ($finalState) { $finalState } else { 'Stopped/missing' }
        $measurements.pipe_still_present = $pipeStill
        $diagLines = New-Object System.Collections.Generic.List[string]
        $diagLines.Add(("service stop 退出码: {0}" -f $raw.ExitCode))
        $diagLines.Add(("stderr: {0}" -f $raw.Stderr.Trim()))
        $diagLines.Add(("再等 15 秒后状态: {0}" -f $measurements.state_after_wait))
        $diagLines.Add(("管道仍在: {0}" -f $pipeStill))
        $svcNow = Get-ResguardService
        if ($svcNow -and $svcNow.ProcessId -gt 0) {
            $diagLines.Add(("pid: {0}" -f $svcNow.ProcessId))
            try {
                $tcp = @(Get-NetTCPConnection -OwningProcess $svcNow.ProcessId -ErrorAction SilentlyContinue)
                $diagLines.Add(("TCP 连接数: {0}" -f $tcp.Count))
                foreach ($conn in $tcp) {
                    $diagLines.Add(("  {0}:{1} -> {2}:{3} [{4}]" -f $conn.LocalAddress, $conn.LocalPort, $conn.RemoteAddress, $conn.RemotePort, $conn.State))
                }
            }
            catch { $diagLines.Add(("TCP 查询失败：{0}" -f $_.Exception.Message)) }
        }
        if ($Ctx.EvidenceDir) {
            Write-EvidenceFile -Path (Join-Path $Ctx.EvidenceDir 'c2g-stop-diag.txt') -Text ($diagLines -join "`n") | Out-Null
            $evidence = @('evidence/c2g-stop-diag.txt')
        }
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
    Add-Result -State $Ctx.State -Id 'C2g' -Title '服务停止：CLI 退出 0、Stopped、系统管道消失' -SpecRef 'windows-step1 §11 / C2g' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $evidence -StartedAt $checkStartedAt
}

function Invoke-C2hUninstall {
    # C2h：service uninstall → CLI 退出 0、服务从 SCM 消失
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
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
        # 服务仍在时记下当时状态：Running 说明是停止失败级联（DeleteService 对运行中的服务落不了地）
        $svcLast = Get-ResguardService
        $measurements.state_at_20s = if ($svcLast) { $svcLast.State } else { 'missing' }
        if (-not $gone) { $reason = 'uninstall 后 20 秒服务仍在 SCM（标记删除未落）' }
        else { $status = 'pass' }
    }
    Add-Result -State $Ctx.State -Id 'C2h' -Title '服务卸载：退出 0 且服务消失' -SpecRef 'windows-step1 §11 / C2h' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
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
    $checkStartedAt = Get-Date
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
    Add-Result -State $Ctx.State -Id 'C2j' -Title '开机自启：重启后服务在跑且刚启动' -SpecRef 'windows-step1 §11 / C2j' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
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

    # windows-service 0.8.1 实测不加引号（第八轮 CI：SCM PathName 裸路径）——剥引号比对两种形态都认
    $bare = Get-ServiceExpectation -PathName ('{0} service run --config {1}' -f $exe, $cfg) -StartMode 'Auto' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: 不加引号形态通过' ($bare.binary_ok -and $bare.config_ok)

    $wrongExe = Get-ServiceExpectation -PathName ('"C:\other\resguard.exe" service run --config "{0}"' -f $cfg) -StartMode 'Auto' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: exe 不符' (-not $wrongExe.binary_ok -and $wrongExe.config_ok)

    $wrongCfg = Get-ServiceExpectation -PathName ('"{0}" service run --config "C:\other\cfg.toml"' -f $exe) -StartMode 'Auto' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: 配置不符' ($wrongCfg.binary_ok -and -not $wrongCfg.config_ok)

    $manual = Get-ServiceExpectation -PathName ('"{0}" service run --config "{1}"' -f $exe, $cfg) -StartMode 'Manual' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: Manual 不通过' ($manual.binary_ok -and -not $manual.start_mode_ok)

    $noRun = Get-ServiceExpectation -PathName ('"{0}" daemon --config "{1}"' -f $exe, $cfg) -StartMode 'Auto' -StartName 'LocalSystem' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: 没有 service run 不通过' (-not $noRun.binary_ok)

    $localSvc = Get-ServiceExpectation -PathName ('"{0}" service run --config "{1}"' -f $exe, $cfg) -StartMode 'Auto' -StartName 'NT AUTHORITY\LocalService' -ExpectedExePath $exe -ExpectedConfigPath $cfg
    & $assert '服务期望: 账号不符' ($localSvc.binary_ok -and -not $localSvc.account_ok)

    # Test-EventMessageClean：一致/不一致/空插入串
    # 「一致判洁」曾恒假：局部 $message 覆写参数 $Message（变量名大小写不敏感碰撞）——Detail 留函数结果与直接比较的对照
    $cleanMsg = '  resguard: 配置加载成功  '
    $cleanIns = 'resguard: 配置加载成功'
    $cleanFn = Test-EventMessageClean -Message $cleanMsg -InsertionText $cleanIns
    & $assert '事件洁检: 一致判洁' $cleanFn ('fn=' + $cleanFn + '; direct_eq=' + ($cleanMsg.Trim() -eq $cleanIns.Trim()))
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

    # Filter-ResguardEvents：只留 ProviderName=ResGuard；缺属性对象剔除不炸（严格模式直取属性会抛——第九轮 CI 抓的是查询层，这里锁过滤层）
    $rgEvent = [pscustomobject]@{ ProviderName = 'ResGuard'; Id = 0 }
    $otherEvent = [pscustomobject]@{ ProviderName = 'SomethingElse'; Id = 1 }
    $noPropEvent = [pscustomobject]@{ Id = 2 }
    $filtered = Filter-ResguardEvents -Events @($rgEvent, $otherEvent, $noPropEvent)
    & $assert '事件过滤: 只留 ResGuard' (@($filtered).Count -eq 1 -and @($filtered)[0].Id -eq 0)
    & $assert '事件过滤: 空列表给空' (@(Filter-ResguardEvents -Events @()).Count -eq 0)

    return $results
}

Export-ModuleMember -Function @(
    'Get-ServiceExpectation',
    'Test-EventMessageClean',
    'Test-BootConditions',
    'Get-ResguardEvents',
    'Filter-ResguardEvents',
    'Get-ChildPipeNames',
    'Collect-ServiceEvidence',
    'Collect-EventDiagnostics',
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
