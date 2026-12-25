# C4 面板检查组（规格 §3 C4）：C4a 文本 status、C4b status --json 只读字段、
# C4c 网页经服务实例 HTTP（CSP 头、/api/status、静态资源 200+content-type）。
# C4d/C4e 是 real（人工），由编排层写进 manual_checks。
Set-StrictMode -Version 2.0

$script:ExpectedCsp = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"

function Get-AssetPaths {
    # 纯函数：从 index.html 提取本站静态资源路径（src/href；跳过外链、data:、锚点、协议相对）
    param([string]$Html)
    $paths = New-Object System.Collections.Generic.List[string]
    if (-not $Html) { return @() }
    foreach ($match in [regex]::Matches($Html, '(?:src|href)="([^"]+)"')) {
        $value = $match.Groups[1].Value
        if ($value -match '^(https?:|data:|//|#)') { continue }
        $paths.Add($value)
    }
    return $paths.ToArray()
}

function Test-CspHeader {
    # 纯函数：CSP 头与仓库常量一致（tests/web.rs 同口径）
    param([string]$Header)
    return ($Header -eq $script:ExpectedCsp)
}

function Get-ExpectedContentType {
    # 纯函数：按扩展名的期望 content-type（mime_guess + textual 加 charset=utf-8 的口径）
    # .ico/.png：页面现在挂 favicon（ico 兜底 + 两档 png），mime_guess 给的是 image/x-icon / image/png
    param([string]$Path)
    $lower = $Path.ToLowerInvariant()
    if ($lower.EndsWith('.css')) { return 'text/css; charset=utf-8' }
    if ($lower.EndsWith('.mjs')) { return 'application/javascript; charset=utf-8' }
    if ($lower.EndsWith('.js')) { return 'text/javascript; charset=utf-8' }
    if ($lower.EndsWith('.html')) { return 'text/html; charset=utf-8' }
    if ($lower.EndsWith('.ico')) { return 'image/x-icon' }
    if ($lower.EndsWith('.png')) { return 'image/png' }
    return $null
}

function Get-ResponseHeader {
    # 5.1 的 Headers 是大小写敏感字典：按名枚举取头
    param($Response, [Parameter(Mandatory)][string]$Name)
    try {
        foreach ($key in $Response.Headers.Keys) {
            if ($key -ieq $Name) { return [string]$Response.Headers[$key] }
        }
    }
    catch { }
    return ''
}

