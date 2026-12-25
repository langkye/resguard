# C6/C7 负载维持检查组（windows-step2 §11）：CPU worker 与内存 holder 的端到端行为。
# C6（ci 子集）：C6a 开关拉起/回收 worker；C6b 孤儿清理（强杀 daemon → 子进程随 Job Object 消失）；
#   C6c holder 启停与驻留上报（目标按实测利用率微抬）；C6d worker 优先级 BelowNormal；C6e 状态里的 worker 数与进程实测一致。
# C7（real 专属，ci 上逐项 skip）：C7a 稳态贴目标 10 分钟（主判据）；C7b 计时探针（GetSystemTimeAdjustment
#   的 TimeIncrement + 忙烧对拍）；C7c Sleep(1ms) 精度探针；C7d duty 精度；C7e holder 长稳；C7f 底线触发；
#   C7g 混合架构增益波动观察（探测不到就不判，skip）。
# 自带独立 daemon（独占 RESGUARD_RUNTIME_BASE + 回环端口 + 临时 store 路径），与拓扑 daemon 互不干扰。
# 5.1 坑按既有教训规避：foreach 先物化、成员枚举不用、[ordered] 查键用 Contains、Quote-Argument 拼参数。
Set-StrictMode -Version 2.0

function New-LoadConfig {
    # 纯函数：负载组的 daemon 配置文本。store path 必给临时目录（不碰用户库）；http 恒开（探针走 HTTP）。
    param(
        [double]$TargetCpu = 90.0,
        [int]$MaxWorkers = 1,
        [bool]$ControlEnabled = $false,
        [bool]$MemoryEnabled = $false,
        [double]$MemoryTargetPercent = 2.0,
        [double]$SafetyFloorPercent = 12.0,
        [Parameter(Mandatory)][string]$StorePath,
        [Parameter(Mandatory)][int]$HttpPort
    )
    $controlSwitch = if ($ControlEnabled) { 'true' } else { 'false' }
    $memorySwitch = if ($MemoryEnabled) { 'true' } else { 'false' }
    $storeText = $StorePath.Replace('\', '/')
    return ("[control]`nenabled = {0}`ntarget_cpu = {1}`nmax_workers = {2}`n`n" +
            "[memory]`nenabled = {3}`ntarget_percent = {4}`nsafety_floor_percent = {5}`n`n" +
            "[store]`npath = `"{6}`"`n`n" +
            "[api]`nhttp_enabled = true`nhttp_listen = `"127.0.0.1:{7}`"`n") -f `
        $controlSwitch, $TargetCpu, $MaxWorkers, $memorySwitch, $MemoryTargetPercent, $SafetyFloorPercent, $storeText, $HttpPort
}

function Get-ShareStats {
    # 纯函数：贴目标判据——样本序列跳过前 skipFirst 个后，落在 [target−tol, target+tol] 的占比。
    # 返回 ordered：total（参与判定的样本数）、within、ratio（total=0 时 $null）。
    param([double[]]$Samples, [double]$Target, [double]$Tolerance, [int]$SkipFirst = 0)
    $judged = New-Object System.Collections.Generic.List[double]
    for ($i = $SkipFirst; $i -lt $Samples.Count; $i++) { $judged.Add($Samples[$i]) }
    $within = 0
    foreach ($value in $judged) {
        if ([math]::Abs($value - $Target) -le $Tolerance) { $within++ }
    }
    $ratio = $null
    if ($judged.Count -gt 0) { $ratio = [math]::Round($within / $judged.Count, 4) }
    return [ordered]@{ total = $judged.Count; within = $within; ratio = $ratio }
}

function Get-MemoryProbeTarget {
    # 纯函数：C6c 的内存目标（利用率语义）。controller/memory.rs S1：err = target%·total − mem_used，
    # 目标必须高于实测利用率 holder 才有活干；常数小目标会被基线占用反超（err<0 → holder 恒 0）。
    # used 抬 6pp（死区默认 3pp + 余量 3pp），取整数（避开区域设置的小数点）；超出合法上限
    # （C6 daemon floor=12 + MEMORY_HEADROOM_PERCENT=8 → ≤80）或低于 1 给 $null，调用方如实 skip。
    param([double]$UsedPercent, [int]$Ceiling = 80)
    $target = [int][math]::Ceiling($UsedPercent + 6.0)
    if ($target -gt $Ceiling -or $target -lt 1) { return $null }
    return $target
}

function Get-DutyRatio {
    # 纯函数：duty 精度——worker CPU 秒增量 / 墙钟秒增量 / 命令占空比，≈1 为准。
    # 任一分母 ≤0 返回 $null（不判，如实报）。
    param([double]$CpuDeltaSeconds, [double]$WallDeltaSeconds, [double]$CommandedDuty)
    if ($WallDeltaSeconds -le 0 -or $CommandedDuty -le 0) { return $null }
    return $CpuDeltaSeconds / $WallDeltaSeconds / $CommandedDuty
}

function Test-TimeIncrementFine {
    # 纯函数：GetSystemTimeAdjustment 的 TimeIncrement（100ns 单位）≤ 2ms（20000）视为细粒度。
    param([long]$TimeIncrement)
    return ($TimeIncrement -gt 0 -and $TimeIncrement -le 20000)
}

function Get-FloorProbePlan {
    # 纯函数：C7f 底线触发方案——按 daemon 语义的可用内存百分比算出「必触发」的底线值与合法目标。
    # daemon 判据是 avail% < floor%（严格小于，core.rs controller/memory.rs）：floor = floor(avail)+1 必大于 avail。
    # 校验规则 target + floor + 8（MEMORY_HEADROOM_PERCENT）≤ 100 → target = 100 − floor − 8（恰好在界内）。
    # 方案不可行（机器太闲：avail>91 → floor 抬进界后 target < 1）返回 $null，调用方如实 skip。
    param([double]$AvailablePercent)
    $floor = [math]::Floor($AvailablePercent) + 1.0
    $target = 100.0 - $floor - 8.0
    if ($floor -lt 1.0 -or $floor -gt 99.0 -or $target -lt 1.0 -or $target -gt 99.0) { return $null }
    return [ordered]@{ floor = $floor; target = $target }
}

function Read-LoadStatus {
    # GET /api/status → 解析后的对象；连不上或解析失败给 $null（轮询探针要不抛）。
    param([Parameter(Mandatory)][int]$HttpPort)
    $answer = Invoke-HttpApi -Url ("http://127.0.0.1:{0}/api/status" -f $HttpPort) -TimeoutSec 5
    if (-not $answer.Ok) { return $null }
    try { return ($answer.Body | ConvertFrom-Json) } catch { return $null }
}

function Invoke-JsonPut {
    # PUT + JSON 正文（HttpWebRequest；5.1 的 Invoke-RestMethod 对 PUT+UTF8 无 BOM 的行为不赌）。
    param(
        [Parameter(Mandatory)][string]$Url,
        [Parameter(Mandatory)][string]$Json,
        [int]$TimeoutSec = 10
    )
    try {
        $request = [System.Net.HttpWebRequest]::Create($Url)
        $request.Method = 'PUT'
        $request.ContentType = 'application/json'
        $request.Timeout = $TimeoutSec * 1000
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($Json)
        $stream = $request.GetRequestStream()
        $stream.Write($bytes, 0, $bytes.Length)
        $stream.Dispose()
        $response = $request.GetResponse()
        $reader = New-Object System.IO.StreamReader($response.GetResponseStream(), [System.Text.Encoding]::UTF8)
        $body = $reader.ReadToEnd()
        $reader.Dispose()
        $status = [int]$response.StatusCode
        $response.Close()
        return @{ ok = $true; status = $status; body = $body }
    }
    catch {
        $status = $null
        if ($_.Exception.Response) { try { $status = [int]$_.Exception.Response.StatusCode } catch { } }
        return @{ ok = $false; status = $status; body = $_.Exception.Message }
    }
}

function Wait-LoadCondition {
    # 有界轮询：探针返回真即通过；到时再探一次返回结果。探针内部不许抛（Read-LoadStatus 已保证）。
    param(
        [Parameter(Mandatory)][scriptblock]$Probe,
        [int]$TimeoutSeconds = 20,
        [int]$IntervalMs = 500
    )
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        if (& $Probe) { return $true }
        Start-Sleep -Milliseconds $IntervalMs
    }
    return (& $Probe)
}

function Start-LoadDaemon {
    # 独立 daemon：独占 RESGUARD_RUNTIME_BASE（进程级 env 注入，不动 harness 会话的环境）。
    # stderr/stdout 异步收（低频，防管道满）；返回对象交 Stop-LoadDaemon。
    param(
        [Parameter(Mandatory)][string]$ExePath,
        [Parameter(Mandatory)][string]$ConfigPath,
        [Parameter(Mandatory)][string]$StderrPath,
        [Parameter(Mandatory)][string]$RuntimeBase
    )
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $ExePath
    $psi.Arguments = ('daemon --config "{0}"' -f $ConfigPath)
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    [void]$psi.EnvironmentVariables.Remove('RESGUARD_RUNTIME_BASE')
    [void]$psi.EnvironmentVariables.Add('RESGUARD_RUNTIME_BASE', $RuntimeBase)
    $process = [System.Diagnostics.Process]::Start($psi)
    if (-not $process) { throw 'Start-LoadDaemon：进程没起来' }
    $errTask = $process.StandardError.ReadToEndAsync()
    $outTask = $process.StandardOutput.ReadToEndAsync()
    return [pscustomobject]@{ Process = $process; ErrTask = $errTask; OutTask = $outTask; StderrPath = $StderrPath }
}

function Stop-LoadDaemon {
    # 强杀 + 等退出 + stderr 落证据文件（有内容才写）。幂等、不抛。
    param($Daemon)
    if (-not $Daemon) { return }
    try {
        if (-not $Daemon.Process.HasExited) {
            try { Stop-Process -Id $Daemon.Process.Id -Force -ErrorAction Stop } catch { }
            [void]$Daemon.Process.WaitForExit(5000)
        }
    }
    catch { }
    try {
        $stderr = [string]$Daemon.ErrTask.Result
        if ($stderr -and $Daemon.StderrPath) {
            Write-Utf8NoBomFile -Path $Daemon.StderrPath -Text $stderr
        }
    }
    catch { }
}

function Test-AllPidsGone {
    # 探针：pid 列表里还有活进程吗（Get-Process 找不到才算没了）。
    param([Parameter(Mandatory)][AllowEmptyCollection()][uint32[]]$Pids)
    foreach ($procId in $Pids) {
        try {
            $null = Get-Process -Id $procId -ErrorAction Stop
            return $false
        }
        catch { }
    }
    return $true
}

function Get-LoadWorkerCpuSeconds {
    # worker pid 列表的 TotalProcessorTime 秒和（进程没了按 0 计：由调用方用 pidsChanged 拦截）。
    param([Parameter(Mandatory)][AllowEmptyCollection()]$Pids)
    $total = 0.0
    foreach ($procId in $Pids) {
        try { $total += (Get-Process -Id $procId -ErrorAction Stop).TotalProcessorTime.TotalSeconds } catch { }
    }
    return $total
}

function Get-LoadTitle {
    # 纯函数：C6/C7 标题速查（编排、catch 补记共用，保证 Add-Result 标题与 Get-CheckMeta 一致）。
    param([Parameter(Mandatory)][string]$Id)
    $titles = @{
        'C6a' = '开关拉起/回收 worker（PUT /api/control + worker_pids）'
        'C6b' = '孤儿清理：强杀 daemon 后 worker 随 Job Object 消失'
        'C6c' = 'holder 启停与驻留上报（目标按实测利用率微抬）'
        'C6d' = 'worker 进程优先级 BelowNormal'
        'C6e' = '状态 worker 数与进程实测一致'
        'C7a' = '稳态贴目标 10 分钟（主判据）'
        'C7b' = '计时探针：TimeIncrement + 忙烧对拍'
        'C7c' = 'Sleep(1ms) 精度探针（timer resolution 生效性）'
        'C7d' = 'duty 精度（worker CPU/墙钟/命令占空比）'
        'C7e' = 'holder 长稳（5 分钟驻留漂移）'
        'C7f' = '底线触发（高 floor 配置必触发）'
        'C7g' = '混合架构增益波动观察'
    }
    return $titles[$Id]
}

function Invoke-C6Group {
    # C6 编排：自带 daemon 生命周期；C6a→C6d→C6e→C6c→C6b（C6b 杀 daemon 收尾，孤儿清理是最后一幕）。
    # $RunReal 为真时在 C6b 之前插 C7（real 组要复用活 daemon）。
    param(
        [Parameter(Mandatory)]$Ctx,
        [Parameter(Mandatory)][bool]$RunReal
    )
    $state = $Ctx.State
    $workspace = Join-Path $Ctx.EvidenceDir ('load-ws-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Path $workspace -Force | Out-Null
    Register-CreatedPath -Path $workspace
    $port = Get-FreeLoopbackPort
    $configPath = Join-Path $workspace 'load-config.toml'
    Write-Utf8NoBomFile -Path $configPath -Text (New-LoadConfig -TargetCpu 90.0 -MaxWorkers 1 -StorePath (Join-Path $workspace 'history.db') -HttpPort $port)
    $base = 'resguard-load-' + [guid]::NewGuid().ToString('N').Substring(0, 12)
    $daemon = $null
    try {
        $daemon = Start-LoadDaemon -ExePath $Ctx.ExePath -ConfigPath $configPath -StderrPath (Join-Path $Ctx.EvidenceDir 'load-daemon.stderr.txt') -RuntimeBase $base
        $upStart = Get-Date
        $up = Wait-LoadCondition -TimeoutSeconds 20 -Probe { $null -ne (Read-LoadStatus -HttpPort $port) }
        if (-not $up) {
            foreach ($id in @('C6a', 'C6b', 'C6c', 'C6d', 'C6e')) {
                Add-Result -State $state -Id $id -Title (Get-LoadTitle -Id $id) -SpecRef ("windows-step2 §11 / {0}" -f $id) -Tier 'ci' -Status 'fail' -Reason '负载组 daemon 20 秒内没起来（load-daemon.stderr.txt 有 stderr）'
            }
            return
        }
        $upMs = [int]((Get-Date) - $upStart).TotalMilliseconds

        # ---- C6a：开关拉起/回收 worker ----
        $checkStart = Get-Date
        $status = 'fail'
        $reason = ''
        $spawnMs = $null
        $stopMs = $null
        $putOn = Invoke-JsonPut -Url ("http://127.0.0.1:{0}/api/control" -f $port) -Json '{"enabled":true}'
        if (-not $putOn.ok -or $putOn.status -ne 200) {
            $reason = 'PUT /api/control enabled=true 失败：{0} {1}' -f $putOn.status, $putOn.body
        }
        else {
            $spawned = Wait-LoadCondition -TimeoutSeconds 25 -Probe { @((Read-LoadStatus -HttpPort $port).control.worker_pids).Count -ge 1 }
            if (-not $spawned) {
                $reason = 'enabled=true 后 25 秒内 worker_pids 仍为空'
            }
            else {
                $spawnMs = [int]((Get-Date) - $checkStart).TotalMilliseconds
                $stopStart = Get-Date
                $putOff = Invoke-JsonPut -Url ("http://127.0.0.1:{0}/api/control" -f $port) -Json '{"enabled":false}'
                $released = $putOff.ok -and $putOff.status -eq 200 -and (Wait-LoadCondition -TimeoutSeconds 25 -Probe { @((Read-LoadStatus -HttpPort $port).control.worker_pids).Count -eq 0 })
                if (-not $released) {
                    $reason = 'enabled=false 后 25 秒内 worker 没被回收'
                }
                else {
                    $stopMs = [int]((Get-Date) - $stopStart).TotalMilliseconds
                    $status = 'pass'
                }
            }
        }
        Add-Result -State $state -Id 'C6a' -Title (Get-LoadTitle -Id 'C6a') -SpecRef 'windows-step2 §11 / C6a' -Tier 'ci' -Status $status -Reason $reason -Measurements @{ daemon_up_ms = $upMs; spawn_ms = $spawnMs; release_ms = $stopMs } -Evidence $Ctx.Evidence -StartedAt $checkStart

        # ---- C6d：worker 优先级 BelowNormal（拉起一个存活 worker 供 C6e/C6b 使用）----
        $checkStart = Get-Date
        $status = 'fail'
        $reason = ''
        $priority = ''
        $putOn = Invoke-JsonPut -Url ("http://127.0.0.1:{0}/api/control" -f $port) -Json '{"enabled":true}'
        if (-not $putOn.ok -or $putOn.status -ne 200) {
            $reason = 'PUT enabled=true 失败：{0}' -f $putOn.status
        }
        elseif (-not (Wait-LoadCondition -TimeoutSeconds 25 -Probe { @((Read-LoadStatus -HttpPort $port).control.worker_pids).Count -ge 1 })) {
            $reason = '25 秒内 worker 没拉起来'
        }
        else {
            $pidToCheck = @((Read-LoadStatus -HttpPort $port).control.worker_pids)[0]
            try {
                $priority = [string](Get-Process -Id $pidToCheck -ErrorAction Stop).PriorityClass
                if ($priority -eq 'BelowNormal') { $status = 'pass' } else { $reason = "优先级是 $priority，应为 BelowNormal" }
            }
            catch {
                $reason = "Get-Process -Id $pidToCheck 失败：$($_.Exception.Message)"
            }
        }
        Add-Result -State $state -Id 'C6d' -Title (Get-LoadTitle -Id 'C6d') -SpecRef 'windows-step2 §11 / C6d' -Tier 'ci' -Status $status -Reason $reason -Measurements @{ priority_class = $priority } -Evidence $Ctx.Evidence -StartedAt $checkStart

        # ---- C6e：状态里的 worker 数与进程实测一致 ----
        $checkStart = Get-Date
        $status = 'fail'
        $reason = ''
        $live = 0
        $view = Read-LoadStatus -HttpPort $port
        if (-not $view) {
            $reason = 'status 连不上'
        }
        else {
            $pids = @($view.control.worker_pids)
            foreach ($procId in $pids) {
                try { $null = Get-Process -Id $procId -ErrorAction Stop; $live++ } catch { }
            }
            if ($pids.Count -ge 1 -and $live -eq $pids.Count -and $view.control.workers -eq $pids.Count) {
                $status = 'pass'
            }
            else {
                $reason = 'workers={0}，worker_pids={1} 个，其中实测存活 {2} 个' -f $view.control.workers, $pids.Count, $live
            }
        }
        Add-Result -State $state -Id 'C6e' -Title (Get-LoadTitle -Id 'C6e') -SpecRef 'windows-step2 §11 / C6e' -Tier 'ci' -Status $status -Reason $reason -Measurements @{ workers = $view.control.workers; pid_count = @($view.control.worker_pids).Count; live = $live } -Evidence $Ctx.Evidence -StartedAt $checkStart

        # ---- C6c：holder 启停与驻留上报（目标按实测利用率微抬，利用率语义）----
        $checkStart = Get-Date
        $status = 'fail'
        $reason = ''
        $heldPeak = 0
        $usedPercent = $null
        $memoryTarget = $null
        $view0 = Read-LoadStatus -HttpPort $port
        if ($view0 -and $view0.snapshot -and $view0.snapshot.mem_total -gt 0) {
            $usedPercent = 100.0 * (1.0 - $view0.snapshot.mem_available / $view0.snapshot.mem_total)
            $memoryTarget = Get-MemoryProbeTarget -UsedPercent $usedPercent
        }
        if ($null -eq $usedPercent) {
            $reason = '拿不到 snapshot 的内存读数，无法按利用率定目标'
        }
        elseif ($null -eq $memoryTarget) {
            $status = 'skip'
            $reason = ('基线内存占用太高（used {0:N1}%，微抬后超合法上限 80%：floor12+headroom8）' -f $usedPercent)
        }
        else {
            $putMem = Invoke-JsonPut -Url ("http://127.0.0.1:{0}/api/memory" -f $port) -Json ('{{"enabled":true,"target_percent":{0}}}' -f $memoryTarget)
            if (-not $putMem.ok -or $putMem.status -ne 200) {
                $reason = 'PUT /api/memory 失败：{0} {1}' -f $putMem.status, $putMem.body
            }
            elseif (-not (Wait-LoadCondition -TimeoutSeconds 40 -Probe {
                        $s = Read-LoadStatus -HttpPort $port
                        ($null -ne $s) -and ($null -ne $s.memory.holder_pid) -and ($s.memory.held_bytes -gt 0)
                    })) {
                $reason = 'memory on（target {0}%）后 40 秒内 holder 没上报驻留量' -f $memoryTarget
            }
            else {
                $s = Read-LoadStatus -HttpPort $port
                $heldPeak = $s.memory.held_bytes
                $putMemOff = Invoke-JsonPut -Url ("http://127.0.0.1:{0}/api/memory" -f $port) -Json '{"enabled":false}'
                $released = $putMemOff.ok -and $putMemOff.status -eq 200 -and (Wait-LoadCondition -TimeoutSeconds 20 -Probe {
                        $s = Read-LoadStatus -HttpPort $port
                        ($null -ne $s) -and ($null -eq $s.memory.holder_pid)
                    })
                if (-not $released) {
                    $reason = 'memory off 后 20 秒内 holder 没退'
                }
                else { $status = 'pass' }
            }
        }
        Add-Result -State $state -Id 'C6c' -Title (Get-LoadTitle -Id 'C6c') -SpecRef 'windows-step2 §11 / C6c' -Tier 'ci' -Status $status -Reason $reason -Measurements @{ used_percent = $usedPercent; target_percent = $memoryTarget; held_peak_bytes = $heldPeak } -Evidence $Ctx.Evidence -StartedAt $checkStart

        if ($RunReal) {
            Invoke-C7Group -Ctx $Ctx -Port $port -Workspace $workspace
        }

        # ---- C6b：孤儿清理（收尾一幕：强杀 daemon，worker 随 Job Object 消失）----
        $checkStart = Get-Date
        $status = 'fail'
        $reason = ''
        $view = Read-LoadStatus -HttpPort $port
        if (-not $view) {
            $reason = 'status 连不上（daemon 已不在？）'
        }
        else {
            $pids = @($view.control.worker_pids)
            if ($pids.Count -lt 1) {
                $reason = '杀 daemon 前没有活 worker（前面步骤失败所致）'
            }
            else {
                $daemonPid = $daemon.Process.Id
                $before = ($pids | ForEach-Object { [string]$_ }) -join ','
                try { Stop-Process -Id $daemonPid -Force -ErrorAction Stop } catch { }
                $gone = Wait-LoadCondition -TimeoutSeconds 15 -IntervalMs 300 -Probe { Test-AllPidsGone -Pids ([uint32[]]$pids) }
                if ($gone) { $status = 'pass' } else { $reason = "强杀 daemon 15 秒后 worker 仍在：$before" }
                $evidence = "daemon_pid=$daemonPid`nworkers=$before`nkilled_at=$(Get-Date -Format o)`nall_gone=$gone"
                Write-Utf8NoBomFile -Path (Join-Path $Ctx.EvidenceDir 'load-c6b-orphan.txt') -Text $evidence
                Add-Result -State $state -Id 'C6b' -Title (Get-LoadTitle -Id 'C6b') -SpecRef 'windows-step2 §11 / C6b' -Tier 'ci' -Status $status -Reason $reason -Measurements @{ daemon_pid = $daemonPid; worker_pids = $before } -Evidence @('load-c6b-orphan.txt', 'load-daemon.stderr.txt') -StartedAt $checkStart
                $daemon = $null   # 已杀，finally 别再动
                return
            }
        }
        Add-Result -State $state -Id 'C6b' -Title (Get-LoadTitle -Id 'C6b') -SpecRef 'windows-step2 §11 / C6b' -Tier 'ci' -Status $status -Reason $reason -Evidence $Ctx.Evidence -StartedAt $checkStart
    }
    catch {
        foreach ($id in @('C6a', 'C6b', 'C6c', 'C6d', 'C6e')) {
            $emitted = @($state.Checks | Where-Object { $_.id -eq $id })
            if ($emitted.Count -eq 0) {
                Add-Result -State $state -Id $id -Title (Get-LoadTitle -Id $id) -SpecRef ("windows-step2 §11 / {0}" -f $id) -Tier 'ci' -Status 'fail' -Reason ("负载组异常：{0}" -f $_.Exception.Message)
            }
        }
    }
    finally {
        Stop-LoadDaemon -Daemon $daemon
    }
}

function Invoke-C7Group {
    # C7 编排（real 专属）：复用 C6 的 daemon（target 已是 90 → 先收窄到 30 供贴目标 soak）。
    param(
        [Parameter(Mandatory)]$Ctx,
        [Parameter(Mandatory)][int]$Port,
        [Parameter(Mandatory)][string]$Workspace
    )
    $state = $Ctx.State
    $putTarget = Invoke-JsonPut -Url ("http://127.0.0.1:{0}/api/control" -f $Port) -Json '{"target_cpu":30}'
    if (-not $putTarget.ok -or $putTarget.status -ne 200) {
        foreach ($id in @('C7a', 'C7b', 'C7c', 'C7d', 'C7e', 'C7f', 'C7g')) {
            Add-Result -State $state -Id $id -Title (Get-LoadTitle -Id $id) -SpecRef ("windows-step2 §11 / {0}" -f $id) -Tier 'real' -Status 'skip' -Reason ("收目标到 30 失败（{0}），后续真机检查跳过" -f $putTarget.status)
        }
        return
    }

    # ---- C7b：计时探针（worker 在跑时读 TimeIncrement）----
    $checkStart = Get-Date
    $status = 'fail'
    $reason = ''
    $increment = [long]0
    $busyRatio = $null
    try {
        if (-not (Wait-LoadCondition -TimeoutSeconds 15 -Probe { @((Read-LoadStatus -HttpPort $Port).control.worker_pids).Count -ge 1 })) {
            $reason = '收目标后 15 秒内 worker 没起来，计时探针缺前提'
        }
        else {
            if (-not ('RgTimeProbe' -as [type])) {
                Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class RgTimeProbe {
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GetSystemTimeAdjustment(out long adjustment, out long increment, out bool disabled);
}
"@ -ErrorAction Stop
            }
            $adjustment = [long]0
            $disabled = $false
            $ok = [RgTimeProbe]::GetSystemTimeAdjustment([ref]$adjustment, [ref]$increment, [ref]$disabled)
            if (-not $ok) { $reason = 'GetSystemTimeAdjustment 调用失败' }
            else {
                # 忙烧对拍：已知满烧进程的 CPU/墙钟应 ≈1（计量通道健全性）
                $busy = Start-BusyLoop -Seconds 6
                Start-Sleep -Seconds 1
                $cpu0 = (Get-Process -Id $busy.Id -ErrorAction Stop).TotalProcessorTime.TotalSeconds
                $wallStart = Get-Date
                Start-Sleep -Seconds 4
                $cpu1 = (Get-Process -Id $busy.Id -ErrorAction Stop).TotalProcessorTime.TotalSeconds
                $wall = ((Get-Date) - $wallStart).TotalSeconds
                Stop-BusyLoops -Loops @($busy)
                $busyRatio = Get-DutyRatio -CpuDeltaSeconds ($cpu1 - $cpu0) -WallDeltaSeconds $wall -CommandedDuty 1.0
                if (-not $busyRatio) { $reason = '忙烧对拍分母为零' }
                elseif ($busyRatio -lt 0.8 -or $busyRatio -gt 1.05) { $reason = "忙烧对拍异常（$busyRatio，应≈1）：计量通道不可信" }
                elseif (-not (Test-TimeIncrementFine -TimeIncrement $increment)) {
                    # 不判死：worker 在跑时 TimeIncrement 仍粗，说明 1ms 请求没生效（V1 整改预案的触发条件）
                    $reason = "TimeIncrement=$increment（100ns 单位）> 2ms：计时精度请求未生效（V1 预案触发）"
                }
                else { $status = 'pass' }
            }
        }
    }
    catch {
        $reason = "计时探针异常：$($_.Exception.Message)"
    }
    Add-Result -State $state -Id 'C7b' -Title (Get-LoadTitle -Id 'C7b') -SpecRef 'windows-step2 §11 / C7b' -Tier 'real' -Status $status -Reason $reason -Measurements @{ time_increment_100ns = $increment; busy_ratio = $busyRatio } -Evidence $Ctx.Evidence -StartedAt $checkStart

    # ---- C7c：Sleep(1ms) 精度（worker 在跑时系统节拍应已收窄）----
    $checkStart = Get-Date
    $status = 'fail'
    $reason = ''
    $meanMs = $null
    try {
        $durations = New-Object System.Collections.Generic.List[double]
        for ($i = 0; $i -lt 100; $i++) {
            $durations.Add((Measure-Command { Start-Sleep -Milliseconds 1 }).TotalMilliseconds)
        }
        $sum = 0.0
        foreach ($d in $durations) { $sum += $d }
        $meanMs = [math]::Round($sum / $durations.Count, 3)
        if ($meanMs -le 2.0) { $status = 'pass' } else { $reason = "Sleep(1ms) 平均 ${meanMs}ms > 2ms：系统节拍仍粗（V1 预案触发）" }
    }
    catch {
        $reason = "Sleep 探针异常：$($_.Exception.Message)"
    }
    Add-Result -State $state -Id 'C7c' -Title (Get-LoadTitle -Id 'C7c') -SpecRef 'windows-step2 §11 / C7c' -Tier 'real' -Status $status -Reason $reason -Measurements @{ sleep_1ms_mean_ms = $meanMs } -Evidence $Ctx.Evidence -StartedAt $checkStart

    # ---- C7a：稳态贴目标 10 分钟（主判据）+ C7d duty 精度子窗口（第 200→260 秒）----
    $checkStart = Get-Date
    $cpuSeries = New-Object System.Collections.Generic.List[double]
    $loadWorkerSeries = New-Object System.Collections.Generic.List[double]
    $dutyAnchor = $null
    $elapsed = 0
    while ($elapsed -lt 600) {
        $view = Read-LoadStatus -HttpPort $Port
        if ($view -and $view.snapshot) {
            $cpuSeries.Add([double]$view.snapshot.cpu_total)
            $loadWorkerSeries.Add([double]$view.snapshot.load_worker)
            if ($null -eq $dutyAnchor -and $elapsed -ge 200) {
                $dutyAnchor = [ordered]@{
                    at            = (Get-Date)
                    pids          = @($view.control.worker_pids)
                    cpu           = (Get-LoadWorkerCpuSeconds -Pids @($view.control.worker_pids))
                    dutyPerWorker = [double]$view.control.d
                }
            }
            if ($dutyAnchor -and (-not $dutyAnchor.Contains('end')) -and $elapsed -ge 260) {
                $dutyAnchor.end = [ordered]@{
                    cpu         = (Get-LoadWorkerCpuSeconds -Pids @($view.control.worker_pids))
                    wall        = ((Get-Date) - $dutyAnchor.at).TotalSeconds
                    dutyPerWork = [double]$view.control.d
                    pidsChanged = ((@($view.control.worker_pids) -join ',') -ne (@($dutyAnchor.pids) -join ','))
                }
            }
        }
        Start-Sleep -Seconds 1
        $elapsed = [int]((Get-Date) - $checkStart).TotalSeconds
    }
    # C7a 判定：暖机 120s 后 |cpu_total − 30| ≤ 10（deadband 5 + 共享 runner 噪声余量 5）≥90%
    $stats = Get-ShareStats -Samples $cpuSeries.ToArray() -Target 30.0 -Tolerance 10.0 -SkipFirst 120
    $status = 'fail'
    $reason = ''
    if ($stats.total -lt 300) {
        $reason = "有效样本只有 $($stats.total) 个（需 ≥300）：status 连接断续"
    }
    elseif ($stats.ratio -lt 0.9) {
        $reason = "贴目标占比 $($stats.ratio) < 0.9（±10pp）"
    }
    else { $status = 'pass' }
    Add-Result -State $state -Id 'C7a' -Title (Get-LoadTitle -Id 'C7a') -SpecRef 'windows-step2 §11 / C7a' -Tier 'real' -Status $status -Reason $reason -Measurements @{ samples = $stats.total; within_ratio = $stats.ratio; target_cpu = 30.0 } -Evidence $Ctx.Evidence -StartedAt $checkStart

    # C7d 判定：ΔCpu/Δwall/每 worker 占空比 ∈ [0.75, 1.25]
    $checkStart = Get-Date
    $status = 'fail'
    $reason = ''
    $ratio = $null
    if (-not $dutyAnchor -or (-not $dutyAnchor.Contains('end'))) {
        $reason = 'duty 子窗口没采到两端（样本断续）'
    }
    elseif ($dutyAnchor.end.pidsChanged) {
        $reason = '子窗口内 worker 集合变过（增减或重启），duty 精度不判'
        $status = 'skip'
    }
    else {
        $cpuDelta = $dutyAnchor.end.cpu - $dutyAnchor.cpu
        $workers = @($dutyAnchor.pids).Count
        if ($workers -lt 1) {
            $reason = '子窗口内没有 worker'
        }
        else {
            $ratio = Get-DutyRatio -CpuDeltaSeconds $cpuDelta -WallDeltaSeconds $dutyAnchor.end.wall -CommandedDuty ($dutyAnchor.end.dutyPerWork / $workers)
            if (-not $ratio) { $reason = 'duty 分母为零' }
            elseif ($ratio -ge 0.75 -and $ratio -le 1.25) { $status = 'pass' }
            else { $reason = "duty 精度 $ratio 超出 [0.75, 1.25]（记账粒度或调度干扰）" }
        }
    }
    Add-Result -State $state -Id 'C7d' -Title (Get-LoadTitle -Id 'C7d') -SpecRef 'windows-step2 §11 / C7d' -Tier 'real' -Status $status -Reason $reason -Measurements @{ duty_ratio = $ratio } -Evidence $Ctx.Evidence -StartedAt $checkStart

    # C7g：混合架构增益波动观察（探测不到就不判）——复用 soak 的 load_worker 序列，信息项不设硬界
    $checkStart = Get-Date
    $status = 'skip'
    $reason = 'CPU 名字看不出混合架构（P/E 核），增益观察不判'
    $cpuName = ''
    $emitted = $false
    $measurements = @{ cpu_name = '' }
    try {
        $cpuName = [string](Get-CimInstance -ClassName Win32_Processor -ErrorAction Stop | Select-Object -First 1 -ExpandProperty Name)
        if ($cpuName -match 'Core\(TM\) Ultra|i[579]-1[23][0-9]{2}|1[2-9]th Gen') {
            $loads = $loadWorkerSeries.ToArray()
            if ($loads.Count -ge 300) {
                $stats = Get-ShareStats -Samples $loads -Target 30.0 -Tolerance 10.0 -SkipFirst 120
                $status = 'pass'
                $reason = '混合架构：soak 期间 load_worker 序列已记录（增益波动为信息项，不设硬界）'
                $measurements = @{ cpu_name = $cpuName; samples = $stats.total; within_ratio = $stats.ratio }
                $emitted = $true
            }
            else {
                $reason = '混合架构：soak 样本不足，观察不判'
            }
        }
    }
    catch {
        $reason = "CPU 探测失败：$($_.Exception.Message)"
    }
    if (-not $emitted) {
        $measurements = @{ cpu_name = $cpuName }
    }
    Add-Result -State $state -Id 'C7g' -Title (Get-LoadTitle -Id 'C7g') -SpecRef 'windows-step2 §11 / C7g' -Tier 'real' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStart

    # ---- C7e：holder 长稳（5 分钟驻留漂移 ≤2%）----
    $checkStart = Get-Date
    $status = 'fail'
    $reason = ''
    $first = 0
    $maxHeld = 0
    $putMem = Invoke-JsonPut -Url ("http://127.0.0.1:{0}/api/memory" -f $Port) -Json '{"enabled":true,"target_percent":5}'
    if (-not $putMem.ok -or $putMem.status -ne 200) {
        $reason = 'PUT memory 失败：{0}' -f $putMem.status
    }
    else {
        $reached = Wait-LoadCondition -TimeoutSeconds 60 -IntervalMs 1000 -Probe {
            $s = Read-LoadStatus -HttpPort $Port
            ($null -ne $s) -and ($null -ne $s.memory.holder_pid) -and ($s.memory.held_bytes -ge 1)
        }
        if (-not $reached) {
            $reason = '60 秒内 holder 没到持有状态'
        }
        else {
            $s = Read-LoadStatus -HttpPort $Port
            $first = $s.memory.held_bytes
            $minHeld = $first
            $maxHeld = $first
            $windowStart = Get-Date
            while (((Get-Date) - $windowStart).TotalSeconds -lt 300) {
                Start-Sleep -Seconds 10
                $s = Read-LoadStatus -HttpPort $Port
                if (-not $s) { $reason = '长稳窗口里 status 断连'; break }
                if ($null -eq $s.memory.holder_pid) { $reason = '长稳窗口里 holder 退了'; break }
                if ($s.memory.held_bytes -gt $maxHeld) { $maxHeld = $s.memory.held_bytes }
                if ($s.memory.held_bytes -lt $minHeld) { $minHeld = $s.memory.held_bytes }
            }
            if (-not $reason) {
                # 上下两个方向的漂移都算：升（OS 追认页）与降（工作集被剪）
                $drift = if ($first -gt 0) { [math]::Round([math]::Max(($maxHeld - $first) / $first, ($first - $minHeld) / $first), 4) } else { $null }
                if ($null -ne $drift -and $drift -le 0.02) { $status = 'pass' }
                else { $reason = "驻留漂移 $drift > 2%（first=$first min=$minHeld max=$maxHeld）" }
            }
            $putMemOff = Invoke-JsonPut -Url ("http://127.0.0.1:{0}/api/memory" -f $Port) -Json '{"enabled":false}'
            if (-not ($putMemOff.ok -and $putMemOff.status -eq 200)) { $reason = "memory off 失败：$($putMemOff.status)" }
        }
    }
    Add-Result -State $state -Id 'C7e' -Title (Get-LoadTitle -Id 'C7e') -SpecRef 'windows-step2 §11 / C7e' -Tier 'real' -Status $status -Reason $reason -Measurements @{ first_bytes = $first; max_bytes = $maxHeld } -Evidence $Ctx.Evidence -StartedAt $checkStart

    # ---- C7f：底线触发（第二个 daemon：floor 卡在 daemon 语义的可用内存之下必触发）----
    $checkStart = Get-Date
    $status = 'fail'
    $reason = ''
    $planFloor = $null
    $planTarget = $null
    $daemon2 = $null
    try {
        $view = Read-LoadStatus -HttpPort $Port
        if (-not $view -or -not $view.snapshot -or $view.snapshot.mem_total -le 0) {
            $reason = '主 daemon status 拿不到内存快照（算不了底线方案）'
        }
        else {
            # 用 daemon 自己的 avail 语义（ullAvailPhys，含 standby）取方案，不用 CIM 的 Free 语义（不含 standby，会算出压不进去的底线）
            $availPercent = 100.0 * $view.snapshot.mem_available / $view.snapshot.mem_total
            $plan = Get-FloorProbePlan -AvailablePercent $availPercent
            if (-not $plan) {
                $status = 'skip'
                $reason = "可用内存 $([math]::Round($availPercent, 1))%，底线方案抬不进合法区间（avail>91 才会这样），不判"
            }
            else {
                $planFloor = $plan.floor
                $planTarget = $plan.target
                $ws2 = Join-Path $Workspace 'floor-ws'
                New-Item -ItemType Directory -Path $ws2 -Force | Out-Null
                $port2 = Get-FreeLoopbackPort
                $config2 = Join-Path $ws2 'floor-config.toml'
                Write-Utf8NoBomFile -Path $config2 -Text (New-LoadConfig -TargetCpu 30.0 -MaxWorkers 2 -ControlEnabled $false -MemoryEnabled $true -MemoryTargetPercent $planTarget -SafetyFloorPercent $planFloor -StorePath (Join-Path $ws2 'history.db') -HttpPort $port2)
                $base2 = 'resguard-load-' + [guid]::NewGuid().ToString('N').Substring(0, 12)
                $daemon2 = Start-LoadDaemon -ExePath $Ctx.ExePath -ConfigPath $config2 -StderrPath (Join-Path $Ctx.EvidenceDir 'load-floor.stderr.txt') -RuntimeBase $base2
                $tripped = Wait-LoadCondition -TimeoutSeconds 20 -IntervalMs 500 -Probe {
                    $s = Read-LoadStatus -HttpPort $port2
                    ($null -ne $s) -and ($s.memory.phase -eq 'floor-tripped') -and ($s.memory.held_bytes -eq 0)
                }
                if ($tripped) {
                    $status = 'pass'
                }
                else {
                    $s2 = Read-LoadStatus -HttpPort $port2
                    $phase = if ($s2) { $s2.memory.phase } else { '<no status>' }
                    $reason = "20 秒内没进 floor-tripped（实际 phase=$phase，floor=$planFloor，目标=$planTarget）"
                }
            }
        }
    }
    catch {
        $reason = "底线触发异常：$($_.Exception.Message)"
    }
    finally {
        Stop-LoadDaemon -Daemon $daemon2
    }
    Add-Result -State $state -Id 'C7f' -Title (Get-LoadTitle -Id 'C7f') -SpecRef 'windows-step2 §11 / C7f' -Tier 'real' -Status $status -Reason $reason -Measurements @{ floor = $planFloor; target = $planTarget } -Evidence @('load-floor.stderr.txt') -StartedAt $checkStart
}

function Invoke-LoadChecksGroup {
    # verify.ps1 编排入口：ci 只跑 C6；real 再加 C7（内部复用同一 daemon）。
    param(
        [Parameter(Mandatory)]$Ctx,
        [Parameter(Mandatory)][bool]$RunReal
    )
    Invoke-C6Group -Ctx $Ctx -RunReal $RunReal
}

function Invoke-LoadChecksSelfTests {
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # New-LoadConfig：键齐全、store 路径正斜杠、http 带端口、双开关可开
    $cfg = New-LoadConfig -TargetCpu 90.0 -MaxWorkers 1 -StorePath 'C:\tmp\history.db' -HttpPort 21437
    & $assert '负载配置: control.enabled=false 显式' ($cfg.Contains("[control]`nenabled = false"))
    & $assert '负载配置: target_cpu 在位' ($cfg.Contains('target_cpu = 90'))
    & $assert '负载配置: max_workers 在位' ($cfg.Contains('max_workers = 1'))
    & $assert '负载配置: memory 段显式 false' ($cfg.Contains("[memory]`nenabled = false"))
    & $assert '负载配置: store 路径正斜杠' ($cfg.Contains('path = "C:/tmp/history.db"'))
    & $assert '负载配置: http 端口在位' ($cfg.Contains('http_listen = "127.0.0.1:21437"'))
    $cfgOn = New-LoadConfig -TargetCpu 30.0 -MaxWorkers 2 -ControlEnabled $true -MemoryEnabled $true -MemoryTargetPercent 5.0 -SafetyFloorPercent 40.0 -StorePath '/tmp/h.db' -HttpPort 1
    & $assert '负载配置: 双开关能开' (([regex]::Matches($cfgOn, '(?m)^enabled = true$')).Count -eq 2)

    # Get-ShareStats：占比与 skipFirst
    $stats = Get-ShareStats -Samples @(28.0, 29.0, 40.0, 31.0) -Target 30.0 -Tolerance 5.0
    & $assert '贴目标: 3/4' ($stats.total -eq 4 -and $stats.within -eq 3 -and $stats.ratio -eq 0.75)
    # 首样本 40 是离群值（带外）：SkipFirst 1 跳过后剩 28/31 全在带内
    $stats = Get-ShareStats -Samples @(40.0, 28.0, 31.0) -Target 30.0 -Tolerance 5.0 -SkipFirst 1
    & $assert '贴目标: skip 首样本后 2/2' ($stats.total -eq 2 -and $stats.within -eq 2 -and $stats.ratio -eq 1.0)
    $stats = Get-ShareStats -Samples @() -Target 30.0 -Tolerance 5.0
    & $assert '贴目标: 空序列 ratio=null' ($stats.total -eq 0 -and $null -eq $stats.ratio)

    # Get-MemoryProbeTarget：利用率语义目标——used 抬 6pp 取整；超上限或低于 1 给 null
    & $assert '内存目标: used 52.3 → 59' ((Get-MemoryProbeTarget -UsedPercent 52.3) -eq 59)
    & $assert '内存目标: used 10 → 16' ((Get-MemoryProbeTarget -UsedPercent 10.0) -eq 16)
    & $assert '内存目标: used 74.9 超上限给 null' ($null -eq (Get-MemoryProbeTarget -UsedPercent 74.9))
    & $assert '内存目标: 自定上限生效' ((Get-MemoryProbeTarget -UsedPercent 30.0 -Ceiling 40) -eq 36)

    # Get-DutyRatio：25s CPU / 100s 墙钟 / 0.25 命令 → 1.0；分母为零给 null
    & $assert 'duty: 恰好 1.0' ((Get-DutyRatio -CpuDeltaSeconds 25.0 -WallDeltaSeconds 100.0 -CommandedDuty 0.25) -eq 1.0)
    & $assert 'duty: 超烧给大值' ((Get-DutyRatio -CpuDeltaSeconds 50.0 -WallDeltaSeconds 100.0 -CommandedDuty 0.25) -eq 2.0)
    & $assert 'duty: 墙钟零给 null' ($null -eq (Get-DutyRatio -CpuDeltaSeconds 1.0 -WallDeltaSeconds 0.0 -CommandedDuty 0.25))

    # Test-TimeIncrementFine：15.625ms 粗、1ms 细、0 不算细
    & $assert '计时: 156250 粗' (-not (Test-TimeIncrementFine -TimeIncrement 156250))
    & $assert '计时: 10000 细' (Test-TimeIncrementFine -TimeIncrement 10000)
    & $assert '计时: 0 不算细' (-not (Test-TimeIncrementFine -TimeIncrement 0))

    # Get-FloorProbePlan：avail 40.37 → floor 41 target 51（严格大于 avail 必触发）；太闲给 null
    $plan = Get-FloorProbePlan -AvailablePercent 40.37
    & $assert '底线方案: avail 40.37 → floor 41 target 51' ($plan.floor -eq 41.0 -and $plan.target -eq 51.0)
    $plan = Get-FloorProbePlan -AvailablePercent 40.0
    & $assert '底线方案: 整数 avail 也严格小于 floor' ($plan.floor -eq 41.0 -and $plan.target -eq 51.0)
    & $assert '底线方案: 太闲（avail 91.5）给 null' ($null -eq (Get-FloorProbePlan -AvailablePercent 91.5))

    # Test-AllPidsGone：不存在的 pid 判真，当前进程 pid 判假
    & $assert 'pid 探针: 不存在的 pid 判真' (Test-AllPidsGone -Pids @(4294967294, 4294967293))
    & $assert 'pid 探针: 自己活着判假' (-not (Test-AllPidsGone -Pids @([uint32]$PID)))

    return $results
}

Export-ModuleMember -Function @(
    'New-LoadConfig',
    'Get-ShareStats',
    'Get-MemoryProbeTarget',
    'Get-DutyRatio',
    'Test-TimeIncrementFine',
    'Get-FloorProbePlan',
    'Read-LoadStatus',
    'Invoke-JsonPut',
    'Wait-LoadCondition',
    'Start-LoadDaemon',
    'Stop-LoadDaemon',
    'Test-AllPidsGone',
    'Get-LoadWorkerCpuSeconds',
    'Get-LoadTitle',
    'Invoke-C6Group',
    'Invoke-C7Group',
    'Invoke-LoadChecksGroup',
    'Invoke-LoadChecksSelfTests'
)
