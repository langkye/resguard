# 被测物驱动：CLI 子进程、状态解析、有界等待、HTTP API、harness 配置文本。
# 5.1 的 ProcessStartInfo 没有 ArgumentList：用参数串接 + 引号包装（Quote-Argument 纯函数）。
Set-StrictMode -Version 2.0

function Quote-Argument {
    # 纯函数：MSVCRT 风格引号包装——空串或含空白/引号的参数加双引号，引号前的反斜杠翻倍
    param([string]$Value)
    if ($Value -eq '' -or $Value -match '[\s"]') {
        $escaped = $Value -replace '(\\*)"', '$1$1\"'
        return '"' + $escaped + '"'
    }
    return $Value
}

function Invoke-Resguard {
    # 跑被测 CLI，双向重定向、限时杀进程（5.1：ReadToEndAsync + WaitForExit(ms)）
    param(
        [Parameter(Mandatory)][string]$ExePath,
        [Parameter(Mandatory)][AllowEmptyCollection()][string[]]$Arguments,
        [int]$TimeoutSeconds = 30
    )
    $started = Get-Date
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $ExePath
    $psi.Arguments = (($Arguments | ForEach-Object { Quote-Argument -Value $_ }) -join ' ')
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [System.Text.Encoding]::UTF8
    $process = [System.Diagnostics.Process]::Start($psi)
    $outTask = $process.StandardOutput.ReadToEndAsync()
    $errTask = $process.StandardError.ReadToEndAsync()
    $timedOut = $false
    if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
        $timedOut = $true
        try { $process.Kill() } catch { }
        [void]$process.WaitForExit(5000)
    }
    $exitCode = $null
    if (-not $timedOut) { $exitCode = $process.ExitCode }
    return [pscustomobject]@{
        ExitCode = $exitCode
        Stdout = $outTask.Result
        Stderr = $errTask.Result
        TimedOut = $timedOut
        DurationMs = [int]((Get-Date) - $started).TotalMilliseconds
    }
}

function Read-StatusJson {
    # `resguard status --json`：退出码 0 才尝试解析；解析失败也算 Ok=false
    # ProbeArguments 是测试缝：默认即生产契约，SelfTest 用 cmd.exe /c 包桩脚本时才覆写
    param(
        [Parameter(Mandatory)][string]$ExePath,
        [int]$TimeoutSeconds = 30,
        [string[]]$ProbeArguments = @('status', '--json')
    )
    $raw = Invoke-Resguard -ExePath $ExePath -Arguments $ProbeArguments -TimeoutSeconds $TimeoutSeconds
    if ($raw.TimedOut -or $raw.ExitCode -ne 0) {
        return [pscustomobject]@{ Ok = $false; Raw = $raw; Status = $null }
    }
    try {
        $parsed = $raw.Stdout | ConvertFrom-Json
    }
    catch {
        return [pscustomobject]@{ Ok = $false; Raw = $raw; Status = $null }
    }
    return [pscustomobject]@{ Ok = $true; Raw = $raw; Status = $parsed }
}

function Wait-PipeAnswer {
    # 有界等待被测物应答（不是睡等固定时长）：窗口内轮询，超时返回最后一次结果
    param(
        [Parameter(Mandatory)][string]$ExePath,
        [int]$TimeoutSeconds = 20,
        [int]$IntervalMs = 500
    )
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    $last = $null
    while ((Get-Date) -lt $deadline) {
        $last = Read-StatusJson -ExePath $ExePath -TimeoutSeconds $TimeoutSeconds
        if ($last.Ok) { return $last }
        Start-Sleep -Milliseconds $IntervalMs
    }
    return $last
}

function Get-VersionStringFromOutput {
    # 纯函数：从版本探测输出「resguard 0.1.0」解析版本号「0.1.0」（§4.1 subject.version）；不符给 $null
    param([AllowEmptyString()][string]$Output)
    if ($Output -match '^resguard\s+(\d+\.\d+\.\d+)') { return $Matches[1] }
    return $null
}

