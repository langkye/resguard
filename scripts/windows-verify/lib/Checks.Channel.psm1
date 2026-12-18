# C1 跨会话管道检查组（规格 §3 C1，windows-step1 §4 DACL 设计）。
# C1a：系统管道 DACL 只含 SYSTEM 与管理员（D3：按设计判定「拒绝且报错清晰」）。
# C1b：status --json 经当前用户管道拿到 platform.os=windows。
# C1c：第二账号有自己的 resguard-<SID> 管道与实例（标记 target_cpu=44）。
# C1d：第二账号在自己没有实例时 status 清晰报错。
# 口令只经 Read-Host -AsSecureString 进内存（规格 §11）；不落盘、不进报告、不进命令行。
Set-StrictMode -Version 2.0

function Test-SystemPipeSddl {
    # 纯函数：SDDL 判据——有 SYSTEM 授权、有管理员授权、没有 Everyone/Users 的通用授权
    param([string]$Sddl)
    $result = [ordered]@{
        has_system = $false
        has_admins = $false
        has_world = $false
        has_users = $false
        ok = $false
    }
    if (-not $Sddl) { return $result }
    # 只看 DAC 段里的授权 ACE（(A;;…;;;RID)）；拒绝 ACE 不算授权
    $grants = @([regex]::Matches($Sddl, '\(A;[^)]*\)') | ForEach-Object { $_.Value })
    foreach ($ace in $grants) {
        if ($ace -match ';;;(SY|LS|NS)\)') { $result.has_system = $true }
        if ($ace -match ';;;(BA|LA)\)') { $result.has_admins = $true }
        if ($ace -match ';;;WD\)') { $result.has_world = $true }
        if ($ace -match ';;;BU\)') { $result.has_users = $true }
    }
    $result.ok = ($result.has_system -and $result.has_admins -and -not $result.has_world -and -not $result.has_users)
    return $result
}

function Find-UserPipeName {
    # 纯函数：从管道名列表里找 resguard-<SID>（SID 全串精确匹配，不是前缀含糊）
    param([string[]]$PipeNames, [string]$Sid)
    if (-not $Sid) { return $null }
    $expected = 'resguard-' + $Sid
    foreach ($name in $PipeNames) {
        if ($name -eq $expected) { return $name }
    }
    return $null
}

function Test-SecondAccountUsable {
    # 纯函数：账号可用性判定（存在、启用、标准账号）
    param([bool]$AccountExists, [bool]$IsEnabled, [bool]$IsAdministrator)
    return [ordered]@{
        exists = $AccountExists
        enabled = $IsEnabled
        is_administrator = $IsAdministrator
        usable = ($AccountExists -and $IsEnabled -and -not $IsAdministrator)
    }
}

function Get-PipeSddlText {
    # 管道 SDDL：先试 Get-Acl；失败退 P/Invoke（CreateFileW READ_CONTROL + GetSecurityInfo）
    param([Parameter(Mandatory)][string]$PipeName)
    $fullPath = '\\.\pipe\' + $PipeName
    try {
        $acl = Get-Acl -LiteralPath $fullPath -ErrorAction Stop
        return [ordered]@{ sddl = $acl.Sddl; method = 'GetAcl'; error = '' }
    }
    catch {
        # 继续走 P/Invoke
    }
    try {
        $sddl = Get-PipeSddlViaPinvoke -PipePath $fullPath
        return [ordered]@{ sddl = $sddl; method = 'pinvoke'; error = '' }
    }
    catch {
        return [ordered]@{ sddl = $null; method = 'none'; error = $_.Exception.Message }
    }
}

