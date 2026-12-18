# C5 文件与账户环境检查组（规格 §3 C5）：
# C5a 原子写 sharing violation 实况（锁文件→写回失败→overridden/文件不变/事件→解锁→落盘）；
# C5b 服务账户 store 默认路径（产品契约 config_file.rs：LOCALAPPDATA 优先，缺失退 %ProgramData%；
#   LocalSystem 环境实测带 LOCALAPPDATA=systemprofile 的 AppData\Local——systemprofile 主、
#   %ProgramData% 兜底，勘误 E-148）；
# C5c 服务经 %ProgramData% 找系统级配置（仅当系统配置不存在时：标记 37 + 不带 --config 安装）；
# C5d 服务账户环境原始取证（仅 C5b/C5c fail 时跑，不参与判定）。
Set-StrictMode -Version 2.0

function Get-DefaultStoreCandidates {
    # 纯函数：默认 store 候选落点，按产品契约排序（config_file.rs:47-48——LOCALAPPDATA 优先，
    # 缺失退 %ProgramData%）。systemprofile 在前：LocalSystem 的环境实测带 LOCALAPPDATA（E-148）。
    param([string]$SystemRoot, [string]$ProgramDataDir)
    $candidates = @()
    if ($SystemRoot) { $candidates += ,@('systemprofile_localappdata', (Join-Path $SystemRoot 'System32\config\systemprofile\AppData\Local\resguard\history.db')) }
    if ($ProgramDataDir) { $candidates += ,@('programdata', (Join-Path $ProgramDataDir 'resguard\history.db')) }
    return $candidates
}

function Test-ConfigHasHttpEnabled {
    # 纯函数：配置文本里 http_enabled 的当前值（$true/$false/$null 找不到）
    param([string]$Text)
    if ($Text -match 'http_enabled\s*=\s*true') { return $true }
    if ($Text -match 'http_enabled\s*=\s*false') { return $false }
    return $null
}

function Get-StoreDegradedFromStatus {
    param($Status)
    if ($Status -and $Status.PSObject.Properties['store_degraded']) { return [bool]$Status.store_degraded }
    return $null
}

function Wait-HttpEnabled {
    # 有界等待配置文件里的 http_enabled 落成期望值
    param(
        [Parameter(Mandatory)][string]$ConfigPath,
        [bool]$Want,
        [int]$Seconds
    )
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        $text = ''
        if (Test-Path -LiteralPath $ConfigPath) { $text = [System.IO.File]::ReadAllText($ConfigPath) }
        $value = Test-ConfigHasHttpEnabled -Text $text
        if ($null -ne $value -and $value -eq $Want) { return $true }
        Start-Sleep -Milliseconds 500
    }
    return $false
}

