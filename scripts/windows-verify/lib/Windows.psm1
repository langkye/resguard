# 环境指纹与被测物指纹（C0 组取数，规格 §3 C0、§4 subject/environment）。
# 取数函数薄壳包装 CIM/注册表/文件系统；解析与整形是纯函数（SelfTest 覆盖）。
Set-StrictMode -Version 2.0

function Test-IsAdmin {
    # 管理员探针（规格 §7 拓扑分派依据）
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-SessionInfo {
    # 会话信息（§3 C0d：服务拓扑要求交互会话）
    return [ordered]@{
        session_id = [System.Diagnostics.Process]::GetCurrentProcess().SessionId
        is_interactive = [Environment]::UserInteractive
        console_input_redirected = [Console]::IsInputRedirected
    }
}

function Get-PowerShellVersion {
    return [ordered]@{
        edition = [string]$PSVersionTable.PSEdition
        version = $PSVersionTable.PSVersion.ToString()
    }
}

function Format-OsFingerprint {
    # 纯函数：把 CIM/注册表的原始字段整形成 environment 指纹
    param(
        [string]$Caption,
        [string]$Version,
        [string]$BuildNumber,
        $Ubr,
        $ProductType
    )
    $kind = 'Server'
    if ([int]$ProductType -eq 1) { $kind = 'Workstation' }
    $ubrValue = 0
    if ($Ubr) { $ubrValue = [int]$Ubr }
    return [ordered]@{
        caption = $Caption
        version = $Version
        build = [int]$BuildNumber
        ubr = $ubrValue
        product_type = $kind
    }
}

function Get-OsFingerprint {
    $os = Get-CimInstance -ClassName Win32_OperatingSystem
    $ubr = 0
    try {
        $key = Get-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction Stop
        if ($key.PSObject.Properties['UBR']) { $ubr = [int]$key.UBR }
    }
    catch {
        # UBR 取不到就记 0：指纹仍可用，只是少一个修订号
    }
    return Format-OsFingerprint -Caption $os.Caption -Version $os.Version -BuildNumber $os.BuildNumber -Ubr $ubr -ProductType $os.ProductType
}

function Get-ExeSha256 {
    param([Parameter(Mandatory)][string]$ExePath)
    return (Get-FileHash -Path $ExePath -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-CommitFromSidecar {
    # 纯函数：解析 sidecar 行（`sha256 <64hex>` / `commit <40hex>` / `run <数字>`）
    param([string[]]$Lines)
    $result = [ordered]@{ sha256 = $null; commit = $null; run = $null }
    foreach ($line in $Lines) {
        if ($line -match '^\s*sha256\s+([0-9a-fA-F]{64})\s*$') { $result.sha256 = $Matches[1].ToLowerInvariant() }
        elseif ($line -match '^\s*commit\s+([0-9a-fA-F]{7,40})\s*$') { $result.commit = $Matches[1].ToLowerInvariant() }
        elseif ($line -match '^\s*run\s+(\d+)\s*$') { $result.run = $Matches[1] }
    }
    return $result
}

function Resolve-CommitSource {
    # commit 指纹三源降级（D2）：sidecar 优先 → -Commit 参数 → 无
    param([string]$ExePath, [string]$CommitParameter)
    if ($ExePath) {
        $sidecarPath = "$ExePath.sha256"
        if (Test-Path -LiteralPath $sidecarPath) {
            try {
                $parsed = Get-CommitFromSidecar -Lines @([System.IO.File]::ReadAllLines($sidecarPath))
                if ($parsed.commit) {
                    return [ordered]@{ commit = $parsed.commit; sha256 = $parsed.sha256; source = 'sidecar' }
                }
            }
            catch {
                # sidecar 读取失败降级到参数
            }
        }
    }
    if ($CommitParameter) {
        return [ordered]@{ commit = $CommitParameter; sha256 = $null; source = 'parameter' }
    }
    return [ordered]@{ commit = $null; sha256 = $null; source = 'none' }
}

function Invoke-WindowsSelfTests {
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # Format-OsFingerprint：ProductType 1=工作站，其余=服务器；UBR 缺省 0
    $fp = Format-OsFingerprint -Caption 'Microsoft Windows 11 专业版' -Version '10.0.26200' -BuildNumber '26200' -Ubr 6584 -ProductType 1
    & $assert 'os 指纹: 工作站' ($fp.product_type -eq 'Workstation' -and $fp.build -eq 26200 -and $fp.ubr -eq 6584)
    $fp2 = Format-OsFingerprint -Caption 'Windows Server 2022' -Version '10.0.20348' -BuildNumber '20348' -Ubr 0 -ProductType 3
    & $assert 'os 指纹: 服务器' ($fp2.product_type -eq 'Server')
    $fp3 = Format-OsFingerprint -Caption 'x' -Version '10' -BuildNumber '1' -Ubr $null -ProductType 1
    & $assert 'os 指纹: UBR 空记 0' ($fp3.ubr -eq 0)

    # Get-CommitFromSidecar：三行解析、缺行留空、忽略杂行
    $parsed = Get-CommitFromSidecar -Lines @(
        'sha256 abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789',
        'commit c6712a567890123456789012345678901234abcd',
        'run 50219002513',
        ''
    )
    & $assert 'sidecar: 三字段齐全' ($parsed.sha256 -eq 'abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789' -and $parsed.commit -eq 'c6712a567890123456789012345678901234abcd' -and $parsed.run -eq '50219002513')
    $partial = Get-CommitFromSidecar -Lines @('sha256 ' + ('a' * 64))
    & $assert 'sidecar: 只认 sha256 行' ($partial.sha256 -eq ('a' * 64) -and -not $partial.commit)
    $garbage = Get-CommitFromSidecar -Lines @('hello', 'commit ZZZZ')
    & $assert 'sidecar: 非法行忽略' (-not $garbage.sha256 -and -not $garbage.commit)
    $shortCommit = Get-CommitFromSidecar -Lines @('commit abc1234')
    & $assert 'sidecar: 短 commit（7 位）也认' ($shortCommit.commit -eq 'abc1234')

    # Resolve-CommitSource：降级顺序 sidecar > 参数 > 无
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('rg-verify-selftest-{0}' -f [guid]::NewGuid().ToString('N'))
    try {
        New-Item -ItemType Directory -Path $tmp -Force | Out-Null
        $exe = Join-Path $tmp 'resguard.exe'
        [System.IO.File]::WriteAllText($exe, 'stub')
        $sidecar = "$exe.sha256"
        $hex = ('b' * 64)
        [System.IO.File]::WriteAllText($sidecar, "sha256 $hex`ncommit deadbeef`nrun 42`n")
        $viaSidecar = Resolve-CommitSource -ExePath $exe -CommitParameter 'fallback'
        & $assert 'commit 源: sidecar 优先' ($viaSidecar.source -eq 'sidecar' -and $viaSidecar.commit -eq 'deadbeef' -and $viaSidecar.sha256 -eq $hex)
        Remove-Item -LiteralPath $sidecar -Force
        $viaParam = Resolve-CommitSource -ExePath $exe -CommitParameter 'fallback1'
        & $assert 'commit 源: sidecar 缺席用参数' ($viaParam.source -eq 'parameter' -and $viaParam.commit -eq 'fallback1')
        $none = Resolve-CommitSource -ExePath $exe -CommitParameter ''
        & $assert 'commit 源: 两头都没有记 none' ($none.source -eq 'none')
    }
    finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    return $results
}

Export-ModuleMember -Function @(
    'Test-IsAdmin',
    'Get-SessionInfo',
    'Get-PowerShellVersion',
    'Format-OsFingerprint',
    'Get-OsFingerprint',
    'Get-ExeSha256',
    'Get-CommitFromSidecar',
    'Resolve-CommitSource',
    'Invoke-WindowsSelfTests'
)