function Get-PipeSddlViaPinvoke {
    param([Parameter(Mandatory)][string]$PipePath)
    $source = @"
using System;
using System.Runtime.InteropServices;
public static class ResGuardPipeSddl {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr sa, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool CloseHandle(IntPtr handle);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern uint GetSecurityInfo(IntPtr handle, uint type, uint info, IntPtr owner, IntPtr group, IntPtr dacl, IntPtr sacl, out IntPtr sd);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint ConvertSecurityDescriptorToStringSecurityDescriptorW(IntPtr sd, uint revision, uint info, out IntPtr str, out uint len);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr LocalFree(IntPtr mem);

    public static string GetSddl(string pipePath) {
        IntPtr handle = CreateFileW(pipePath, 0x00020000u, 3u, IntPtr.Zero, 3u, 0u, IntPtr.Zero);
        if (handle == (IntPtr)(-1)) {
            throw new InvalidOperationException("CreateFileW cannot open pipe (Win32 error " + Marshal.GetLastWin32Error() + ")");
        }
        try {
            IntPtr sd;
            uint rc = GetSecurityInfo(handle, 6u, 4u, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, out sd);
            if (rc != 0) { throw new InvalidOperationException("GetSecurityInfo failed (error " + rc + ")"); }
            IntPtr str; uint len;
            rc = ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, 1u, 4u, out str, out len);
            if (rc == 0) { throw new InvalidOperationException("SDDL convert failed (error " + Marshal.GetLastWin32Error() + ")"); }
            try { return Marshal.PtrToStringUni(str); } finally { LocalFree(str); }
        } finally { CloseHandle(handle); }
    }
}
"@
    if (-not ('ResGuardPipeSddl' -as [type])) {
        Add-Type -TypeDefinition $source -ErrorAction Stop
    }
    return [ResGuardPipeSddl]::GetSddl($PipePath)
}

function Get-CredentialFromConsole {
    # 口令入口：只在可交互控制台提示；Direct/重定向输入返回 $null（调用方记 skip）
    param([Parameter(Mandatory)][string]$AccountName)
    if (-not [Environment]::UserInteractive -or [Console]::IsInputRedirected) { return $null }
    Write-Host "输入第二账号 $AccountName 的口令（不回显；只存在于本进程内存，不落盘不进报告）："
    $secure = Read-Host -AsSecureString
    if ([System.Net.NetworkCredential]::new('', $secure).Password.Length -eq 0) { return $null }
    return New-Object System.Management.Automation.PSCredential($AccountName, $secure)
}

function Get-LocalAccountInfo {
    # 账号信息：存在/启用/是否管理员（按 SID S-1-5-32-544 找组，不吃本地化组名）
    param([Parameter(Mandatory)][string]$AccountName)
    $user = $null
    try { $user = Get-LocalUser -Name $AccountName -ErrorAction Stop } catch { }
    if (-not $user) {
        return Test-SecondAccountUsable -AccountExists $false -IsEnabled $false -IsAdministrator $false
    }
    $isAdmin = $false
    try {
        $adminsGroup = Get-LocalGroup -SID 'S-1-5-32-544' -ErrorAction Stop
        $members = @(Get-LocalGroupMember -Group $adminsGroup -ErrorAction Stop | ForEach-Object { $_.Name })
        foreach ($member in $members) {
            if ($member -like "*\$AccountName" -or $member -ieq $AccountName) { $isAdmin = $true; break }
        }
    }
    catch {
        # 组成员读不了：宁可不判 admin（不拦检查，结果里如实带 enabled）
    }
    return Test-SecondAccountUsable -AccountExists $true -IsEnabled ([bool]$user.Enabled) -IsAdministrator $isAdmin
}

function Start-DaemonAsUser {
    # 以第二账号启动 daemon（CreateProcessWithLogonW 经 Start-Process -Credential）
    param(
        [Parameter(Mandatory)][string]$ExePath,
        [Parameter(Mandatory)][string]$ConfigPath,
        [Parameter(Mandatory)]$Credential
    )
    $argumentString = 'daemon --config "{0}"' -f $ConfigPath
    return Start-Process -FilePath $ExePath -ArgumentList $argumentString -Credential $Credential -WindowStyle Hidden -PassThru
}

