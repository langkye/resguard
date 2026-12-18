# SelfTest 运行器：导入 lib 下全部模块，逐模块调用 Invoke-*SelfTests 入口。
# 全绿退出 0；任一红打印 FAIL 并退出 1（D1/D10：CI PowerShell 5.1 快速通道的执行体）。
Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$libDir = Join-Path $PSScriptRoot 'lib'
$totalPass = 0
$totalFail = 0
$failedNames = New-Object System.Collections.Generic.List[string]

foreach ($moduleFile in (Get-ChildItem -Path $libDir -Filter '*.psm1' | Sort-Object Name)) {
    $module = Import-Module -Path $moduleFile.FullName -PassThru -Force
    $entryPoints = @($module.ExportedCommands.Keys | Where-Object { $_ -like 'Invoke-*SelfTests' } | Sort-Object)
    foreach ($entryPoint in $entryPoints) {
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
    Remove-Module -ModuleInfo $module -ErrorAction SilentlyContinue
}

Write-Host ("selftest: pass={0} fail={1}" -f $totalPass, $totalFail)
if ($totalFail -gt 0) { exit 1 }
exit 0
