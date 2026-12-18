# 结果模型与产物渲染（规格 §4/§5）。
# 纯函数（可被 SelfTest 覆盖）：Get-Verdict、Test-SkipBlockedReasonRequired、Format-UtcIso8601、
# Get-SummaryCounts；带副作用：New-ReportState、Add-Result、Write-EvidenceFile、Save-*。
Set-StrictMode -Version 2.0

# 证据文件截断上限（D7：单文件 256 KB）
$script:MaxEvidenceBytes = 262144
# 截断登记表：全路径 → 是否截断（evidence_index 的 truncated 字段从这取）
$script:EvidenceTruncations = New-Object 'System.Collections.Generic.Dictionary[string,bool]'

function Format-UtcIso8601 {
    param([datetime]$Time)
    return $Time.ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
}

function Test-SkipBlockedReasonRequired {
    param([string]$Status, [string]$Reason)
    if ($Status -eq 'skip' -or $Status -eq 'blocked') {
        return -not [string]::IsNullOrWhiteSpace($Reason)
    }
    return $true
}

function Get-Verdict {
    param([string[]]$Statuses)
    $anyFail = $false
    $anyPass = $false
    $anySkipBlocked = $false
    foreach ($status in $Statuses) {
        if ($status -eq 'fail') { $anyFail = $true }
        elseif ($status -eq 'pass') { $anyPass = $true }
        elseif ($status -eq 'skip' -or $status -eq 'blocked') { $anySkipBlocked = $true }
    }
    if ($anyFail) { return 'fail' }
    if ($anyPass -and -not $anySkipBlocked) { return 'pass' }
    if ($anyPass) { return 'pass_with_skips' }
    return 'inconclusive'
}

function New-ReportState {
    param([string]$Mode = 'Report', [string]$Tier = 'full')
    return [pscustomobject]@{
        Harness = [ordered]@{
            name = 'resguard-windows-verify'
            version = '1.0.0'
            mode = $Mode.ToLowerInvariant()
            tier = $Tier
            started_at = $null
            finished_at = $null
            duration_s = 0
        }
        # 骨架按 §4.1 预填（blocked 路径产出也保 schema 形状；主路径整表覆写）
        Environment = [ordered]@{
            os = $null
            powershell = $null
            is_admin = $null
            session_id = $null
            is_interactive = $null
            culture = $null
            logical_processors = $null
            total_physical_memory_bytes = $null
            hostname = $null
        }
        Subject = [ordered]@{
            exe_path = $null
            exe_sha256 = $null
            file_size_bytes = $null
            version_output = $null
            version = $null
            commit = $null
            commit_source = 'none'
        }
        Checks = New-Object System.Collections.Generic.List[object]
        ManualChecks = New-Object System.Collections.Generic.List[object]
        EvidenceIndex = New-Object System.Collections.Generic.List[object]
    }
}

function Add-Result {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)]$State,
        [Parameter(Mandatory)][string]$Id,
        [Parameter(Mandatory)][string]$Title,
        [string]$SpecRef = '',
        [Parameter(Mandatory)][ValidateSet('ci', 'real', 'real-manual')][string]$Tier,
        [Parameter(Mandatory)][ValidateSet('pass', 'fail', 'skip', 'blocked')][string]$Status,
        [string]$Reason = '',
        [string]$Detail = '',
        [hashtable]$Measurements,
        [string[]]$Evidence,
        # 检查执行开始时刻（§4.1 started_at/duration_ms）；不给 → 两字段如实留空（blocked/skip 没执行）
        [datetime]$StartedAt
    )
    if (-not (Test-SkipBlockedReasonRequired -Status $Status -Reason $Reason)) {
        throw ("检查 {0} 的 {1} 结果必须写明原因" -f $Id, $Status)
    }
    if ($null -eq $Measurements) { $Measurements = @{} }
    if ($null -eq $Evidence) { $Evidence = @() }
    $startedAtText = $null
    $durationMs = $null
    if ($StartedAt) {
        $startedAtText = (Format-UtcIso8601 -Time $StartedAt)
        $durationMs = [int]((Get-Date) - $StartedAt).TotalMilliseconds
    }
    $State.Checks.Add([ordered]@{
        id = $Id
        title = $Title
        spec_ref = $SpecRef
        tier = $Tier
        status = $Status
        reason = $Reason
        detail = $Detail
        measurements = [ordered]@{}
        evidence = @()
        started_at = $startedAtText
        duration_ms = $durationMs
    })
    $entry = $State.Checks[$State.Checks.Count - 1]
    foreach ($key in $Measurements.Keys) { $entry.measurements[$key] = $Measurements[$key] }
    $entry.evidence = @($Evidence)
}

