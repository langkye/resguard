# C3 采样对照检查组（规格 §3 C3、§6 方法）：daemon 采样 vs CIM 原始计数器/OS 查询。
# 两相窗口：空闲 ≥6 秒 → busy 负载（n = min(⌈逻辑核/2⌉,16) 个空转进程）≥12 秒。
# 判据（规格 §6）：CPU 总量 |差| ≤ 5 个百分点（pp）；逐核平均绝对差 ≤ 8 pp；
# mem_total ≤1%；mem_available ≤ max(3%, 300 MB)；swap_total ≤1%；swap_used ≤ max(10%, 256 MB)。
# ci 冒烟不含本组（real-tier）：CI 上逐项 skip 并写明原因。
Set-StrictMode -Version 2.0

function Get-CpuBusyPercent {
    # 纯函数：PERF_100NSEC_TIMER_INV 公式——busy = 100 × (1 − ΔPercentProcessorTime / ΔBase)。
    # 计数器回退（Δraw < 0）或 base 不涨返回 $null（不判，如实报）。
    param([double]$RawPrev, [double]$RawCur, [double]$BasePrev, [double]$BaseCur)
    $deltaBase = $BaseCur - $BasePrev
    if ($deltaBase -le 0) { return $null }
    $deltaRaw = $RawCur - $RawPrev
    if ($deltaRaw -lt 0) { return $null }
    $busy = 100.0 * (1.0 - ($deltaRaw / $deltaBase))
    if ($busy -lt 0) { $busy = 0.0 }
    if ($busy -gt 100.0) { $busy = 100.0 }
    return [math]::Round($busy, 2)
}

function Get-CpuBusyPercentNoBase {
    # 纯函数：无 _Base 时的回退公式。Processor 计数是 PERF_100NS 定时器：raw 累计的是空闲时间
    # （100NS 单位），分母用 Timestamp_Sys100NS 的增量（= 该窗口总时长）。
    # busy = 100 × (1 − Δraw / ΔTs)；ΔTs≤0 或 Δraw<0（计数器回退）返回 $null（不判，如实报）。
    # 第九轮 CI 实测：Server 2025 (26100) 的 Win32_PerfRawData_PerfOS_Processor 没有 _Base 属性，
    # 但 Timestamp_Sys100NS 在。
    param([double]$RawPrev, [double]$RawCur, [double]$Ts100nsPrev, [double]$Ts100nsCur)
    $deltaTs = $Ts100nsCur - $Ts100nsPrev
    if ($deltaTs -le 0) { return $null }
    $deltaRaw = $RawCur - $RawPrev
    if ($deltaRaw -lt 0) { return $null }
    $busy = 100.0 * (1.0 - ($deltaRaw / $deltaTs))
    if ($busy -lt 0) { $busy = 0.0 }
    if ($busy -gt 100.0) { $busy = 100.0 }
    return [math]::Round($busy, 2)
}

function Test-WithinPairedTolerance {
    # 纯函数：成对比较判据——实际值落在 [min(低,高)−容差, max(低,高)+容差] 内
    param([double]$Low, [double]$High, [double]$Actual, [double]$AbsTolerance)
    $min = [math]::Min($Low, $High)
    $max = [math]::Max($Low, $High)
    return (($Actual -ge ($min - $AbsTolerance)) -and ($Actual -le ($max + $AbsTolerance)))
}

function Get-BusyLoopCount {
    # 纯函数：负载进程数 n = min(⌈逻辑核/2⌉, 16)
    param([int]$LogicalProcessors)
    if ($LogicalProcessors -le 0) { return 1 }
    $half = [math]::Ceiling($LogicalProcessors / 2.0)
    return [math]::Min($half, 16)
}

function Compute-MeanAbsDiff {
    # 纯函数：两组等长序列的平均绝对差
    param([double[]]$Left, [double[]]$Right)
    if (-not $Left -or -not $Right) { return $null }
    if ($Left.Count -ne $Right.Count) { return $null }
    $sum = 0.0
    for ($i = 0; $i -lt $Left.Count; $i++) {
        $sum += [math]::Abs($Left[$i] - $Right[$i])
    }
    return $sum / $Left.Count
}