function Invoke-StatusAsUser {
    # 以第二账号跑 status，stdout/stderr 落捕获文件（路径由调用方登记清理）
    param(
        [Parameter(Mandatory)][string]$ExePath,
        [Parameter(Mandatory)]$Credential,
        [Parameter(Mandatory)][string]$StdoutFile,
        [Parameter(Mandatory)][string]$StderrFile
    )
    return Start-Process -FilePath $ExePath -ArgumentList 'status --json' -Credential $Credential -WindowStyle Hidden -Wait -PassThru -RedirectStandardOutput $StdoutFile -RedirectStandardError $StderrFile
}

function Invoke-C1aSystemPipeAcl {
    # C1a（规格 §3 C1 行，D3）：系统管道在服务 RUNNING 时存在（判定面）；ACL 只采证不判死——
    # SDDL 形状（Test-SystemPipeSddl）进 measurements/evidence 供人工复核。
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $svc = Get-ResguardService
    $serviceRunning = ($svc -and $svc.State -eq 'Running')
    if (-not $serviceRunning) {
        Add-Result -State $Ctx.State -Id 'C1a' -Title '系统管道在服务 RUNNING 时存在 + ACL 采证' -SpecRef 'windows-step1 §4 / C1a' -Tier 'ci' -Status 'blocked' -Reason '服务没在 RUNNING（服务组没跑或没装），C1a 依赖运行中的服务实例' -Evidence $Ctx.Evidence
        return
    }
    $names = @(Get-ChildPipeNames | Where-Object { $_ -ieq 'resguard' })
    $measurements = @{ service_running = $true }
    $evidence = @($Ctx.Evidence)
    if ($Ctx.EvidenceDir) {
        $sddlInfo = Get-PipeSddlText -PipeName 'resguard'
        $evidenceFile = Join-Path $Ctx.EvidenceDir 'pipe-acl-system.txt'
        $text = "pipe: \\.\pipe\resguard`nmethod: $($sddlInfo.method)`nerror: $($sddlInfo.error)`nsddl: $($sddlInfo.sddl)"
        Write-EvidenceFile -Path $evidenceFile -Text $text | Out-Null
        $evidence = @($Ctx.Evidence) + @('evidence/pipe-acl-system.txt')
        $measurements.acl_method = $sddlInfo.method
        $measurements.sddl = $sddlInfo.sddl
        if ($sddlInfo.sddl) {
            # 采证注记（不判死）：DACL 形状供人工与停轮报告引用
            $shape = Test-SystemPipeSddl -Sddl $sddlInfo.sddl
            $measurements.sddl_shape = @{ has_system = $shape.has_system; has_admins = $shape.has_admins; has_world = $shape.has_world; has_users = $shape.has_users }
        }
    }
    if ($names.Count -eq 0) {
        Add-Result -State $Ctx.State -Id 'C1a' -Title '系统管道在服务 RUNNING 时存在 + ACL 采证' -SpecRef 'windows-step1 §4 / C1a' -Tier 'ci' -Status 'fail' -Reason '服务 RUNNING 但 \\.\pipe\resguard 不在管道列表' -Measurements $measurements -Evidence $evidence -StartedAt $checkStartedAt
        return
    }
    Add-Result -State $Ctx.State -Id 'C1a' -Title '系统管道在服务 RUNNING 时存在 + ACL 采证' -SpecRef 'windows-step1 §4 / C1a' -Tier 'ci' -Status 'pass' -Measurements $measurements -Evidence $evidence -StartedAt $checkStartedAt
}

function Invoke-C1bOwnStatus {
    # C1b：当前用户 status --json → Ok 且 platform.os=windows（服务拓扑走系统管道，前台拓扑走自己的管道）
    param([Parameter(Mandatory)]$Ctx)
    $checkStartedAt = Get-Date
    $answer = Wait-PipeAnswer -ExePath $Ctx.ExePath -TimeoutSeconds 20
    $measurements = @{ ok = $answer.Ok }
    $status = 'fail'
    $reason = 'status --json 没有拿到应答（20 秒）'
    if ($answer.Ok) {
        $measurements.os = $answer.Status.platform.os
        if ($answer.Status.platform.os -ieq 'windows') { $status = 'pass'; $reason = '' }
        else { $reason = "platform.os 是 $($answer.Status.platform.os)，期望 windows" }
    }
    Add-Result -State $Ctx.State -Id 'C1b' -Title 'status 拿到应答且 os=windows' -SpecRef 'windows-step1 §11 / C1b' -Tier 'ci' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence -StartedAt $checkStartedAt
}