function Add-EvidenceToCheck {
    # 采集器写的证据文件归属到既有检查行（条目 20 第 D 项：检查行 evidence 列具体文件名，
    # 不再泛写 evidence/）。采集发生在检查行落位之后（C2 窗口快照/收尾快照），由编排侧把
    # 采集器返回的文件名追加到对应行。只追加不覆盖；行不存在或清单为空则不动。
    # 写法只用本仓库在 5.1 严格模式下跑通过的形态：按下标取行、List[string] 逐个加、
    # 同 Add-Result 一样 `$行.evidence = @($数组)` 落位。前两版分别栽在
    #「取行多包一层 @()（严格模式禁用集合成员枚举，PropertyNotFoundStrict）」与
    #「管线结果相加（ArgumentException: Argument types do not match）」上（run 50324907240/50328219654）。
    param(
        [Parameter(Mandatory)]$State,
        [Parameter(Mandatory)][string]$Id,
        [AllowEmptyCollection()][string[]]$Files
    )
    $row = $null
    for ($i = 0; $i -lt $State.Checks.Count; $i++) {
        if ($State.Checks[$i]['id'] -eq $Id) { $row = $State.Checks[$i]; break }
    }
    if (-not $row) { return }
    $merged = New-Object System.Collections.Generic.List[string]
    foreach ($item in @($row['evidence'])) {
        if ($item) { $merged.Add([string]$item) }
    }
    $added = $false
    foreach ($item in @($Files)) {
        if ($item) { $merged.Add([string]$item); $added = $true }
    }
    if (-not $added) { return }
    $row.evidence = @($merged.ToArray())
}

function Write-EvidenceFile {
    # 写 UTF-8（无 BOM）文本证据；超限截头并记 truncation 标记（D7）
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][AllowEmptyString()][string]$Text,
        [int]$MaxBytes = 0
    )
    if ($MaxBytes -le 0) { $MaxBytes = $script:MaxEvidenceBytes }
    $directory = Split-Path -Parent $Path
    if ($directory -and -not (Test-Path -LiteralPath $directory)) {
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
    }
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    $originalBytes = $utf8.GetByteCount($Text)
    $truncated = $false
    if ($originalBytes -gt $MaxBytes) {
        $truncated = $true
        # 截断注记算进预算：落盘总字节 ≤ MaxBytes（第六轮 CI 抓到：先裁到上限再补注记，文件必然超限）
        $suffix = ("`n...[已截断，原始 {0} 字节]" -f $originalBytes)
        $suffixBytes = $utf8.GetByteCount($suffix)
        if ($suffixBytes -ge $MaxBytes) { $suffix = ''; $budget = $MaxBytes } else { $budget = $MaxBytes - $suffixBytes }
        # 二分找不超预算的最大字符数，再回退不完整的代理对
        $low = 1
        $high = $Text.Length
        while ($low -lt $high) {
            $mid = [int](($low + $high + 1) / 2)
            if ($utf8.GetByteCount($Text.Substring(0, $mid)) -le $budget) { $low = $mid } else { $high = $mid - 1 }
        }
        $keep = $low
        while ($keep -gt 0 -and [char]::IsHighSurrogate($Text[$keep - 1])) { $keep-- }
        $Text = $Text.Substring(0, $keep) + $suffix
    }
    [System.IO.File]::WriteAllText($Path, $Text, $utf8)
    $script:EvidenceTruncations[[System.IO.Path]::GetFullPath($Path)] = $truncated
    return [pscustomobject]@{ File = $Path; Bytes = $originalBytes; Truncated = $truncated }
}

function Get-EvidenceTruncationMap {
    # evidence_index 用：全路径 → 是否截断
    return $script:EvidenceTruncations
}

function Get-SummaryCounts {
    param([Parameter(Mandatory)]$State)
    $statuses = @($State.Checks | ForEach-Object { $_.status })
    $countOf = { param($value) @($statuses | Where-Object { $_ -eq $value }).Count }
    return [ordered]@{
        total = $statuses.Count
        pass = & $countOf 'pass'
        fail = & $countOf 'fail'
        skip = & $countOf 'skip'
        blocked = & $countOf 'blocked'
        verdict = (Get-Verdict -Statuses $statuses)
    }
}

