# 生命周期与清理不变量：工作区、创建登记表（finally 恒清）、服务护栏、前台 daemon、busy 负载进程。
# 清理只删登记过的路径（规格 §7 清理不变量）。
Set-StrictMode -Version 2.0

$script:CreatedPaths = New-Object System.Collections.Generic.List[string]
$script:BusyProcesses = New-Object System.Collections.Generic.List[object]

function Register-CreatedPath {
    param([Parameter(Mandatory)][string]$Path)
    $script:CreatedPaths.Add($Path)
}

function Cleanup-Registry {
    # 只删登记过的；目录递归删、文件直接删；不存在或删不掉就跳过（幂等、不抛）
    foreach ($path in $script:CreatedPaths) {
        try {
            if (Test-Path -LiteralPath $path -PathType Container) {
                Remove-Item -LiteralPath $path -Recurse -Force -ErrorAction SilentlyContinue
            }
            elseif (Test-Path -LiteralPath $path) {
                Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
            }
        }
        catch {
            # 清理不让异常上抛：清理失败记不了报告，靠 harness.log
        }
    }
    $script:CreatedPaths.Clear()
}

function Get-RegistryCount {
    # 测试与编排探针：登记表当前条数
    return $script:CreatedPaths.Count
}

function Write-Utf8NoBomFile {
    # 5.1 的 Set-Content -Encoding UTF8 会写 BOM；toml 配置解析吃不了 BOM，必须无 BOM 写
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][AllowEmptyString()][string]$Text)
    $directory = Split-Path -Parent $Path
    if ($directory -and -not (Test-Path -LiteralPath $directory)) {
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
    }
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Text, $utf8)
}

function New-HarnessWorkspace {
    # 工作区：<root>/evidence + harness-config.toml；root 记入清理登记
    param(
        [Parameter(Mandatory)][string]$Root,
        [int]$HttpPort = 21437
    )
    New-Item -ItemType Directory -Path $Root -Force | Out-Null
    $evidence = Join-Path $Root 'evidence'
    New-Item -ItemType Directory -Path $evidence -Force | Out-Null
    $configPath = Join-Path $Root 'harness-config.toml'
    Write-Utf8NoBomFile -Path $configPath -Text (New-HarnessConfig -HttpPort $HttpPort)
    Register-CreatedPath -Path $Root
    return [pscustomobject]@{
        Root = $Root
        Evidence = $evidence
        ConfigPath = $configPath
        HttpPort = $HttpPort
    }
}

function Get-ResguardService {
    # SCM 里的 resguard 服务实例（没有则 $null）
    return Get-CimInstance -ClassName Win32_Service -Filter "Name='resguard'" -ErrorAction SilentlyContinue
}

function Assert-NoExistingService {
    # 护栏（规格 §7.1）：SCM 已有 resguard 服务→挡服务组，不覆盖用户安装
    $existing = Get-ResguardService
    if ($existing) {
        throw "SCM 里已有 resguard 服务（状态 $($existing.State)）：避免覆盖用户安装，服务组检查被挡；可先手动 resguard service uninstall 再跑"
    }
}

function Start-ForegroundDaemon {
    # 前台 daemon（非管理员拓扑）：-ArgumentList 用显式引号串，绕开 5.1 不加引号的问题
    param(
        [Parameter(Mandatory)][string]$ExePath,
        [Parameter(Mandatory)][string]$ConfigPath,
        [Parameter(Mandatory)][string]$StderrFile
    )
    $argumentString = 'daemon --config "{0}"' -f $ConfigPath
    $process = Start-Process -FilePath $ExePath -ArgumentList $argumentString -WindowStyle Hidden -RedirectStandardError $StderrFile -PassThru
    if ($process) { Register-CreatedPath -Path $StderrFile }
    return $process
}

function Stop-Daemon {
    # 停前台 daemon：强杀、幂等、不抛
    param($Process)
    if ($Process -and -not $Process.HasExited) {
        try { Stop-Process -Id $Process.Id -Force -ErrorAction Stop } catch { }
    }
}