function Get-RawCounterSample {
    # CIM 原始计数器：Win32_PerfRawData_PerfOS_Processor（语言中立类名）
    param([string]$Instance = '_Total')
    $all = @(Get-CimInstance -ClassName Win32_PerfRawData_PerfOS_Processor -ErrorAction Stop)
    foreach ($item in $all) {
        if ($item.Name -eq $Instance) { return $item }
    }
    throw "找不到计数器实例 $Instance"
}

function Get-CoreCounterInstances {
    # 逐核实例：名字是纯数字（或 NUMA 形式「0,0」），按逻辑核序号排序
    param($All)
    $cores = @($All | Where-Object { $_.Name -match '^\d+(,\d+)?$' })
    $sorted = @($cores | Sort-Object -Property @{ Expression = {
        if ($_.Name -match '^(\d+),(\d+)$') { [int]$Matches[2] * 100000 + [int]$Matches[1] } else { [int]$_.Name }
    } })
    return $sorted
}

function Get-LogicalProcessorCount {
    return [int]$env:NUMBER_OF_PROCESSORS
}

function Get-DaemonSampleSeries {
    # 窗口期内按 ~1 秒节奏收 daemon 样本（status --json），返回样本数组
    param(
        [Parameter(Mandatory)][string]$ExePath,
        [Parameter(Mandatory)][int]$Seconds
    )
    $samples = New-Object System.Collections.Generic.List[object]
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        $answer = Read-StatusJson -ExePath $ExePath -TimeoutSeconds 10
        if ($answer.Ok) { $samples.Add($answer.Status) }
        Start-Sleep -Milliseconds 1000
    }
    return $samples
}

function Get-CimMeanBusy {
    # 两原始计数器端点 → busy%（$null 穿透）。两路公式：
    # 有 _Base → INV 公式（Get-CpuBusyPercent）；无 _Base → 时间戳分母回退（Get-CpuBusyPercentNoBase，
    # Server 2025 (26100) 实测没有 _Base 但 Timestamp_Sys100NS 在）。连 PercentProcessorTime 或
    # （回退所需的）Timestamp_Sys100NS 都缺时抛错且异常里带现有属性清单。
    param($Prev, $Cur)
    foreach ($endpoint in @(@('Prev', $Prev), @('Cur', $Cur))) {
        if ($null -eq $endpoint[1]) { throw "计数器端点 $($endpoint[0]) 为空（实例没取到？）" }
        if (-not $endpoint[1].PSObject.Properties['PercentProcessorTime']) {
            $present = ($endpoint[1].PSObject.Properties.Name -join ', ')
            throw "计数器对象缺属性 PercentProcessorTime（端点 $($endpoint[0])；现有属性：$present）"
        }
    }
    $hasBase = $true
    foreach ($endpoint in @($Prev, $Cur)) {
        if (-not $endpoint.PSObject.Properties['PercentProcessorTime_Base']) { $hasBase = $false }
    }
    if ($hasBase) {
        return Get-CpuBusyPercent -RawPrev $Prev.PercentProcessorTime -RawCur $Cur.PercentProcessorTime -BasePrev $Prev.PercentProcessorTime_Base -BaseCur $Cur.PercentProcessorTime_Base
    }
    foreach ($endpoint in @(@('Prev', $Prev), @('Cur', $Cur))) {
        if (-not $endpoint[1].PSObject.Properties['Timestamp_Sys100NS']) {
            $present = ($endpoint[1].PSObject.Properties.Name -join ', ')
            throw "计数器对象缺属性 Timestamp_Sys100NS（端点 $($endpoint[0])；现有属性：$present）——无 _Base 也无时间戳分母，busy 算不了"
        }
    }
    return Get-CpuBusyPercentNoBase -RawPrev $Prev.PercentProcessorTime -RawCur $Cur.PercentProcessorTime -Ts100nsPrev $Prev.Timestamp_Sys100NS -Ts100nsCur $Cur.Timestamp_Sys100NS
}