function ConvertTo-ReportJson {
    # 组装最终可序列化报告对象（§4.1 逐字段）
    param([Parameter(Mandatory)]$State)
    $finished = Get-Date
    $State.Harness.finished_at = (Format-UtcIso8601 -Time $finished)
    if ($State.Harness.started_at) {
        $start = [datetime]::Parse($State.Harness.started_at, [System.Globalization.CultureInfo]::InvariantCulture)
        $State.Harness.duration_s = [int]($finished.ToUniversalTime() - $start.ToUniversalTime()).TotalSeconds
    }
    return [ordered]@{
        schema_version = 1
        harness = $State.Harness
        environment = $State.Environment
        subject = $State.Subject
        summary = (Get-SummaryCounts -State $State)
        checks = $State.Checks
        manual_checks = $State.ManualChecks
        evidence_index = $State.EvidenceIndex
    }
}

function Save-ReportJson {
    param([Parameter(Mandatory)]$State, [Parameter(Mandatory)][string]$Path)
    $report = ConvertTo-ReportJson -State $State
    $json = ConvertTo-Json -InputObject $report -Depth 10
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $json, $utf8)
    return $report
}

function Save-ReportMd {
    param([Parameter(Mandatory)]$State, [Parameter(Mandatory)][string]$Path)
    $summary = Get-SummaryCounts -State $State
    $lines = New-Object System.Collections.Generic.List[string]
    $lines.Add('# ResGuard Windows 真机验证报告')
    $lines.Add('')
    $lines.Add(('- 判定：**{0}**' -f $summary.verdict))
    $lines.Add(('- 计：{0} 项（pass {1} / fail {2} / skip {3} / blocked {4}）' -f $summary.total, $summary.pass, $summary.fail, $summary.skip, $summary.blocked))
    $lines.Add(('- harness：{0} v{1}（mode {2} / tier {3}）' -f $State.Harness.name, $State.Harness.version, $State.Harness.mode, $State.Harness.tier))
    $lines.Add('')
    $lines.Add('## 检查明细')
    $lines.Add('')
    $lines.Add('| id | tier | 状态 | 检查项 | 原因/详情 |')
    $lines.Add('|---|---|---|---|---|')
    foreach ($check in $State.Checks) {
        $note = $check.reason
        if (-not $note) { $note = $check.detail }
        $note = ($note -replace '\|', '／' -replace "`r?`n", ' ')
        $lines.Add(('| {0} | {1} | {2} | {3} | {4} |' -f $check.id, $check.tier, $check.status, $check.title, $note))
    }
    $lines.Add('')
    $lines.Add('## 失败与未判定项详情')
    foreach ($check in $State.Checks) {
        if ($check.status -eq 'pass') { continue }
        $lines.Add('')
        $lines.Add(('### {0}（{1}）' -f $check.id, $check.status))
        if ($check.reason) { $lines.Add(('- 原因：{0}' -f $check.reason)) }
        if ($check.detail) { $lines.Add(('- 详情：{0}' -f $check.detail)) }
        if (@($check.evidence).Count -gt 0) { $lines.Add(('- 证据：{0}' -f (@($check.evidence) -join ', '))) }
    }
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, ($lines -join "`n") + "`n", $utf8)
}

function Save-ManualChecksMd {
    # manual_checks 固定写入；有 real-manual 检查时提示人工执行（规格 §4.1）
    param([Parameter(Mandatory)]$State, [Parameter(Mandatory)][string]$Path)
    $lines = New-Object System.Collections.Generic.List[string]
    $lines.Add('# 人工检查项')
    $lines.Add('')
    if ($State.ManualChecks.Count -eq 0) {
        $lines.Add('（本次运行无人工检查项。）')
    }
    else {
        foreach ($item in $State.ManualChecks) {
            $lines.Add(('## {0} {1}' -f $item.id, $item.title))
            $lines.Add('')
            $lines.Add(('做法：{0}' -f $item.how))
            $lines.Add('')
            $lines.Add(('期望：{0}' -f $item.expect))
            $lines.Add('')
        }
    }
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, ($lines -join "`n") + "`n", $utf8)
}