function Get-Utf8Body {
    # 纯函数：响应正文按 UTF-8 解。axum 的 application/json 不带 charset（CI 实测），PS 5.1 的
    # WebResponse 会按 ISO-8859-1 解默认 Content 字符串，中文全成乱码、关键字匹配永不中
    #（第九轮 CI：C5a 的 error 事件明明在正文里却判没有）。RawContentStream 是原始字节，从它解。
    param($Response)
    if (-not $Response) { return '' }
    if ($Response.PSObject.Properties['RawContentStream'] -and $Response.RawContentStream) {
        return [System.Text.Encoding]::UTF8.GetString($Response.RawContentStream.ToArray())
    }
    return [string]$Response.Content
}

function Invoke-HttpApi {
    # HTTP API 探针（[api] http_enabled=true 时用）：-UseBasicParsing 是 5.1 必配
    # Raw 带回原始响应对象（C4c 取 CSP/Content-Type 头要用）；正文显式 UTF-8（见 Get-Utf8Body）
    param(
        [Parameter(Mandatory)][string]$Url,
        [int]$TimeoutSec = 5
    )
    try {
        $response = Invoke-WebRequest -Uri $Url -UseBasicParsing -TimeoutSec $TimeoutSec
        $body = Get-Utf8Body -Response $response
        return [pscustomobject]@{ Ok = $true; StatusCode = [int]$response.StatusCode; Body = $body; Raw = $response }
    }
    catch {
        $status = $null
        if ($_.Exception.Response) {
            try { $status = [int]$_.Exception.Response.StatusCode } catch { }
        }
        return [pscustomobject]@{ Ok = $false; StatusCode = $status; Body = $_.Exception.Message; Raw = $null }
    }
}

function New-HarnessConfig {
    # 纯函数：harness 配置文本——双开关显式 false（Windows 平台规则）、HTTP 开、不给 [store]
    # （不给 [store] path 让 daemon 落默认 ~ 路径，C5b 才能验证默认解析）
    param([double]$TargetCpu = 30.0, [int]$HttpPort = 21437)
    $portText = [string]$HttpPort
    return "[control]`nenabled = false`ntarget_cpu = $TargetCpu`ndeadband = 5.0`n`n[memory]`nenabled = false`n`n[api]`nhttp_enabled = true`nhttp_listen = `"127.0.0.1:$portText`"`n"
}

function New-MarkerConfig {
    # 纯函数：标记配置文本（C1c 用 44，C5c 用 37；双开关 false、HTTP 关）
    param([double]$TargetCpu)
    return "[control]`nenabled = false`ntarget_cpu = $TargetCpu`ndeadband = 5.0`n`n[memory]`nenabled = false`n`n[api]`nhttp_enabled = false`n"
}

function Invoke-VersionProbe {
    # `resguard --version` 探针：断言面是输出含 resguard 与版本号
    param([Parameter(Mandatory)][string]$ExePath)
    $raw = Invoke-Resguard -ExePath $ExePath -Arguments @('--version') -TimeoutSeconds 15
    return [ordered]@{
        exit_code = $raw.ExitCode
        output = (($raw.Stdout + ' ' + $raw.Stderr).Trim())
        duration_ms = $raw.DurationMs
    }
}