function Invoke-C5aWriteBackLock {
    # C5a：占住配置文件（FileShare.Read）→ http off → 不悬挂、退出 0、内存生效（http.enabled=false
    # + overridden=true）、文件字节不变；释放 → http on → 落盘 http_enabled=true、overridden 清、
    # 监听恢复 → /api/events 有 error 事件（文案含「写回配置文件失败」）。全程 ≤30 秒不悬挂。
    # 事件查询必须在监听恢复之后：锁相里 http off 已把监听停了，那时查 /api/events 必然连不上
    #（第八轮 CI 抓到：events_has_write_error 恒假，事件其实已经写进 store）。
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $measurements = @{}
    $status = 'fail'
    $reason = ''
    $evidence = @($Ctx.Evidence)
    $base = "http://127.0.0.1:$($Ctx.HttpPort)"
    $fileStream = $null
    try {
        # 基线：先 http on，把状态拨到「文件与内存一致、开着」
        $on1 = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('http', 'on') -TimeoutSeconds 30
        $measurements.initial_on_exit_code = $on1.ExitCode
        if ($on1.TimedOut -or $on1.ExitCode -ne 0) {
            $reason = "基线 http on 失败（退出码 $($on1.ExitCode)）"
            $measurements.initial_on_stderr = $on1.Stderr.Trim()
            Add-Result -State $Ctx.State -Id 'C5a' -Title '原子写 sharing violation 实况' -SpecRef 'windows-step1 §11 / C5a' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $evidence
            return
        }
        $written = Wait-HttpEnabled -ConfigPath $Ctx.ConfigPath -Want $true -Seconds 10
        if (-not $written) {
            $reason = '基线 http on 后 10 秒文件没写回 http_enabled = true'
            Add-Result -State $Ctx.State -Id 'C5a' -Title '原子写 sharing violation 实况' -SpecRef 'windows-step1 §11 / C5a' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $evidence
            return
        }
        $before = Get-ConfigFingerprint -Path $Ctx.ConfigPath

        # 锁文件：独占读，共享只读——daemon 的读写都会撞 sharing violation
        $fileStream = [System.IO.File]::Open($Ctx.ConfigPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)

        $lockedStart = Get-Date
        $off = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('http', 'off') -TimeoutSeconds 30
        $durationMs = [int]((Get-Date) - $lockedStart).TotalMilliseconds
        $measurements.locked_exit_code = $off.ExitCode
        $measurements.locked_duration_ms = $durationMs
        if ($off.TimedOut) {
            $reason = "锁文件时 http off 悬挂超 30 秒（$durationMs ms）：违反「请求不悬挂」"
        }
        elseif ($off.ExitCode -ne 0) {
            $reason = "锁文件时 http off 退出码 $($off.ExitCode)（期望 0：修改应在内存里生效）"
        }
        else {
            $live = Read-StatusJson -ExePath $Ctx.ExePath
            $measurements.locked_http_enabled = $live.Status.http.enabled
            $measurements.locked_http_overridden = $live.Status.http.overridden
            $after = Get-ConfigFingerprint -Path $Ctx.ConfigPath
            $measurements.file_unchanged = ($after -eq $before)
            if (-not $live.Ok) { $reason = '锁文件时 status 拿不到应答' }
            elseif ($live.Status.http.enabled -ne $false) { $reason = '锁文件时修改没有在内存里生效（http.enabled 应为 false）' }
            elseif ($live.Status.http.overridden -ne $true) { $reason = '写回失败但 http.overridden 没置 true' }
            elseif ($after -ne $before) { $reason = '锁着文件居然文件字节变了' }
            else {
                # 释放句柄 → 再写回 → 落盘 + overridden 清
                $fileStream.Dispose()
                $fileStream = $null
                $on2 = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('http', 'on') -TimeoutSeconds 30
                $measurements.unlock_on_exit_code = $on2.ExitCode
                $writtenBack = Wait-HttpEnabled -ConfigPath $Ctx.ConfigPath -Want $true -Seconds 10
                $clean = Read-StatusJson -ExePath $Ctx.ExePath
                $measurements.unlock_written_back = $writtenBack
                $measurements.unlock_overridden = if ($clean.Ok) { $clean.Status.http.overridden } else { $null }
                if ($on2.ExitCode -ne 0) { $reason = "解锁后 http on 退出码 $($on2.ExitCode)（期望 0）" }
                elseif (-not $writtenBack) { $reason = '解锁后 10 秒文件没写回 http_enabled = true' }
                elseif (-not $clean.Ok) { $reason = '解锁后 status 拿不到应答' }
                elseif ($clean.Status.http.overridden -ne $false) { $reason = '落盘后 http.overridden 没清回 false' }
                else {
                    # 等监听恢复（有界），再查事件：写回失败的 error 事件应还在 store 里
                    $listenerUp = $false
                    $listenerDeadline = (Get-Date).AddSeconds(10)
                    while ((Get-Date) -lt $listenerDeadline) {
                        $probe = Invoke-HttpApi -Url "$base/api/status"
                        if ($probe.Ok) { $listenerUp = $true; break }
                        Start-Sleep -Milliseconds 500
                    }
                    $measurements.listener_recovered = $listenerUp
                    $eventsBody = ''
                    if ($listenerUp) {
                        $events = Invoke-HttpApi -Url "$base/api/events"
                        $measurements.events_ok = $events.Ok
                        if ($events.Ok) { $eventsBody = $events.Body }
                        $measurements.events_has_write_error = ($eventsBody -match '写回配置文件失败')
                    }
                    else {
                        $measurements.events_ok = $false
                        $measurements.events_has_write_error = $false
                        $reason = '解锁后 10 秒 HTTP 监听没恢复，/api/events 查不了'
                    }
                    if ($Ctx.EvidenceDir) {
                        Write-EvidenceFile -Path (Join-Path $Ctx.EvidenceDir 'events-c5a.txt') -Text $eventsBody | Out-Null
                        $evidence = @($Ctx.Evidence) + @('evidence/events-c5a.txt')
                    }
                    if ($listenerUp -and -not $measurements.events_has_write_error) { $reason = '/api/events 里没有「写回配置文件失败」error 事件（监听恢复后查询，见 evidence/events-c5a.txt）' }
                    elseif ($listenerUp) { $status = 'pass' }
                }
            }
        }
    }
    catch {
        $reason = "C5a 执行异常：$($_.Exception.Message)"
    }
    finally {
        if ($fileStream) { try { $fileStream.Dispose() } catch { } }
        # 配置目录残留临时文件采证
        if ($Ctx.EvidenceDir) {
            try {
                $configDir = Split-Path -Parent $Ctx.ConfigPath
                $listing = @(Get-ChildItem -LiteralPath $configDir -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
                Write-EvidenceFile -Path (Join-Path $Ctx.EvidenceDir 'config-dir-listing.txt') -Text ($listing -join "`n") | Out-Null
                $evidence = @($evidence) + @('evidence/config-dir-listing.txt')
            }
            catch { }
        }
    }
    Add-Result -State $Ctx.State -Id 'C5a' -Title '原子写 sharing violation 实况' -SpecRef 'windows-step1 §11 / C5a' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $evidence -StartedAt $checkStartedAt
}

function Invoke-C5bServiceStoreDefault {
    # C5b：harness 配置不含 [store] path → 服务实例默认 store 按产品契约落
    # LOCALAPPDATA（LocalSystem=systemprofile）或 %ProgramData%（缺失兜底），且 store_degraded==false。
    # 任一候选出现即过（E-148：原「只认 %ProgramData%」的期望错了——CI 实测 LocalSystem 带 LOCALAPPDATA）。
    # fail 时记全部候选的存在性。
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $candidates = @(Get-DefaultStoreCandidates -SystemRoot $env:SystemRoot -ProgramDataDir $env:ProgramData)
    $status = 'fail'
    $reason = ''
    $measurements = @{ existed_before_run = $Ctx.StoreExistedBefore }
    $matchedPath = $null
    if ($candidates.Count -eq 0) {
        $measurements.store_path = $null
        $reason = 'SystemRoot 与 ProgramData 都没设：默认 store 没有地方落（规格 §6：不猜路径）'
    }
    else {
        foreach ($candidate in $candidates) { $measurements["store_path_$($candidate[0])"] = $candidate[1] }
        $degraded = $null
        $deadline = (Get-Date).AddSeconds(15)
        while ((Get-Date) -lt $deadline) {
            foreach ($candidate in $candidates) {
                if (Test-Path -LiteralPath $candidate[1]) { $matchedPath = $candidate[1]; $measurements.store_matched = $candidate[0]; break }
            }
            if ($matchedPath) { break }
            Start-Sleep -Milliseconds 1000
        }
        $measurements.store_exists = [bool]$matchedPath
        $live = Read-StatusJson -ExePath $Ctx.ExePath
        $degraded = Get-StoreDegradedFromStatus -Status $live.Status
        $measurements.store_degraded = $degraded
        if (-not $matchedPath) {
            foreach ($candidate in $candidates) {
                $measurements["exists_$($candidate[0])"] = (Test-Path -LiteralPath $candidate[1])
            }
            $reason = "服务跑起来了但默认 store 没出现（候选：$(($candidates | ForEach-Object { $_[1] }) -join ' | ')）"
        }
        elseif ($degraded -ne $false) { $reason = "store_degraded 是 $degraded，期望 false" }
        else { $status = 'pass' }
    }
    if ((-not $Ctx.StoreExistedBefore) -and $matchedPath) {
        # 本次运行前不存在：收尾清掉（登记）
        Register-CreatedPath -Path "$matchedPath-wal"
        Register-CreatedPath -Path "$matchedPath-shm"
        Register-CreatedPath -Path $matchedPath
    }
    Add-Result -State $Ctx.State -Id 'C5b' -Title '服务账户 store 默认路径' -SpecRef 'windows-step1 §11 / C5b' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C5cSystemConfigMarker {
    # C5c：仅当 %ProgramData%\resguard\config.toml 不存在时——放标记配置（target_cpu=37）+ 不带
    # --config 安装 → service start → status 报 37（证明安装预检的 ProgramData 解析与默认路径契约）。
    # 已存在 → skip（不改用户的真实配置、也不拿它跑）。结束删标记文件并还原服务状态。
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $systemConfig = Join-Path $env:ProgramData 'resguard\config.toml'
    $measurements = @{ system_config = $systemConfig }
    if (-not $env:ProgramData) {
        Add-Result -State $Ctx.State -Id 'C5c' -Title '服务经 %ProgramData% 找系统级配置' -SpecRef 'windows-step1 §11 / C5c' -Tier 'ci' -Status 'skip' -Reason '%ProgramData% 没设' -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
        return
    }
    if (Test-Path -LiteralPath $systemConfig) {
        Add-Result -State $Ctx.State -Id 'C5c' -Title '服务经 %ProgramData% 找系统级配置' -SpecRef 'windows-step1 §11 / C5c' -Tier 'ci' -Status 'skip' -Reason '系统级配置已存在：不改用户的真实配置、也不拿它跑' -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
        return
    }
    $status = 'fail'
    $reason = ''
    try {
        New-Item -ItemType Directory -Path (Split-Path -Parent $systemConfig) -Force | Out-Null
        Write-Utf8NoBomFile -Path $systemConfig -Text (New-MarkerConfig -TargetCpu 37)
        Register-CreatedPath -Path $systemConfig
        $measurements.marker_written = $true

        $install = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('service', 'install') -TimeoutSeconds 60
        $measurements.install_exit_code = $install.ExitCode
        if ($install.TimedOut -or $install.ExitCode -ne 0) {
            $reason = "不带 --config 的 service install 退出码 $($install.ExitCode)（期望 0）"
            $measurements.install_stderr = $install.Stderr.Trim()
        }
        else {
            $start = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('service', 'start') -TimeoutSeconds 30
            $measurements.start_exit_code = $start.ExitCode
            $running = $false
            $deadline = (Get-Date).AddSeconds(30)
            while ((Get-Date) -lt $deadline) {
                $svc = Get-ResguardService
                if ($svc -and $svc.State -eq 'Running') { $running = $true; break }
                Start-Sleep -Milliseconds 500
            }
            if (-not $running) {
                $reason = 'C5c 服务 30 秒内没到 Running'
            }
            else {
                $answer = Wait-PipeAnswer -ExePath $Ctx.ExePath -TimeoutSeconds 20
                $measurements.status_ok = $answer.Ok
                $measurements.target_cpu = if ($answer.Ok) { $answer.Status.control.target_cpu } else { $null }
                if (-not $answer.Ok) { $reason = 'C5c 服务起来但 status 拿不到应答（20 秒）' }
                elseif ($answer.Status.control.target_cpu -ne 37) {
                    $reason = "status 的 target_cpu 是 $($answer.Status.control.target_cpu)，期望 37（ProgramData 解析没生效）"
                }
                else { $status = 'pass' }
            }
        }
    }
    catch {
        $reason = "C5c 执行异常：$($_.Exception.Message)"
    }
    finally {
        # 无论成败：把这台机器还原成没有 C5c 服务与标记配置的样子
        try {
            $svc = Get-ResguardService
            if ($svc) {
                [void](Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('service', 'stop') -TimeoutSeconds 40)
                [void](Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('service', 'uninstall') -TimeoutSeconds 30)
                $deadline = (Get-Date).AddSeconds(20)
                while ((Get-Date) -lt $deadline) {
                    if (-not (Get-ResguardService)) { break }
                    Start-Sleep -Milliseconds 500
                }
            }
        }
        catch { }
        try {
            if (Test-Path -LiteralPath $systemConfig) { Remove-Item -LiteralPath $systemConfig -Force -ErrorAction SilentlyContinue }
        }
        catch { }
    }
    Add-Result -State $Ctx.State -Id 'C5c' -Title '服务经 %ProgramData% 找系统级配置' -SpecRef 'windows-step1 §11 / C5c' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Hide-SecretEnvLines {
    # 纯函数：`cmd /c set` 输出逐行脱敏（条目 20 第 3 项——CI run 50277301547 泄露 PGPASSWORD=root 的教训）。
    # 方案＝键名 denylist（TOKEN/SECRET/PASSWORD/PASSWD/PWD/KEY/CREDENTIAL/AUTH，大小写不敏感）：
    # 命中行只留 `键=[已脱敏]`（键名保留以便诊断），其余行原样；首行插策略说明。
    # 不做值形态兜底：值形态误报率高，且 C5d 的目的是看环境上下文，宁多留一行明键不带明值。
    param([AllowEmptyString()][string]$Text)
    $secretWords = @('TOKEN', 'SECRET', 'PASSWORD', 'PASSWD', 'PWD', 'KEY', 'CREDENTIAL', 'AUTH')
    $header = '# 环境变量已按键名 denylist 脱敏（TOKEN/SECRET/PASSWORD/PASSWD/PWD/KEY/CREDENTIAL/AUTH，大小写不敏感）：命中行的值替换为 [已脱敏]，键名保留以便诊断；其余行原样。'
    $lines = @()
    if ($Text) { $lines = @($Text -split "`r?`n") }
    $kept = @(foreach ($line in $lines) {
            $eq = $line.IndexOf('=')
            if ($eq -gt 0) {
                $upper = $line.Substring(0, $eq).ToUpperInvariant()
                $isSecret = $false
                foreach ($word in $secretWords) {
                    if ($upper.Contains($word)) { $isSecret = $true; break }
                }
                if ($isSecret) { $line.Substring(0, $eq) + '=[已脱敏]' } else { $line }
            }
            else { $line }
        })
    return @($header) + $kept
}

function Invoke-C5dSystemEnvEvidence {
    # C5d（仅诊断，不参与判定）：C5b/C5c fail 时——一次性计划任务以 SYSTEM 跑 `cmd /c set`。
    # 原始转储落在证据目录之外（凭证明文不进 evidence/报告 zip，§4.4 精神，条目 20 第 3 项），
    # 键名 denylist 脱敏后才写进 evidence/system-env.txt；原始文件与计划任务跑完即删。
    param([Parameter(Mandatory)]$Ctx)
    $evidencePath = Join-Path $Ctx.EvidenceDir 'system-env.txt'
    $rawFile = Join-Path (Split-Path -Parent $Ctx.EvidenceDir) 'system-env-raw.tmp'
    $taskName = 'resguard-verify-env'
    try {
        & schtasks.exe /create /tn $taskName /tr "cmd /c set > `"$rawFile`"" /sc once /st 23:59 /ru SYSTEM /f | Out-Null
        & schtasks.exe /run /tn $taskName | Out-Null
        $deadline = (Get-Date).AddSeconds(20)
        while ((Get-Date) -lt $deadline) {
            if (Test-Path -LiteralPath $rawFile) { break }
            Start-Sleep -Milliseconds 500
        }
        Start-Sleep -Seconds 2
        $raw = ''
        if (Test-Path -LiteralPath $rawFile) { $raw = [System.IO.File]::ReadAllText($rawFile) }
        $sanitized = @(Hide-SecretEnvLines -Text $raw)
        $bytes = (Write-EvidenceFile -Path $evidencePath -Text (($sanitized -join "`r`n") + "`r`n")).Bytes
        Write-Host ("C5d: SYSTEM 环境取证完成（脱敏后 {0} 字节）" -f $bytes)
    }
    catch {
        Write-Host ("C5d: 取证失败：{0}" -f $_.Exception.Message)
    }
    finally {
        try { & schtasks.exe /delete /tn $taskName /f | Out-Null } catch { }
        try {
            if (Test-Path -LiteralPath $rawFile) { Remove-Item -LiteralPath $rawFile -Force -ErrorAction SilentlyContinue }
        }
        catch { }
    }
}

function Invoke-C5Group {
    # C5 编排：C5a/C5b 需要服务实例活着（跑在 C2i 之前）；C5c 需要服务不在（跑在 C2h 之后）。
    # C5d 仅当 C5b 或 C5c fail。
    param([Parameter(Mandatory)]$Ctx)
    Invoke-C5aWriteBackLock -Ctx $Ctx
    Invoke-C5bServiceStoreDefault -Ctx $Ctx
    Invoke-C5cSystemConfigMarker -Ctx $Ctx
    $bFailed = @($Ctx.State.Checks | Where-Object { $_.id -eq 'C5b' -and $_.status -eq 'fail' }).Count -gt 0
    $cFailed = @($Ctx.State.Checks | Where-Object { $_.id -eq 'C5c' -and $_.status -eq 'fail' }).Count -gt 0
    if ($bFailed -or $cFailed) {
        Invoke-C5dSystemEnvEvidence -Ctx $Ctx
    }
}

function Invoke-FilesChecksSelfTests {
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # Get-DefaultStoreCandidates：契约排序（systemprofile 主、ProgramData 兜底，E-148）、缺根裁剪
    $cands = Get-DefaultStoreCandidates -SystemRoot 'C:\Windows' -ProgramDataDir 'C:\ProgramData'
    & $assert 'store 候选: 两个候选 systemprofile 在前' (@($cands).Count -eq 2 -and @($cands)[0][0] -eq 'systemprofile_localappdata' -and @($cands)[1][0] -eq 'programdata')
    & $assert 'store 候选: systemprofile 路径拼接' (@($cands)[0][1] -eq 'C:\Windows\System32\config\systemprofile\AppData\Local\resguard\history.db')
    & $assert 'store 候选: ProgramData 路径拼接' (@($cands)[1][1] -eq 'C:\ProgramData\resguard\history.db')
    & $assert 'store 候选: 缺 SystemRoot 只剩 ProgramData' (@(Get-DefaultStoreCandidates -SystemRoot '' -ProgramDataDir 'C:\ProgramData').Count -eq 1)
    & $assert 'store 候选: 两个都缺给空' (@(Get-DefaultStoreCandidates -SystemRoot '' -ProgramDataDir '').Count -eq 0)

    # Hide-SecretEnvLines：凭证键名脱敏（条目 20 第 3 项——CI 泄露 PGPASSWORD 的教训）
    $red = @(Hide-SecretEnvLines -Text "PGPASSWORD=root`r`nPGUSER=postgres`r`nPATH=C:\x")
    & $assert 'env 脱敏: PGPASSWORD 值替换键名保留' (@($red) -contains 'PGPASSWORD=[已脱敏]')
    & $assert 'env 脱敏: 普通键原样' (@($red) -contains 'PGUSER=postgres' -and @($red) -contains 'PATH=C:\x')
    & $assert 'env 脱敏: 明文值不残留' (-not ((@($red) -join "`n").Contains('root')))
    $red2 = @(Hide-SecretEnvLines -Text "ApiToken=abc`r`nX=a=b")
    & $assert 'env 脱敏: 大小写不敏感' (@($red2) -contains 'ApiToken=[已脱敏]')
    & $assert 'env 脱敏: 值里的等号不误伤' (@($red2) -contains 'X=a=b')
    # 断言取返回值要先 @() 再 [0]：单元素数组经管线展开成标量字符串，直接 [0] 取到的是首字符
    & $assert 'env 脱敏: 空输入给策略头' (@(Hide-SecretEnvLines -Text '').Count -eq 1 -and @(Hide-SecretEnvLines -Text '')[0] -like '# *')
    & $assert 'env 脱敏: 首行是策略说明' (@(Hide-SecretEnvLines -Text 'PGPASSWORD=root')[0] -like '# *denylist*')

    # Test-ConfigHasHttpEnabled：true/false/找不到
    & $assert 'http_enabled: true 判 true' ((Test-ConfigHasHttpEnabled -Text "http_enabled = true`n") -eq $true)
    & $assert 'http_enabled: false 判 false' ((Test-ConfigHasHttpEnabled -Text "[api]`nhttp_enabled = false") -eq $false)
    & $assert 'http_enabled: 缺键给 null' ($null -eq (Test-ConfigHasHttpEnabled -Text 'enabled = true'))

    # Get-StoreDegradedFromStatus：字段在/不在
    $fake = [pscustomobject]@{ store_degraded = $false }
    & $assert 'store_degraded: false 读出' ((Get-StoreDegradedFromStatus -Status $fake) -eq $false)
    & $assert 'store_degraded: 缺字段给 null' ($null -eq (Get-StoreDegradedFromStatus -Status $null))

    return $results
}

Export-ModuleMember -Function @(
    'Get-DefaultStoreCandidates',
    'Test-ConfigHasHttpEnabled',
    'Get-StoreDegradedFromStatus',
    'Wait-HttpEnabled',
    'Hide-SecretEnvLines',
    'Invoke-C5aWriteBackLock',
    'Invoke-C5bServiceStoreDefault',
    'Invoke-C5cSystemConfigMarker',
    'Invoke-C5dSystemEnvEvidence',
    'Invoke-C5Group',
    'Invoke-FilesChecksSelfTests'
)