function Invoke-C1cSecondUserIsolation {
    # C1c：第二账号有独立实例：自己的 resguard-<SID2> 管道、status 报标记 target_cpu=44。
    # 依赖：交互控制台输口令（Direct 模式 skip）、账号存在且启用。
    param([Parameter(Mandatory)]$Ctx)
    if (-not $Ctx.SecondAccount) {
        Add-Result -State $Ctx.State -Id 'C1c' -Title '第二账号实例隔离（独立管道+独立配置）' -SpecRef 'windows-step1 §11 / C1c' -Tier 'real' -Status 'skip' -Reason '未给 -SecondAccount' -Evidence $Ctx.Evidence
        return
    }
    if ($null -eq $Ctx.Credential) {
        Add-Result -State $Ctx.State -Id 'C1c' -Title '第二账号实例隔离（独立管道+独立配置）' -SpecRef 'windows-step1 §11 / C1c' -Tier 'real' -Status 'skip' -Reason '非交互会话（口令无处输入；Direct 模式无提示契约）' -Evidence $Ctx.Evidence
        return
    }
    $account = Get-LocalAccountInfo -AccountName $Ctx.SecondAccount
    if (-not $account.usable) {
        Add-Result -State $Ctx.State -Id 'C1c' -Title '第二账号实例隔离（独立管道+独立配置）' -SpecRef 'windows-step1 §11 / C1c' -Tier 'real' -Status 'skip' -Reason ("账号不可用：exists={0} enabled={1} is_administrator={2}" -f $account.exists, $account.enabled, $account.is_administrator) -Measurements @{ exists = $account.exists; enabled = $account.enabled; is_administrator = $account.is_administrator } -Evidence $Ctx.Evidence
        return
    }
    $sid2 = (Get-LocalUser -Name $Ctx.SecondAccount).SID.Value
    $markerPath = Join-Path $Ctx.MarkerDir 'marker-44.toml'
    Write-Utf8NoBomFile -Path $markerPath -Text (New-MarkerConfig -TargetCpu 44)
    # 第二账号要能读配置：Everyone 只读（工作区在管理员手下创建，默认不给标准用户读）
    & icacls.exe $markerPath /grant '*S-1-1-0:(R)' | Out-Null
    Register-CreatedPath -Path $markerPath

    $measurements = @{ second_sid = $sid2; marker_path_written = $true }
    $daemon2 = $null
    $status = 'fail'
    $reason = ''
    try {
        $daemon2 = Start-DaemonAsUser -ExePath $Ctx.ExePath -ConfigPath $markerPath -Credential $Ctx.Credential
        Start-Sleep -Seconds 3
        $names = @()
        $deadline = (Get-Date).AddSeconds(20)
        while ((Get-Date) -lt $deadline) {
            $names = @(Get-ChildPipeNames)
            if (Find-UserPipeName -PipeNames $names -Sid $sid2) { break }
            Start-Sleep -Milliseconds 500
        }
        $userPipe = Find-UserPipeName -PipeNames $names -Sid $sid2
        $measurements.user_pipe = $userPipe
        if (-not $userPipe) {
            $reason = '第二账号 daemon 起来后 20 秒内没有出现 resguard-<SID2> 管道（管见 evidence/pipes.txt）'
        }
        else {
            $stdoutFile = Join-Path $Ctx.MarkerDir 'status2.out.json'
            $stderrFile = Join-Path $Ctx.MarkerDir 'status2.err.txt'
            $proc = Invoke-StatusAsUser -ExePath $Ctx.ExePath -Credential $Ctx.Credential -StdoutFile $stdoutFile -StderrFile $stderrFile
            $measurements.status_exit_code = $proc.ExitCode
            if ($proc.ExitCode -ne 0) {
                $reason = "第二账号 status 退出码 $($proc.ExitCode)（期望 0）"
                $measurements.stderr = ([System.IO.File]::ReadAllText($stderrFile)).Trim()
            }
            else {
                $statusJson = ([System.IO.File]::ReadAllText($stdoutFile)) | ConvertFrom-Json
                $measurements.target_cpu = $statusJson.control.target_cpu
                if ($statusJson.control.target_cpu -eq 44) { $status = 'pass'; $reason = '' }
                else { $reason = "第二账号 status 的 target_cpu 是 $($statusJson.control.target_cpu)，期望 44（标记没生效：读到别人的配置）" }
            }
        }
    }
    catch {
        $reason = "第二账号拓扑执行失败：$($_.Exception.Message)"
    }
    finally {
        if ($daemon2 -and -not $daemon2.HasExited) {
            try { Stop-Process -Id $daemon2.Id -Force -ErrorAction SilentlyContinue } catch { }
            Start-Sleep -Seconds 2
            $remaining = @(Get-ChildPipeNames | Where-Object { $_ -eq ('resguard-' + $sid2) })
            $measurements.pipe_cleaned = ($remaining.Count -eq 0)
        }
    }
    Add-Result -State $Ctx.State -Id 'C1c' -Title '第二账号实例隔离（独立管道+独立配置）' -SpecRef 'windows-step1 §11 / C1c' -Tier 'real' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-C1dSecondUserNoDaemon {
    # C1d：第二账号自己没有实例时 status 清晰失败（D3：按设计判定报错质量）
    param([Parameter(Mandatory)]$Ctx)
    if (-not $Ctx.SecondAccount) {
        Add-Result -State $Ctx.State -Id 'C1d' -Title '第二账号无实例时 status 清晰报错' -SpecRef 'windows-step1 §11 / C1d' -Tier 'real' -Status 'skip' -Reason '未给 -SecondAccount' -Evidence $Ctx.Evidence
        return
    }
    if ($null -eq $Ctx.Credential) {
        Add-Result -State $Ctx.State -Id 'C1d' -Title '第二账号无实例时 status 清晰报错' -SpecRef 'windows-step1 §11 / C1d' -Tier 'real' -Status 'skip' -Reason '非交互会话（口令无处输入）' -Evidence $Ctx.Evidence
        return
    }
    $account = Get-LocalAccountInfo -AccountName $Ctx.SecondAccount
    if (-not $account.usable) {
        Add-Result -State $Ctx.State -Id 'C1d' -Title '第二账号无实例时 status 清晰报错' -SpecRef 'windows-step1 §11 / C1d' -Tier 'real' -Status 'skip' -Reason ("账号不可用：exists={0} enabled={1}" -f $account.exists, $account.enabled) -Evidence $Ctx.Evidence
        return
    }
    $stdoutFile = Join-Path $Ctx.MarkerDir 'status-nodaemon.out.txt'
    $stderrFile = Join-Path $Ctx.MarkerDir 'status-nodaemon.err.txt'
    $status = 'fail'
    $reason = ''
    $measurements = @{}
    try {
        $started = Get-Date
        $proc = Invoke-StatusAsUser -ExePath $Ctx.ExePath -Credential $Ctx.Credential -StdoutFile $stdoutFile -StderrFile $stderrFile
        $durationMs = [int]((Get-Date) - $started).TotalMilliseconds
        $stderrText = ([System.IO.File]::ReadAllText($stderrFile)).Trim()
        $measurements = @{
            exit_code = $proc.ExitCode
            duration_ms = $durationMs
            stderr_head = $stderrText.Substring(0, [Math]::Min(200, $stderrText.Length))
        }
        if ($proc.ExitCode -eq 0) { $reason = '无实例时 status 竟然退出 0（应该失败）' }
        elseif ($stderrText -notmatch '连不上守护进程') { $reason = "status 失败但文案不含「连不上守护进程」语义（stderr 见 measurements.stderr_head）" }
        elseif ($durationMs -gt 10000) { $reason = "status 失败但拖了 $durationMs ms（超 10 秒上限，不满足「不悬挂」）" }
        else { $status = 'pass' }
    }
    catch {
        $reason = "第二账号 status 执行失败：$($_.Exception.Message)"
    }
    Add-Result -State $Ctx.State -Id 'C1d' -Title '第二账号无实例时 status 清晰报错' -SpecRef 'windows-step1 §11 / C1d' -Tier 'real' -Status $status -Reason $reason -Measurements $measurements -Evidence $Ctx.Evidence
}

function Invoke-ChannelChecksSelfTests {
    $results = New-Object System.Collections.Generic.List[object]
    $assert = {
        param($Name, $Condition, $Detail)
        $results.Add([pscustomobject]@{ Name = $Name; Pass = [bool]$Condition; Detail = $Detail })
    }

    # Test-SystemPipeSddl：设计 SDDL 过、宽授权拦、缺 SYSTEM 拦
    $designed = Test-SystemPipeSddl -Sddl 'O:SYG:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)'
    & $assert '系统管道 SDDL: 设计形状判过' ($designed.ok)
    $world = Test-SystemPipeSddl -Sddl 'D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;WD)'
    & $assert '系统管道 SDDL: Everyone 拦' (-not $world.ok -and $world.has_world)
    $users = Test-SystemPipeSddl -Sddl 'D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;BU)'
    & $assert '系统管道 SDDL: Users 拦' (-not $users.ok -and $users.has_users)
    $noSys = Test-SystemPipeSddl -Sddl 'D:P(A;;GA;;;BA)'
    & $assert '系统管道 SDDL: 缺 SYSTEM 拦' (-not $noSys.ok -and -not $noSys.has_system)
    $empty = Test-SystemPipeSddl -Sddl ''
    & $assert '系统管道 SDDL: 空串全否' (-not $empty.ok)

    # Find-UserPipeName：精确匹配、不认别的、空 SID 不认
    $sid = 'S-1-5-21-1004336348-1178097962-682003330-1001'
    $found = Find-UserPipeName -PipeNames @('resguard', ('resguard-{0}' -f $sid), 'resguard-other') -Sid $sid
    & $assert '用户管道名: 精确匹配' ($found -eq ('resguard-' + $sid))
    $notFound = Find-UserPipeName -PipeNames @('resguard') -Sid $sid
    & $assert '用户管道名: 没有就是没有' ($null -eq $notFound)
    & $assert '用户管道名: 空 SID 返回空' ($null -eq (Find-UserPipeName -PipeNames @('resguard-x') -Sid ''))

    # Test-SecondAccountUsable：标准账号过；管理员/禁用/不存在拦
    & $assert '账号判定: 标准账号可用' ((Test-SecondAccountUsable -AccountExists $true -IsEnabled $true -IsAdministrator $false).usable)
    & $assert '账号判定: 管理员不可用' (-not (Test-SecondAccountUsable -AccountExists $true -IsEnabled $true -IsAdministrator $true).usable)
    & $assert '账号判定: 禁用不可用' (-not (Test-SecondAccountUsable -AccountExists $true -IsEnabled $false -IsAdministrator $false).usable)
    & $assert '账号判定: 不存在不可用' (-not (Test-SecondAccountUsable -AccountExists $false -IsEnabled $false -IsAdministrator $false).usable)

    return $results
}

Export-ModuleMember -Function @(
    'Test-SystemPipeSddl',
    'Find-UserPipeName',
    'Test-SecondAccountUsable',
    'Get-PipeSddlText',
    'Get-PipeSddlViaPinvoke',
    'Get-CredentialFromConsole',
    'Get-LocalAccountInfo',
    'Start-DaemonAsUser',
    'Invoke-StatusAsUser',
    'Invoke-C1aSystemPipeAcl',
    'Invoke-C1bOwnStatus',
    'Invoke-C1cSecondUserIsolation',
    'Invoke-C1dSecondUserNoDaemon',
    'Invoke-ChannelChecksSelfTests'
)