function Invoke-ReportSelfTests {
    # SelfTest 断言（规格 §4 判定矩阵、skip/blocked 必须带原因、截断标记、UTC 格式）
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # 判定矩阵（规格 §4.2）
    & $assert 'verdict: 任一 fail 即 fail' ((Get-Verdict -Statuses @('pass', 'fail', 'pass')) -eq 'fail')
    & $assert 'verdict: 全 pass 即 pass' ((Get-Verdict -Statuses @('pass', 'pass')) -eq 'pass')
    & $assert 'verdict: pass + skip/blocked = pass_with_skips' ((Get-Verdict -Statuses @('pass', 'skip', 'blocked')) -eq 'pass_with_skips')
    & $assert 'verdict: 无 pass 无 fail = inconclusive' ((Get-Verdict -Statuses @('skip', 'blocked')) -eq 'inconclusive')
    & $assert 'verdict: 空 = inconclusive' ((Get-Verdict -Statuses @()) -eq 'inconclusive')
    & $assert 'verdict: fail 优先于 skip/blocked' ((Get-Verdict -Statuses @('fail', 'skip')) -eq 'fail')

    # skip/blocked 必须带原因
    & $assert 'skip 无原因被拒' (-not (Test-SkipBlockedReasonRequired -Status 'skip' -Reason ''))
    & $assert 'blocked 空白原因被拒' (-not (Test-SkipBlockedReasonRequired -Status 'blocked' -Reason '  '))
    & $assert 'blocked 有原因放行' (Test-SkipBlockedReasonRequired -Status 'blocked' -Reason '需管理员')
    & $assert 'pass 不要求原因' (Test-SkipBlockedReasonRequired -Status 'pass' -Reason '')

    # Add-Result：组装与护栏
    $state = New-ReportState -Mode 'Report' -Tier 'ci'
    $t0 = Get-Date
    Start-Sleep -Milliseconds 20
    Add-Result -State $state -Id 'C0a' -Title 'exe 指纹' -SpecRef 'C0a' -Tier 'ci' -Status 'pass' -Measurements @{ sha256 = 'ab12' } -Evidence @('evidence/c0a.txt') -StartedAt $t0
    Add-Result -State $state -Id 'C2a' -Title '安装' -SpecRef 'C2a' -Tier 'ci' -Status 'skip' -Reason '服务组被挡'
    $summary = Get-SummaryCounts -State $state
    & $assert 'summary 统计正确' ($summary.total -eq 2 -and $summary.pass -eq 1 -and $summary.skip -eq 1)
    & $assert 'summary verdict 正确' ($summary.verdict -eq 'pass_with_skips')
    & $assert 'measurements 落位' ($state.Checks[0].measurements.sha256 -eq 'ab12')
    & $assert 'evidence 落位' ($state.Checks[0].evidence[0] -eq 'evidence/c0a.txt')
    # Add-EvidenceToCheck：采集器证据归属到检查行（条目 20 第 D 项）。C2a 是第 2 行（下标 1）
    Add-EvidenceToCheck -State $state -Id 'C2a' -Files @('evidence/final-sc.txt', 'evidence/final-events.txt')
    & $assert 'evidence 归属: 追加到指定行' (@($state.Checks[1].evidence).Count -eq 2 -and @($state.Checks[1].evidence)[0] -eq 'evidence/final-sc.txt')
    & $assert 'evidence 归属: 别的行不动' (@($state.Checks[0].evidence).Count -eq 1)
    Add-EvidenceToCheck -State $state -Id 'C2a' -Files @()
    & $assert 'evidence 归属: 空清单不动' (@($state.Checks[1].evidence).Count -eq 2)
    Add-EvidenceToCheck -State $state -Id 'N9' -Files @('evidence/x.txt')
    # @($state.Checks) 直接套数组子表达式在 5.1 对 List[object] 抛 ArgumentException（run 50328219654/50332540251）——行数取 List 本身的 .Count
    & $assert 'evidence 归属: 行不存在不建行不炸' ($state.Checks.Count -eq 2)
    # started_at/duration_ms：给了 StartedAt 记录、没给留空（§4.1）
    & $assert 'timing: 给了 StartedAt 记录' (($null -ne $state.Checks[0].started_at) -and ($state.Checks[0].duration_ms -ge 0))
    & $assert 'timing: 没给留空' (($null -eq $state.Checks[1].started_at) -and ($null -eq $state.Checks[1].duration_ms))
    $rejected = $false
    try { Add-Result -State $state -Id 'X9' -Title 'x' -Tier 'ci' -Status 'blocked' -Reason '' } catch { $rejected = $true }
    & $assert 'Add-Result blocked 无原因抛错' $rejected

    # Write-EvidenceFile：截断与标记
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('rg-verify-selftest-{0}.txt' -f [guid]::NewGuid().ToString('N'))
    try {
        $big = ('x' * 700) + "`n" + ('y' * 700)
        $written = Write-EvidenceFile -Path $tmp -Text $big -MaxBytes 512
        $content = [System.IO.File]::ReadAllText($tmp)
        & $assert '证据超限被截断' ($written.Truncated -and $written.Bytes -eq 1401)
        & $assert '截断后不超上限' ([System.IO.File]::ReadAllBytes($tmp).Length -le 512)
        & $assert '截断标记在文中' ($content.Contains('[已截断'))
        # 截断登记表（evidence_index 的 truncated 数据源）：超限记 True
        $fullTmp = [System.IO.Path]::GetFullPath($tmp)
        $map = Get-EvidenceTruncationMap
        & $assert '截断登记: 超限记 True' ($map.ContainsKey($fullTmp) -and $map[$fullTmp] -eq $true)
        $small = Write-EvidenceFile -Path $tmp -Text 'abc' -MaxBytes 512
        & $assert '小文件不截断' (-not $small.Truncated)
        & $assert '截断登记: 重写小文件回 False' ($map.ContainsKey($fullTmp) -and $map[$fullTmp] -eq $false)
    } finally {
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    }

    # UTC ISO8601
    $stamp = Format-UtcIso8601 -Time ([datetime]::new(2026, 12, 18, 9, 30, 0, [datetimekind]::Utc))
    & $assert 'UTC ISO8601 格式' ($stamp -eq '2026-12-18T09:30:00Z')

    # Save-ManualChecksMd：how/expect 双段渲染（§4.1 manual_checks = {id,title,how,expect}）
    $mdState = New-ReportState -Mode 'Report' -Tier 'ci'
    $mdState.ManualChecks.Add([ordered]@{ id = 'C1e'; title = '第二账号交互'; how = '登录后跑 status'; expect = '应答来自自己的实例' })
    $mdPath = Join-Path ([System.IO.Path]::GetTempPath()) ('rg-verify-selftest-{0}.md' -f [guid]::NewGuid().ToString('N'))
    try {
        Save-ManualChecksMd -State $mdState -Path $mdPath
        $mdText = [System.IO.File]::ReadAllText($mdPath)
        & $assert 'manual-checks.md: 含 how' ($mdText.Contains('做法：登录后跑 status'))
        & $assert 'manual-checks.md: 含 expect' ($mdText.Contains('期望：应答来自自己的实例'))
    }
    finally {
        Remove-Item -LiteralPath $mdPath -Force -ErrorAction SilentlyContinue
    }

    # New-ReportState：Subject/Environment 骨架含 §4.1 全字段（blocked 路径也保 schema 形状）。
    # 键存在用 .Contains(key)——[ordered] 字典的 .PSObject.Properties 枚举的是字典自身属性（Keys/Values/Count），
    # 不是键（run 50288506155 实证恒 $null）
    & $assert '骨架: Subject 含 exe_sha256/version/file_size_bytes' ($mdState.Subject.Contains('exe_sha256') -and $mdState.Subject.Contains('version') -and $mdState.Subject.Contains('file_size_bytes'))
    & $assert '骨架: Environment 含 culture/hostname/内存/核数' ($mdState.Environment.Contains('culture') -and $mdState.Environment.Contains('hostname') -and $mdState.Environment.Contains('total_physical_memory_bytes') -and $mdState.Environment.Contains('logical_processors'))

    return $results
}

Export-ModuleMember -Function @(
    'Format-UtcIso8601',
    'Test-SkipBlockedReasonRequired',
    'Get-Verdict',
    'New-ReportState',
    'Add-Result',
    'Add-EvidenceToCheck',
    'Write-EvidenceFile',
    'Get-EvidenceTruncationMap',
    'Get-SummaryCounts',
    'ConvertTo-ReportJson',
    'Save-ReportJson',
    'Save-ReportMd',
    'Save-ManualChecksMd',
    'Invoke-ReportSelfTests'
)