function Invoke-C4aStatusText {
    # C4a：`resguard status` 文本输出——退出 0、含「采样时间」「目标」关键字段
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $raw = Invoke-Resguard -ExePath $Ctx.ExePath -Arguments @('status') -TimeoutSeconds 30
    $outputText = '' + $raw.Stdout
    $measurements = @{ exit_code = $raw.ExitCode; output_head = $outputText.Substring(0, [Math]::Min(240, $outputText.Length)) }
    $status = 'fail'
    $reason = ''
    if ($raw.ExitCode -ne 0) { $reason = "status 退出码 $($raw.ExitCode)（期望 0）"; $measurements.stderr = $raw.Stderr.Trim() }
    elseif ($outputText -notmatch '采样时间') { $reason = '文本输出没有「采样时间」字段' }
    elseif ($outputText -notmatch '目标') { $reason = '文本输出没有「目标」字段' }
    else { $status = 'pass' }
    Add-Result -State $Ctx.State -Id 'C4a' -Title 'status 文本输出关键字段齐全' -SpecRef 'windows-step1 §11 / C4a' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C4bStatusJson {
    # C4b：status --json 解析成功、platform.os==windows、platform.maintenance==supported（负载维持已解锁）
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $answer = Read-StatusJson -ExePath $Ctx.ExePath
    $measurements = @{ ok = $answer.Ok }
    $status = 'fail'
    $reason = 'status --json 没拿到可解析应答'
    if ($answer.Ok) {
        $measurements.os = $answer.Status.platform.os
        $measurements.maintenance = $answer.Status.platform.maintenance
        if ($answer.Status.platform.os -ine 'windows') { $reason = "platform.os 是 $($answer.Status.platform.os)" }
        elseif ($answer.Status.platform.maintenance -ine 'supported') { $reason = "platform.maintenance 是 $($answer.Status.platform.maintenance)，期望 supported（Windows 负载维持已解锁，平台视图随真实能力）" }
        else { $status = 'pass'; $reason = '' }
    }
    Add-Result -State $Ctx.State -Id 'C4b' -Title 'status --json 解析与只读 platform 字段' -SpecRef 'windows-step1 §11 / C4b' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C4cWebAssets {
    # C4c：网页经服务实例 HTTP——GET / 带 CSP、/api/status JSON、每个引用资源 200+content-type
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $base = "http://127.0.0.1:$($Ctx.HttpPort)"
    $measurements = @{ base_url = $base }
    $evidence = @($Ctx.Evidence)
    $status = 'fail'
    $reason = ''

    $home = Invoke-HttpApi -Url $base
    $measurements.home_status = $home.StatusCode
    if (-not $home.Ok) {
        $reason = "GET / 失败（HTTP $($home.StatusCode)）：服务实例没开 HTTP？harness 配置 http_enabled=true 才有这一项"
    }
    else {
        $csp = Get-ResponseHeader -Response $home.Raw -Name 'Content-Security-Policy'
        $measurements.csp_match = (Test-CspHeader -Header $csp)
        $api = Invoke-HttpApi -Url "$base/api/status"
        $measurements.api_status = $api.StatusCode
        $apiOk = $false
        if ($api.Ok) {
            try {
                $json = $api.Body | ConvertFrom-Json
                $apiOk = ($null -ne $json.ts)
            }
            catch { $apiOk = $false }
        }
        if (-not $csp) { $reason = 'GET / 没有 CSP 头' }
        elseif (-not $measurements.csp_match) { $reason = "CSP 头与仓库常量不一致：$csp" }
        elseif (-not $apiOk) { $reason = "GET /api/status 不是可解析 JSON 或缺 ts（HTTP $($api.StatusCode)）" }
        else {
            # 静态资源逐个核对
            $assets = @(Get-AssetPaths -Html $home.Body)
            $measurements.asset_count = $assets.Count
            $assetResults = @()
            $allGood = $true
            foreach ($asset in $assets) {
                $expectedType = Get-ExpectedContentType -Path $asset
                $res = Invoke-HttpApi -Url ($base + $asset)
                $actualType = ''
                if ($res.Ok) { $actualType = Get-ResponseHeader -Response $res.Raw -Name 'Content-Type' }
                $good = $res.Ok -and $expectedType -and ($actualType -eq $expectedType)
                $assetResults += ("{0} -> {1} [{2}] ok={3}" -f $asset, $res.StatusCode, $actualType, $good)
                if (-not $good) {
                    $allGood = $false
                    if (-not $reason) { $reason = "资源 $asset 取失败或 content-type 不符（期望 $expectedType）" }
                }
            }
            if ($Ctx.EvidenceDir) {
                $evidenceFile = Join-Path $Ctx.EvidenceDir 'web-assets.txt'
                Write-EvidenceFile -Path $evidenceFile -Text ($assetResults -join "`n") | Out-Null
                $evidence = @($Ctx.Evidence) + @('evidence/web-assets.txt')
            }
            if ($assets.Count -eq 0) { $reason = 'index.html 没提取到任何静态资源引用（页面变了？）' }
            elseif ($allGood) { $status = 'pass'; $reason = '' }
        }
    }
    Add-Result -State $Ctx.State -Id 'C4c' -Title '网页经服务实例 HTTP（CSP、api/status、静态资源）' -SpecRef 'windows-step1 §11 / C4c' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $evidence -StartedAt $checkStartedAt
}

function Invoke-C4Group {
    param([Parameter(Mandatory)]$Ctx)
    Invoke-C4aStatusText -Ctx $Ctx
    Invoke-C4bStatusJson -Ctx $Ctx
    Invoke-C4cWebAssets -Ctx $Ctx
}

function Invoke-PanelChecksSelfTests {
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # Get-AssetPaths：本站引用提取、外链/data:/锚点跳过
    $html = '<link rel="icon" href="data:,"><link href="/vendor/uplot.min.css" rel="stylesheet"><link href="/style.css" rel="stylesheet">' +
        '<script src="https://cdn.example.com/x.js"></script><script src="/vendor/uplot.iife.min.js"></script>' +
        '<script type="module" src="/app.mjs"></script><a href="#top">top</a><a href="//example.com/x">ext</a>'
    $paths = @(Get-AssetPaths -Html $html)
    & $assert '资产路径: 4 条本站引用' ($paths.Count -eq 4 -and $paths[0] -eq '/vendor/uplot.min.css' -and $paths[3] -eq '/app.mjs')
    & $assert '资产路径: data:/https/#/// 全跳过' (-not (@($paths | Where-Object { $_ -match '^(https?:|data:|//|#)' })).Count)
    & $assert '资产路径: 空 HTML 给空' (@(Get-AssetPaths -Html '').Count -eq 0)

    # Test-CspHeader：常量一致/不一致
    & $assert 'CSP: 与常量一致判过' (Test-CspHeader -Header "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
    & $assert 'CSP: 少一段判不过' (-not (Test-CspHeader -Header "default-src 'none'; script-src 'self'"))

    # Get-ExpectedContentType：css/js/html
    & $assert 'content-type: css' ((Get-ExpectedContentType -Path '/style.css') -eq 'text/css; charset=utf-8')
    & $assert 'content-type: mjs' ((Get-ExpectedContentType -Path '/app.mjs') -eq 'application/javascript; charset=utf-8')
    & $assert 'content-type: js' ((Get-ExpectedContentType -Path '/vendor/uplot.iife.min.js') -eq 'text/javascript; charset=utf-8')
    & $assert 'content-type: 未知扩展给 null' ($null -eq (Get-ExpectedContentType -Path '/x.bin'))

    return $results
}

Export-ModuleMember -Function @(
    'Get-AssetPaths',
    'Test-CspHeader',
    'Get-ExpectedContentType',
    'Get-ResponseHeader',
    'Invoke-C4aStatusText',
    'Invoke-C4bStatusJson',
    'Invoke-C4cWebAssets',
    'Invoke-C4Group',
    'Invoke-PanelChecksSelfTests'
)