function Invoke-ResguardSelfTests {
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # Quote-Argument：含空格加引号、裸词不动、内嵌引号转义
    & $assert 'quote: 裸词不动' ((Quote-Argument -Value 'status') -eq 'status')
    & $assert 'quote: 含空格加引号' ((Quote-Argument -Value 'C:\Program Files\resguard.exe') -eq '"C:\Program Files\resguard.exe"')
    & $assert 'quote: 空串加引号' ((Quote-Argument -Value '') -eq '""')
    & $assert 'quote: 内嵌引号转义' ((Quote-Argument -Value 'a"b') -eq '"a\"b"')

    # New-HarnessConfig：键齐全、开关显式 false、HTTP 开、无 [store]
    $cfg = New-HarnessConfig -TargetCpu 30.0 -HttpPort 21437
    & $assert 'harness 配置: control.enabled=false' ($cfg.Contains('enabled = false'))
    & $assert 'harness 配置: target_cpu 在位' ($cfg.Contains('target_cpu = 30'))
    & $assert 'harness 配置: memory.enabled=false' ($cfg.Contains('[memory]' + "`n" + 'enabled = false'))
    & $assert 'harness 配置: http_enabled=true' ($cfg.Contains('http_enabled = true'))
    & $assert 'harness 配置: listen 带端口' ($cfg.Contains('http_listen = "127.0.0.1:21437"'))
    & $assert 'harness 配置: 无 [store] 段' (-not $cfg.Contains('[store]'))

    # New-MarkerConfig：标记值、HTTP 关
    $marker = New-MarkerConfig -TargetCpu 44
    & $assert '标记配置: target_cpu=44' ($marker.Contains('target_cpu = 44'))
    & $assert '标记配置: http 关' ($marker.Contains('http_enabled = false'))
    & $assert '标记配置: 双开关 false' (([regex]::Matches($marker, '(?m)^[ \t]*enabled = false[ \t]*$')).Count -eq 2)

    # Read-StatusJson：好 JSON / 退出码非零 / 坏 JSON 三路
    # .cmd 不能被 CreateProcess 直接执行，统一经 cmd.exe /c 包（ProbeArguments 测试缝）
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('rg-verify-selftest-{0}' -f [guid]::NewGuid().ToString('N'))
    try {
        New-Item -ItemType Directory -Path $tmp -Force | Out-Null
        $goodExe = Join-Path $tmp 'good.cmd'
        [System.IO.File]::WriteAllText($goodExe, "@echo off`necho {`"ts`": 1, `"platform`": {`"os`": `"windows`"}}`nexit /b 0`n")
        $ok = Read-StatusJson -ExePath $env:ComSpec -ProbeArguments @('/d', '/c', $goodExe)
        & $assert 'status: 好 JSON 判 Ok' ($ok.Ok -and $ok.Status.platform.os -eq 'windows')

        $failExe = Join-Path $tmp 'fail.cmd'
        [System.IO.File]::WriteAllText($failExe, "@echo off`necho boom 1>&2`nexit /b 3`n")
        $bad = Read-StatusJson -ExePath $env:ComSpec -ProbeArguments @('/d', '/c', $failExe)
        & $assert 'status: 非零退出判不 Ok' (-not $bad.Ok -and $bad.Raw.ExitCode -eq 3 -and $bad.Raw.Stderr.Contains('boom'))

        $junkExe = Join-Path $tmp 'junk.cmd'
        [System.IO.File]::WriteAllText($junkExe, "@echo off`necho not-json`nexit /b 0`n")
        $junk = Read-StatusJson -ExePath $env:ComSpec -ProbeArguments @('/d', '/c', $junkExe)
        & $assert 'status: 坏 JSON 判不 Ok' (-not $junk.Ok)
    }
    finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    # Get-Utf8Body：RawContentStream 按 UTF-8 解出中文；没有流对象时退回 Content 字符串
    $stream = [System.IO.MemoryStream]::new([System.Text.Encoding]::UTF8.GetBytes('写回配置文件失败'))
    & $assert 'utf8 正文: 中文按 UTF-8 解出' ((Get-Utf8Body -Response ([pscustomobject]@{ RawContentStream = $stream; Content = 'junk' })) -eq '写回配置文件失败')
    & $assert 'utf8 正文: 无流退 Content' ((Get-Utf8Body -Response ([pscustomobject]@{ Content = 'plain' })) -eq 'plain')
    & $assert 'utf8 正文: 空 Response 给空' ((Get-Utf8Body -Response $null) -eq '')

    # Get-VersionStringFromOutput：正常/异形/空
    & $assert '版本解析: resguard 0.1.0 → 0.1.0' ((Get-VersionStringFromOutput -Output 'resguard 0.1.0') -eq '0.1.0')
    & $assert '版本解析: 异形输出给 null' ($null -eq (Get-VersionStringFromOutput -Output 'boom'))
    & $assert '版本解析: 空串给 null' ($null -eq (Get-VersionStringFromOutput -Output ''))

    return $results
}

Export-ModuleMember -Function @(
    'Quote-Argument',
    'Invoke-Resguard',
    'Read-StatusJson',
    'Wait-PipeAnswer',
    'Invoke-HttpApi',
    'New-HarnessConfig',
    'New-MarkerConfig',
    'Get-VersionStringFromOutput',
    'Invoke-VersionProbe',
    'Invoke-ResguardSelfTests'
)