function Start-BusyLoop {
    # 单个 busy 循环进程：powershell 空转 N 秒（C3 负载相用）
    param([int]$Seconds = 30)
    $inner = '$d=(Get-Date).AddSeconds({0}); while((Get-Date) -lt $d) {{ }}' -f $Seconds
    $argumentString = '-NoProfile -Command "{0}"' -f $inner
    $process = Start-Process -FilePath 'powershell' -ArgumentList $argumentString -WindowStyle Hidden -PassThru
    if ($process) { $script:BusyProcesses.Add($process) }
    return $process
}

function Start-BusyLoops {
    param([int]$Count, [int]$Seconds = 30)
    $started = New-Object System.Collections.Generic.List[object]
    for ($i = 0; $i -lt $Count; $i++) {
        $process = Start-BusyLoop -Seconds $Seconds
        if ($process) { $started.Add($process) }
    }
    return $started
}

function Stop-BusyLoops {
    # finally 兜底：负载进程不许留场
    foreach ($process in $script:BusyProcesses) {
        try {
            if (-not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
        }
        catch { }
    }
    $script:BusyProcesses.Clear()
}

function Get-FreeLoopbackPort {
    # D8：20000–40000 随机挑一个回环端口，绑定成功（=空闲）即返回并释放。
    # 释放到 daemon 绑定之间有竞态窗口，接受（随机空间大，撞上重挑一次的概率极低）。
    param([int]$Min = 20000, [int]$Max = 40000)
    for ($attempt = 0; $attempt -lt 50; $attempt++) {
        $candidate = Get-Random -Minimum $Min -Maximum $Max
        $listener = $null
        try {
            $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, $candidate)
            $listener.Start()
            return $candidate
        }
        catch {
            # 被占用：换一个再挑
        }
        finally {
            if ($listener) { try { $listener.Stop() } catch { } }
        }
    }
    throw '找不到空闲回环端口（20000–40000 试了 50 次）'
}

function Invoke-HarnessSelfTests {
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # Write-Utf8NoBomFile：无 BOM、内容一致
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('rg-verify-selftest-{0}' -f [guid]::NewGuid().ToString('N'))
    try {
        New-Item -ItemType Directory -Path $tmp -Force | Out-Null
        $file = Join-Path $tmp 'x.toml'
        Write-Utf8NoBomFile -Path $file -Text "[control]`nenabled = false`n"
        $bytes = [System.IO.File]::ReadAllBytes($file)
        & $assert 'utf8 无 BOM: 首字节不是 EF BB BF' ($bytes[0] -ne 0xEF)
        & $assert 'utf8 无 BOM: 内容可读回' (([System.IO.File]::ReadAllText($file)).Contains('enabled = false'))

        # 登记表：登记→清→表空→路径消失；未登记路径不动
        $kept = Join-Path $tmp 'kept.txt'
        [System.IO.File]::WriteAllText($kept, 'keep')
        $registered = Join-Path $tmp 'registered'
        New-Item -ItemType Directory -Path $registered -Force | Out-Null
        [System.IO.File]::WriteAllText((Join-Path $registered 'inner.txt'), 'inner')
        Register-CreatedPath -Path $registered
        & $assert '登记表: 记 1 条' ((Get-RegistryCount) -eq 1)
        Cleanup-Registry
        & $assert '登记表: 清后为空' ((Get-RegistryCount) -eq 0)
        & $assert '登记表: 登记过的目录已删' (-not (Test-Path -LiteralPath $registered))
        & $assert '登记表: 未登记的文件不动' (Test-Path -LiteralPath $kept)
        # 幂等：空表再清一次不抛、表仍空（Cleanup-Registry 契约是不向管道发射东西，不能用返回值判）
        Cleanup-Registry
        & $assert '登记表: 对不存在路径幂等' ((Get-RegistryCount) -eq 0)
    }
    finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    return $results
}

Export-ModuleMember -Function @(
    'Register-CreatedPath',
    'Cleanup-Registry',
    'Get-RegistryCount',
    'Write-Utf8NoBomFile',
    'New-HarnessWorkspace',
    'Get-FreeLoopbackPort',
    'Get-ResguardService',
    'Assert-NoExistingService',
    'Start-ForegroundDaemon',
    'Stop-Daemon',
    'Start-BusyLoop',
    'Start-BusyLoops',
    'Stop-BusyLoops',
    'Invoke-HarnessSelfTests'
)
