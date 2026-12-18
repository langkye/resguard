# SelfTest 运行器：导入同目录下全部模块，逐模块调用 Invoke-*SelfTests 入口。
# 全绿把 0 当返回值给出；任一红打印 FAIL 并把 1 当返回值（verify.ps1 捕获后决定进程退出码）。
# 注意：本文件就在 lib/ 里，$PSScriptRoot 即模块目录——不能再 Join 'lib'（首轮 CI 抓到）。
# Import-Module 在 5.1 没有 -Path：路径走位置参数（第二轮 CI 抓到）。
# 不用 exit：5.1 里子脚本的 exit 只退自己、控制权返回调用方——返回值化才拿得到结果码（第四轮 CI 抓到）。
# 不卸载模块：自测是独立进程，-Force 重复导入已幂等（Remove-Module 的参数面不赌）。
Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$libDir = $PSScriptRoot
$totalPass = 0
$totalFail = 0
$failedNames = New-Object System.Collections.Generic.List[string]

foreach ($moduleFile in (Get-ChildItem -Path $libDir -Filter '*.psm1' | Sort-Object Name)) {
    $module = Import-Module $moduleFile.FullName -PassThru -Force -DisableNameChecking
    $entryPoints = @($module.ExportedCommands.Keys | Where-Object { $_ -like 'Invoke-*SelfTests' } | Sort-Object)
    foreach ($entryPoint in $entryPoints) {
        try {
            foreach ($result in (& $entryPoint)) {
                if ($result.Pass) {
                    $totalPass++
                }
                else {
                    $totalFail++
                    $failedNames.Add($result.Name)
                    Write-Host ("FAIL  {0}" -f $result.Name)
                    if ($result.PSObject.Properties['Detail'] -and $result.Detail) {
                        Write-Host ("      {0}" -f $result.Detail)
                    }
                }
            }
        }
        catch {
            # 异常同样计红：打出出错位置与调用栈，再继续跑后面的入口。此前遇异常一声不响地中止，
            # 只剩一行归到 verify.ps1 的报错、没有文件行号（run 50324907240/50328219654 两次定位全靠猜）
            $totalFail++
            $failedNames.Add(("{0} 抛异常" -f $entryPoint))
            Write-Host ("FAIL  {0} 抛异常：{1}" -f $entryPoint, $_.Exception.Message)
            if ($_.InvocationInfo -and $_.InvocationInfo.PositionMessage) {
                Write-Host ("      {0}" -f ($_.InvocationInfo.PositionMessage -replace "`r?`n", ' '))
            }
            if ($_.ScriptStackTrace) {
                Write-Host ("      {0}" -f ($_.ScriptStackTrace -replace "`r?`n", ' | '))
            }
            $inner = $_.Exception.InnerException
            while ($inner) {
                Write-Host ("      inner: {0}: {1}" -f $inner.GetType().FullName, $inner.Message)
                $inner = $inner.InnerException
            }
        }
    }
}

Write-Host ("selftest: pass={0} fail={1}" -f $totalPass, $totalFail)
if ($totalFail -gt 0) { return 1 }
return 0