function Invoke-C3Group {
    # C3 编排：先空闲相，再负载相；逐项出 C3a–C3d。real-tier 专属；ci-tier 由编排层直接 skip。
    param([Parameter(Mandatory)]$Ctx)
    $logical = Get-LogicalProcessorCount
    $loopCount = Get-BusyLoopCount -LogicalProcessors $logical
    $idleDaemonMean = $null

    try {
        # ---- 空闲相（≥6 秒）----
        $idleStart = Get-RawCounterSample -Instance '_Total'
        $idleSamples = @(Get-DaemonSampleSeries -ExePath $Ctx.ExePath -Seconds 7)
        $idleEnd = Get-RawCounterSample -Instance '_Total'
        if ($idleSamples.Count -gt 0) {
            $idleDaemonMean = ($idleSamples | ForEach-Object { $_.snapshot.cpu_total } | Measure-Object -Average).Average
        }

        # ---- 负载相（ramp 3 秒 + ≥12 秒）----
        [void](Start-BusyLoops -Count $loopCount -Seconds 40)
        try {
            Start-Sleep -Seconds 3
            $loadStart = Get-RawCounterSample -Instance '_Total'
            $loadCoreStart = @(Get-CoreCounterInstances -All (Get-CimInstance -ClassName Win32_PerfRawData_PerfOS_Processor))
            $loadSamples = @(Get-DaemonSampleSeries -ExePath $Ctx.ExePath -Seconds 14)
            $loadEnd = Get-RawCounterSample -Instance '_Total'
            $loadCoreEnd = @(Get-CoreCounterInstances -All (Get-CimInstance -ClassName Win32_PerfRawData_PerfOS_Processor))
            $totalRefLoad = Get-CimMeanBusy -Prev $loadStart -Cur $loadEnd
            $coreRefsLoad = @()
            for ($i = 0; $i -lt $loadCoreStart.Count; $i++) {
                if ($i -lt $loadCoreEnd.Count) {
                    $coreRefsLoad += ,(Get-CimMeanBusy -Prev $loadCoreStart[$i] -Cur $loadCoreEnd[$i])
                }
            }
            $loadDaemonMean = $null
            if ($loadSamples.Count -gt 0) {
                $loadDaemonMean = ($loadSamples | ForEach-Object { $_.snapshot.cpu_total } | Measure-Object -Average).Average
            }
            Invoke-C3aCpuTotal -Ctx $Ctx -RefBusy $totalRefLoad -DaemonMean $loadDaemonMean -IdleDaemonMean $idleDaemonMean
            Invoke-C3bPerCore -Ctx $Ctx -RefCores $coreRefsLoad -LoadSamples $loadSamples -LogicalProcessors $logical
        }
        finally {
            Stop-BusyLoops
        }
    }
    catch {
        Add-Result -State $Ctx.State -Id 'C3a' -Title 'CPU 总量对照（负载相）' -SpecRef 'windows-step1 §11 / C3a' -Tier 'ci' -Status 'fail' -Reason "采样执行失败：$($_.Exception.Message)" -Evidence $Ctx.Evidence
        Add-Result -State $Ctx.State -Id 'C3b' -Title '逐核负载对照' -SpecRef 'windows-step1 §11 / C3b' -Tier 'ci' -Status 'fail' -Reason '依赖 C3a 的采样流程' -Evidence $Ctx.Evidence
    }

    # ---- 内存/页面文件：独立成对采样，CPU 相失败不连坐（第八轮 CI 抓到的级联）----
    try {
        Invoke-C3cMemory -Ctx $Ctx -ExePath $Ctx.ExePath
    }
    catch {
        Add-Result -State $Ctx.State -Id 'C3c' -Title '内存字段对照' -SpecRef 'windows-step1 §11 / C3c' -Tier 'ci' -Status 'fail' -Reason "采样执行失败：$($_.Exception.Message)" -Evidence $Ctx.Evidence
    }
    try {
        Invoke-C3dPagefile -Ctx $Ctx -ExePath $Ctx.ExePath
    }
    catch {
        Add-Result -State $Ctx.State -Id 'C3d' -Title '页面文件对照' -SpecRef 'windows-step1 §11 / C3d' -Tier 'ci' -Status 'fail' -Reason "采样执行失败：$($_.Exception.Message)" -Evidence $Ctx.Evidence
    }
}

function Invoke-C3aCpuTotal {
    # C3a：负载相 daemon cpu_total 均值 vs 计数器 busy 均值，|差| ≤ 5 pp
    param([Parameter(Mandatory)]$Ctx, $RefBusy, $DaemonMean, $IdleDaemonMean)
    $checkStartedAt = Get-Date
    $measurements = @{
        reference_busy_percent = $RefBusy
        daemon_cpu_total_mean = $DaemonMean
        idle_daemon_cpu_total_mean = $IdleDaemonMean
        tolerance_pp = 5
    }
    $status = 'fail'
    $reason = ''
    if ($null -eq $RefBusy) { $reason = '参考计数器算不出 busy（时钟回退或 base 不涨），不判' }
    elseif ($null -eq $DaemonMean) { $reason = '负载相 daemon 样本为空（管道不应答？）' }
    else {
        $diff = [math]::Abs($DaemonMean - $RefBusy)
        $measurements.abs_diff_pp = [math]::Round($diff, 2)
        if ($diff -le 5.0) { $status = 'pass' } else { $reason = ("绝对差 {0} pp 超 5 pp（daemon 均值 {1} vs 参考 {2}）" -f $measurements.abs_diff_pp, [math]::Round($DaemonMean, 2), $RefBusy) }
    }
    Add-Result -State $Ctx.State -Id 'C3a' -Title 'CPU 总量对照（负载相）' -SpecRef 'windows-step1 §11 / C3a' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C3bPerCore {
    # C3b：逐核 daemon 均值 vs 计数器 busy，平均绝对差 ≤ 8 pp
    param([Parameter(Mandatory)]$Ctx, $RefCores, $LoadSamples, [int]$LogicalProcessors)
    $checkStartedAt = Get-Date
    $coreCount = 0
    $daemonCoreMeans = @()
    if ($LoadSamples.Count -gt 0 -and $LoadSamples[0].snapshot.cpu_cores) {
        $coreCount = @($LoadSamples[0].snapshot.cpu_cores).Count
        for ($i = 0; $i -lt $coreCount; $i++) {
            $values = @($LoadSamples | ForEach-Object { $_.snapshot.cpu_cores[$i] })
            if ($values.Count -gt 0) { $daemonCoreMeans += ,(($values | Measure-Object -Average).Average) }
        }
    }
    $measurements = @{
        logical_processors = $LogicalProcessors
        core_count = $coreCount
        tolerance_pp = 8
    }
    $status = 'fail'
    $reason = ''
    if ($coreCount -eq 0) { $reason = 'daemon 样本没有逐核数据（cpu_cores 空）' }
    elseif ($RefCores.Count -lt $coreCount) { $reason = "参考逐核数 $($RefCores.Count) 少于 daemon 核数 $coreCount（计数器实例缺？）" }
    else {
        $trimmedRefs = @()
        for ($i = 0; $i -lt $coreCount; $i++) { $trimmedRefs += [double]$RefCores[$i] }
        $meanAbsDiff = Compute-MeanAbsDiff -Left $daemonCoreMeans -Right $trimmedRefs
        $measurements.mean_abs_diff_pp = if ($null -ne $meanAbsDiff) { [math]::Round($meanAbsDiff, 2) } else { $null }
        if ($null -eq $meanAbsDiff) { $reason = '平均绝对差算不出（序列不齐）' }
        elseif ($meanAbsDiff -le 8.0) { $status = 'pass' }
        else { $reason = "逐核平均绝对差 $($measurements.mean_abs_diff_pp) pp 超 8 pp" }
    }
    Add-Result -State $Ctx.State -Id 'C3b' -Title '逐核负载对照' -SpecRef 'windows-step1 §11 / C3b' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C3cMemory {
    # C3c：daemon mem_total/mem_available vs Win32_OperatingSystem（KB→字节），成对两轮
    param([Parameter(Mandatory)]$Ctx, [Parameter(Mandatory)][string]$ExePath)
    $checkStartedAt = Get-Date
    $os1 = Get-CimInstance -ClassName Win32_OperatingSystem
    $st1 = Read-StatusJson -ExePath $ExePath
    Start-Sleep -Seconds 2
    $st2 = Read-StatusJson -ExePath $ExePath
    $os2 = Get-CimInstance -ClassName Win32_OperatingSystem

    $status = 'fail'
    $reason = ''
    $measurements = @{}
    if (-not ($st1.Ok -and $st2.Ok)) {
        $reason = 'daemon 状态拿不到（管道不应答）'
    }
    else {
        $refTotalLo = [double]$os1.TotalVisibleMemorySize * 1KB
        $refTotalHi = [double]$os2.TotalVisibleMemorySize * 1KB
        $refAvailLo = [double]$os1.FreePhysicalMemory * 1KB
        $refAvailHi = [double]$os2.FreePhysicalMemory * 1KB
        $daemonTotal = [double]$st2.Status.snapshot.mem_total
        $daemonAvail = [double]$st2.Status.snapshot.mem_available
        $tolTotal = [math]::Max($refTotalLo * 0.01, 1)
        $tolAvail = [math]::Max($refTotalLo * 0.03, 300MB)
        $measurements = @{
            daemon_mem_total = $daemonTotal
            reference_mem_total_low = $refTotalLo
            reference_mem_total_high = $refTotalHi
            daemon_mem_available = $daemonAvail
            reference_mem_available_low = $refAvailLo
            reference_mem_available_high = $refAvailHi
            tolerance_total_bytes = $tolTotal
            tolerance_available_bytes = $tolAvail
        }
        if (-not (Test-WithinPairedTolerance -Low $refTotalLo -High $refTotalHi -Actual $daemonTotal -AbsTolerance $tolTotal)) {
            $reason = 'mem_total 超差（≤1%）'
        }
        elseif (-not (Test-WithinPairedTolerance -Low $refAvailLo -High $refAvailHi -Actual $daemonAvail -AbsTolerance $tolAvail)) {
            $reason = 'mem_available 超差（≤max(3%,300MB)）'
        }
        else { $status = 'pass' }
    }
    Add-Result -State $Ctx.State -Id 'C3c' -Title '内存字段对照' -SpecRef 'windows-step1 §11 / C3c' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C3dPagefile {
    # C3d：daemon swap_total/swap_used vs ΣWin32_PageFileUsage（MB→字节），成对两轮
    param([Parameter(Mandatory)]$Ctx, [Parameter(Mandatory)][string]$ExePath)
    $checkStartedAt = Get-Date
    $pf1 = @(Get-CimInstance -ClassName Win32_PageFileUsage -ErrorAction SilentlyContinue)
    $st1 = Read-StatusJson -ExePath $ExePath
    Start-Sleep -Seconds 2
    $st2 = Read-StatusJson -ExePath $ExePath
    $pf2 = @(Get-CimInstance -ClassName Win32_PageFileUsage -ErrorAction SilentlyContinue)

    $status = 'fail'
    $reason = ''
    $measurements = @{}
    if (-not ($st1.Ok -and $st2.Ok)) {
        $reason = 'daemon 状态拿不到（管道不应答）'
    }
    elseif ($pf1.Count -eq 0 -or $pf2.Count -eq 0) {
        # 没配页面文件的机器：swap_total=0 且 swap_used=0 才算一致
        $daemonTotal = [double]$st2.Status.snapshot.swap_total
        $daemonUsed = [double]$st2.Status.snapshot.swap_used
        $measurements = @{ pagefiles = 0; daemon_swap_total = $daemonTotal; daemon_swap_used = $daemonUsed }
        if ($daemonTotal -eq 0 -and $daemonUsed -eq 0) { $status = 'pass' } else { $reason = '系统没有页面文件但 daemon 报了非零 swap' }
    }
    else {
        $refTotalLo = (($pf1 | ForEach-Object { [double]$_.AllocatedBaseSize }) | Measure-Object -Sum).Sum * 1MB
        $refTotalHi = (($pf2 | ForEach-Object { [double]$_.AllocatedBaseSize }) | Measure-Object -Sum).Sum * 1MB
        $refUsedLo = (($pf1 | ForEach-Object { [double]$_.CurrentUsage }) | Measure-Object -Sum).Sum * 1MB
        $refUsedHi = (($pf2 | ForEach-Object { [double]$_.CurrentUsage }) | Measure-Object -Sum).Sum * 1MB
        $daemonTotal = [double]$st2.Status.snapshot.swap_total
        $daemonUsed = [double]$st2.Status.snapshot.swap_used
        $tolTotal = [math]::Max($refTotalLo * 0.01, 1)
        $tolUsed = [math]::Max($refTotalLo * 0.10, 256MB)
        $measurements = @{
            pagefiles = $pf1.Count
            daemon_swap_total = $daemonTotal
            reference_swap_total_low = $refTotalLo
            reference_swap_total_high = $refTotalHi
            daemon_swap_used = $daemonUsed
            reference_swap_used_low = $refUsedLo
            reference_swap_used_high = $refUsedHi
            tolerance_total_bytes = $tolTotal
            tolerance_used_bytes = $tolUsed
        }
        if (-not (Test-WithinPairedTolerance -Low $refTotalLo -High $refTotalHi -Actual $daemonTotal -AbsTolerance $tolTotal)) {
            $reason = 'swap_total 超差（≤1%）'
        }
        elseif (-not (Test-WithinPairedTolerance -Low $refUsedLo -High $refUsedHi -Actual $daemonUsed -AbsTolerance $tolUsed)) {
            $reason = 'swap_used 超差（≤max(10%,256MB)）'
        }
        else { $status = 'pass' }
    }
    Add-Result -State $Ctx.State -Id 'C3d' -Title '页面文件对照' -SpecRef 'windows-step1 §11 / C3d' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-SamplingChecksSelfTests {
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # Get-CpuBusyPercent：INV 公式（计划样例：Δraw=100 占 Δbase=1000 的 10% → busy 90）
    # 注：raw 是 PercentProcessorTime 的单调累计，busy = 1 − Δraw/Δbase；样例必须 Δraw>0（900→800 是回退，会走 null 分支——第六轮 CI 抓到）
    & $assert 'busy 公式: 计划样例 90%' ((Get-CpuBusyPercent -RawPrev 1000 -RawCur 1100 -BasePrev 1000 -BaseCur 2000) -eq 90.0)
    & $assert 'busy 公式: 满负载 100%' ((Get-CpuBusyPercent -RawPrev 0 -RawCur 0 -BasePrev 1000 -BaseCur 3000) -eq 100.0)
    & $assert 'busy 公式: 零负载 0%' ((Get-CpuBusyPercent -RawPrev 1000 -RawCur 4000 -BasePrev 1000 -BaseCur 4000) -eq 0.0)
    & $assert 'busy 公式: base 不涨返回 null' ($null -eq (Get-CpuBusyPercent -RawPrev 10 -RawCur 5 -BasePrev 100 -BaseCur 100))
    & $assert 'busy 公式: 计数器回退返回 null' ($null -eq (Get-CpuBusyPercent -RawPrev 100 -RawCur 50 -BasePrev 100 -BaseCur 500))
    & $assert 'busy 公式: 负值钳到 0' ((Get-CpuBusyPercent -RawPrev 100 -RawCur 2000 -BasePrev 100 -BaseCur 1000) -eq 0.0)

    # Test-WithinPairedTolerance：区间内 ± 容差；越界拦
    & $assert '成对判据: 区间内' (Test-WithinPairedTolerance -Low 100 -High 110 -Actual 105 -AbsTolerance 3)
    & $assert '成对判据: 高端容差内' (Test-WithinPairedTolerance -Low 100 -High 110 -Actual 112 -AbsTolerance 3)
    & $assert '成对判据: 低端容差内' (Test-WithinPairedTolerance -Low 110 -High 100 -Actual 98 -AbsTolerance 3)
    & $assert '成对判据: 越界拦' (-not (Test-WithinPairedTolerance -Low 100 -High 110 -Actual 114 -AbsTolerance 3))

    # Get-BusyLoopCount：⌈n/2⌉ 钳 16
    & $assert '负载进程数: 4 核 → 2' ((Get-BusyLoopCount -LogicalProcessors 4) -eq 2)
    & $assert '负载进程数: 5 核 → 3' ((Get-BusyLoopCount -LogicalProcessors 5) -eq 3)
    & $assert '负载进程数: 64 核 → 16' ((Get-BusyLoopCount -LogicalProcessors 64) -eq 16)
    & $assert '负载进程数: 0 兜 1' ((Get-BusyLoopCount -LogicalProcessors 0) -eq 1)

    # Compute-MeanAbsDiff：均值与不齐序列
    & $assert '平均绝对差: (10,20)/(12,18) → 2' ((Compute-MeanAbsDiff -Left @(10, 20) -Right @(12, 18)) -eq 2.0)
    & $assert '平均绝对差: 不齐返回 null' ($null -eq (Compute-MeanAbsDiff -Left @(1) -Right @(1, 2)))
    & $assert '平均绝对差: 空返回 null' ($null -eq (Compute-MeanAbsDiff -Left @() -Right @()))

    # Get-CpuBusyPercentNoBase：时间戳分母回退（样例对齐有 _Base 版：Δraw=100 占 ΔTs=1000 的 10% → busy 90）
    & $assert 'busy 回退: 计划样例 90%' ((Get-CpuBusyPercentNoBase -RawPrev 1000 -RawCur 1100 -Ts100nsPrev 1000 -Ts100nsCur 2000) -eq 90.0)
    & $assert 'busy 回退: 满负载 100%' ((Get-CpuBusyPercentNoBase -RawPrev 0 -RawCur 0 -Ts100nsPrev 1000 -Ts100nsCur 3000) -eq 100.0)
    & $assert 'busy 回退: 零负载 0%' ((Get-CpuBusyPercentNoBase -RawPrev 1000 -RawCur 4000 -Ts100nsPrev 1000 -Ts100nsCur 4000) -eq 0.0)
    & $assert 'busy 回退: 时间戳不涨返回 null' ($null -eq (Get-CpuBusyPercentNoBase -RawPrev 10 -RawCur 5 -Ts100nsPrev 100 -Ts100nsCur 100))
    & $assert 'busy 回退: 计数器回退返回 null' ($null -eq (Get-CpuBusyPercentNoBase -RawPrev 100 -RawCur 50 -Ts100nsPrev 100 -Ts100nsCur 500))
    & $assert 'busy 回退: 负值钳到 0' ((Get-CpuBusyPercentNoBase -RawPrev 100 -RawCur 2000 -Ts100nsPrev 100 -Ts100nsCur 1000) -eq 0.0)

    # Get-CimMeanBusy：全属性对象走 _Base 公式；缺 _Base 但有 Timestamp_Sys100NS 走回退；
    # 连 PercentProcessorTime 都缺才抛错带属性清单（第九轮 CI：26100 无 _Base，原断言按新契约改写）
    $fullPrev = [pscustomobject]@{ PercentProcessorTime = 1000.0; PercentProcessorTime_Base = 1000.0 }
    $fullCur = [pscustomobject]@{ PercentProcessorTime = 1100.0; PercentProcessorTime_Base = 2000.0 }
    & $assert 'CIM busy: 全属性对象 90%' ((Get-CimMeanBusy -Prev $fullPrev -Cur $fullCur) -eq 90.0)
    $noBasePrev = [pscustomobject]@{ PercentProcessorTime = 1000.0; Timestamp_Sys100NS = 5000.0 }
    $noBaseCur = [pscustomobject]@{ PercentProcessorTime = 1100.0; Timestamp_Sys100NS = 15000.0 }
    & $assert 'CIM busy: 缺 _Base 走时间戳回退 90%' ((Get-CimMeanBusy -Prev $noBasePrev -Cur $noBaseCur) -eq 90.0)
    $noTsPrev = [pscustomobject]@{ PercentProcessorTime = 1000.0 }
    $threwMissing = ''
    try { [void](Get-CimMeanBusy -Prev $noTsPrev -Cur $noBaseCur) } catch { $threwMissing = $_.Exception.Message }
    & $assert 'CIM busy: 缺时间戳抛错带属性清单' ($threwMissing.Contains('Timestamp_Sys100NS') -and $threwMissing.Contains('PercentProcessorTime'))
    $threwNull = ''
    try { [void](Get-CimMeanBusy -Prev $null -Cur $fullCur) } catch { $threwNull = $_.Exception.Message }
    & $assert 'CIM busy: 空端点抛错' ($threwNull.Contains('为空'))

    return $results
}

Export-ModuleMember -Function @(
    'Get-CpuBusyPercent',
    'Get-CpuBusyPercentNoBase',
    'Test-WithinPairedTolerance',
    'Get-BusyLoopCount',
    'Compute-MeanAbsDiff',
    'Get-RawCounterSample',
    'Get-CoreCounterInstances',
    'Get-LogicalProcessorCount',
    'Get-DaemonSampleSeries',
    'Get-CimMeanBusy',
    'Invoke-C3Group',
    'Invoke-C3aCpuTotal',
    'Invoke-C3bPerCore',
    'Invoke-C3cMemory',
    'Invoke-C3dPagefile',
    'Invoke-SamplingChecksSelfTests'
)
