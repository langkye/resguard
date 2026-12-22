# Windows 真机验证程序 实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `scripts/windows-verify/` PowerShell 5.1 验证程序：一次运行产出 report.json/report.md/evidence/manual-checks.md，逐条映射 windows-step1 规格 §11 真机清单；CI windows 作业跑 `-SelfTest` + ci-tier 冒烟并上传样例报告。

**Architecture:** 入口 `verify.ps1` 编排；`lib/` 五个模块各司其职（Report 结果模型 / Windows 环境探针 / Resguard 被测物驱动 / Harness 生命周期与清理 / Checks-* 检查组）。纯函数进 `-SelfTest`；Windows 运行期行为靠 CI 冒烟（5.1）验证——本机（macOS）无 PowerShell，脚本无本地内循环（D10 已述）。

**Tech Stack:** PowerShell 5.1（`powershell.exe`，非 pwsh）；系统自带 cmdlet：`Get-CimInstance`/`Get-WinEvent`/`Get-Acl`/`Get-FileHash`/`Compress-Archive`/`Read-Host -AsSecureString`；零第三方依赖。

**规格：** [2026-12-18-windows-verify-harness-design.md](../specs/2026-12-18-windows-verify-harness-design.md)（下称「规格」）；检查项/判据/参数以规格 §2–§3 为准，D1–D10 裁定结果回填规格。

**执行约定：**
- 编码：所有 `.ps1`/`.psm1` **UTF-8 with BOM**（5.1 中文安全）；只用 5.1 语法子集（无 `??`、无三元、无 `-AsHashtable`；错误用 `try/catch` + `$ErrorActionPreference='Stop'` 局部化）。
- 每任务：先写 SelfTest 断言（红）→ 实现（绿）→ `-SelfTest` 全绿 → 提交。Windows 运行期红绿在 CI（每轮 ~13 分钟）；**本机没有 PowerShell，不盲试运行期行为，一切以 CI 冒烟为准**。
- 每任务一提交，`<type>: <description>`，无署名行。
- 收尾门见 Task 9。

---

### Task 1: 骨架 + Report.psm1（结果模型、verdict、截断、渲染）

**Files:**
- Create: `scripts/windows-verify/verify.ps1`（本任务只放参数解析与 `-SelfTest` 分派骨架）
- Create: `scripts/windows-verify/lib/Report.psm1`
- Create: `scripts/windows-verify/lib/SelfTest.ps1`（自测运行器：跑所有 `Test-` 前缀函数、计数、非零退出）

- [ ] **Step 1: 写自测（红）** —— `SelfTest.ps1` 里注册以下断言（全部先于实现写）：

```powershell
# SelfTest.ps1 的断言样例（完整集合在实现时逐条落）
Assert -Name 'verdict: any fail => fail' { (Get-Verdict @('pass','fail','pass')) -eq 'fail' }
Assert -Name 'verdict: all pass => pass' { (Get-Verdict @('pass','pass')) -eq 'pass' }
Assert -Name 'verdict: pass + skips => pass_with_skips' { (Get-Verdict @('pass','skip','blocked')) -eq 'pass_with_skips' }
Assert -Name 'verdict: nothing passed => inconclusive' { (Get-Verdict @('skip','blocked')) -eq 'inconclusive' }
Assert -Name 'skip/blockled require reason' {
    try { Add-Result -Id 'C9' -Title 'x' -Tier 'ci' -Status 'skip' -Reason '' ; $false }
    catch { $true }
}
Assert -Name 'counter formula: idle inv timer' {
    (Get-CpuBusyPercent -RawPrev 900 -RawCur 800 -BasePrev 1000 -BaseCur 2000) -eq 90.0
}
Assert -Name 'truncation: head 256KB and index flag' {
    $r = Write-EvidenceFile -Path (Join-Path $env:TEMP 'st.log') -Text ('x' * 300000)
    $r.Truncated -eq $true -and $r.Bytes -eq 300000
}
```

- [ ] **Step 2: 跑自测确认失败** —— `powershell.exe -NoProfile -File .../SelfTest.ps1`（CI 或跳过：本机无 PowerShell，此步与后续运行期步骤在 CI 完成红绿；本任务在本机只写代码，**红绿证据以 CI 该任务的作业日志为准**，如实记录）。
- [ ] **Step 3: 实现 Report.psm1** —— 导出：`New-ReportState`、`Add-Result`（status ∈ pass/fail/skip/blocked；skip/blocked 强制非空 reason；measurements hashtable）、`Get-Verdict`（规格 §4.2 推导）、`Write-EvidenceFile`（UTF-8、头 256 KB 截断、返回 `{File,Bytes,Truncated}`）、`Save-ReportJson`（`ConvertTo-Json -Depth 10`）、`Save-ReportMd`（规格 §4.5 结构）、`Save-ManualChecksMd`。
- [ ] **Step 4: verify.ps1 骨架** —— 参数块（规格 §2 全表）、`-SelfTest` 分派、缺省 OutputDir 时间戳。
- [ ] **Step 5: 提交** —— `feat: 验证程序骨架与结果模型（SelfTest 先行）`

### Task 2: Windows.psm1（环境指纹与被测物指纹）

**Files:**
- Create: `scripts/windows-verify/lib/Windows.psm1`
- Modify: `scripts/windows-verify/lib/SelfTest.ps1`

- [ ] **Step 1: 自测（红）**：`Get-OsFingerprint` 结构断言（CIM 取数与整形分层，**整形层纯函数可测**——`Format-OsFingerprint -Caption 'Microsoft Windows 10 Pro' -Version '10.0.19045' -BuildNumber '19045'` → `{version:'10.0.19045', build:19045}`）；`Get-CommitFromSidecar` 解析三行格式（sha256/commit/run）的纯函数测试（含坏行容忍）；`Resolve-CommitSource` 优先级 sidecar→parameter→none。
- [ ] **Step 2: 实现**：`Test-IsAdmin`（`[Security.Principal.WindowsPrincipal]`+`Administrator` SID）、`Get-SessionInfo`（SessionId/UserInteractive/交互控制台判断 `Console::IsInputRedirected`）、`Get-PowerShellVersion`、`Get-OsFingerprint`（`Win32_OperatingSystem` + UBR 注册表）、`Get-ExeSha256`（`Get-FileHash`）、`Invoke-VersionProbe`（跑 `resguard version`）、sidecar 三函数。
- [ ] **Step 3: 提交** —— `feat: 环境与被测物指纹（C0 组纯函数先行）`

### Task 3: Resguard.psm1 + Harness.psm1（被测物驱动、生命周期助手、清理不变量）

**Files:**
- Create: `scripts/windows-verify/lib/Resguard.psm1`
- Create: `scripts/windows-verify/lib/Harness.psm1`
- Modify: `lib/SelfTest.ps1`

- [ ] **Step 1: 自测（红）**：`Wait-PipeAnswer` 的有界重试参数表（合成 clock 打桩：传入 `-Deadline <datetime>` 与 `-Probe <scriptblock>` 假探针）；`Read-StatusJson` 对样例 StatusResponse 文本的解析断言（`platform.os=='windows'`、`control.target_cpu` 数值化）；`New-HarnessConfig` 生成文本的**平台规则断言**（两开关显式 false、http 段在场、store 段无 path——Windows 平台规则：开关不显式 false 即默认启用而拒启，写进断言防回归）；`Cleanup-Registry` 只含自己登记的路径（登记→清理→断言列表）。
- [ ] **Step 2: 实现 Resguard.psm1**：`Invoke-Resguard`（`& $Exe @args`，捕获 exit/stdout/stderr 到对象，超时轮询+kill）、`Read-StatusJson`、`Wait-PipeAnswer`（复用 `Invoke-Resguard status` 直到成功或超时）、`Invoke-HttpApi`（`Invoke-WebRequest http://127.0.0.1:<port>/...`，禁代理）。
- [ ] **Step 3: 实现 Harness.psm1**：`New-HarnessWorkspace`（临时目录+manual-config 文本）、`Register-CreatedPath` / `Cleanup-Registry`（`finally` 恒调；只删登记项）、`Assert-NoExistingService`（C2 护栏）、`Start-ForegroundDaemon`（重定向 stderr 到 evidence、PassThru）、`Stop-Daemon`（`Stop-Process`；跨账号进程终止失败如实记录）。
- [ ] **Step 4: 提交** —— `feat: 被测物驱动与生命周期助手（清理不变量入模型）`

### Task 4: Checks.Service.psm1（C2 组）

**Files:**
- Create: `scripts/windows-verify/lib/Checks.Service.psm1`
- Modify: `lib/SelfTest.ps1`

- [ ] **Step 1: 自测（红）**：`Get-ServiceExpectation` 纯函数——输入 `Win32_Service` 合成对象（PathName/StartMode/StartName 合成值），断言 C2a 四项判据的布尔结果；`Test-EventMessageClean` 语言中立判据（合成 EventLogRecord：`Message` 含「找不到...描述」噪声时 false、`Message==Properties[0]` 时 true）；`Test-BootConditions` 三条件纯函数（合成 LastBootUpTime/进程启动时刻）。
- [ ] **Step 2: 实现**：规格 §3 C2a–C2j 逐条函数 `Invoke-CheckC2a ... Invoke-CheckC2j`；C2f 写回前后文件哈希；C2i 杀进程→等新 PID（有界 30 秒）；每条 fail 调 `Collect-ServiceEvidence`（规格 §4.3 清单）；C2j 只在 `-BootCheck` 模式跑。
- [ ] **Step 3: 提交** —— `feat: 服务生命周期检查组（C2a–C2j）`

### Task 5: Checks.Channel.psm1（C1 组）

**Files:**
- Create: `scripts/windows-verify/lib/Checks.Channel.psm1`
- Create: `scripts/windows-verify/README.md`（提权前审计说明：§11 行为清单 + 隐私边界 + 用法）
- Modify: `lib/SelfTest.ps1`

- [ ] **Step 1: 自测（红）**：`Find-UserPipeName` 纯函数——给定管道名列表与 SID 断言匹配（`resguard-S-1-5-21-...-1001` 命中、前缀误配不命中）；`Get-CredentialFromConsole` 的**无提示检测**（`-NoConsole` 注入模式返回 $null 而非提示——口令永不经参数/环境）。
- [ ] **Step 2: 实现**：C1a（管道枚举 `[IO.Directory]::GetFiles('\\.\pipe\')` + ACL 采证函数 `Get-PipeAclText`——内部 try Get-Acl，失败转 P/Invoke 备选并记 evidence）；C1b（`status --json` 判据）；C1c/C1d（`Start-Process -Credential`、标记 target_cpu=44、跨账号停止）；C1e 不实现（manual_checks 条目生成在 Task 8）。
- [ ] **Step 3: 提交** —— `feat: 跨会话管道检查组（C1）与提权审计说明`

### Task 6: Checks.Sampling.psm1（C3 组）

**Files:**
- Create: `scripts/windows-verify/lib/Checks.Sampling.psm1`
- Modify: `lib/SelfTest.ps1`

- [ ] **Step 1: 自测（红）**：CPU 差分公式（Task 1 已有）扩展：基为 0/负增量/时钟回退三防御断言；`Get-WindowSamples` 纯函数——给定（ts,cpu_total）序列与窗口边界，断言只取 `[from+1s, to]` 的样本；`Compare-Paired` 内存夹逼判据（合成三读数）。
- [ ] **Step 2: 实现**：`Get-RawCounterSample`（`Win32_PerfRawData_PerfOS_Processor`，整机+各核；失败→blocked 带诊断）、`Invoke-CpuComparison`（规格 §6 两阶段流程；busy-loop 进程起/收恒 finally）、`Invoke-MemoryComparison`（`Win32_OperatingSystem`）、`Invoke-PagefileComparison`（`Win32_PageFileUsage`；无→skip）；全部 measurements（原始差分、两侧均值、差值）入报告。
- [ ] **Step 3: 提交** —— `feat: 采样对照检查组（C3，系统计数器参考系）`

### Task 7: Checks.Panel.psm1 + Checks.Files.psm1（C4/C5 组）

**Files:**
- Create: `scripts/windows-verify/lib/Checks.Panel.psm1`
- Create: `scripts/windows-verify/lib/Checks.Files.psm1`
- Modify: `lib/SelfTest.ps1`

- [ ] **Step 1: 自测（红）**：C4c 资源清单抽取纯函数（从内嵌 HTML 样例提取 `<script src>`/`<link href>` 列表）；C5a 判据纯函数（应答 overridden==true 且文件哈希不变→pass 分支表）；`Get-ProgramDataConfigExpectation`（存在/不存在两分支）。
- [ ] **Step 2: 实现**：C4a/C4b/C4c（服务实例 HTTP；资源逐个 200+content-type 断言）；C5a（`[IO.File]::Open($path,'Open','Read','Read')` 占住 → `Invoke-Resguard http off` → 断言四件套 → 释放 → 再写回）；C5b（默认 store 路径存在性 + `store_degraded==false`）；C5c（不存在才做：标记 target_cpu=37、登记创建路径、结束删）；C5d（失败才跑：`schtasks /create /ru SYSTEM /sc once` → `/run` → 轮询输出文件 → `/delete`，全程 try/finally）。
- [ ] **Step 3: 提交** —— `feat: 面板与文件/账户环境检查组（C4/C5）`

### Task 8: verify.ps1 编排（报告生成、直连模式、boot 两步法）

**Files:**
- Modify: `scripts/windows-verify/verify.ps1`
- Modify: `lib/SelfTest.ps1`

- [ ] **Step 1: 自测（红）**：`Get-CheckPlan`——tier 过滤纯函数（ci 只留 ci 项、full 全留、其余 skip 带原因）；`ConvertTo-JsonlEvent` 单行 JSON 断言（无内嵌换行）；`New-ZipName`（时间戳+verdict）。
- [ ] **Step 2: 实现**：编排主流程 C0→C1→C2→C3→C4→C5（依赖链 blocked 规则）；`-BootCheck` 单项分支（只产独立小报告）；`-Mode Direct` JSONL 流；zip 打包；退出码（§4.2）；`finally` 调 `Cleanup-Registry`。
- [ ] **Step 3: 提交** —— `feat: 验证程序编排与产物（报告/直连流/zip）`

### Task 9: CI 集成 + 文档同步 + 收尾门

**Files:**
- Modify: `.github/workflows/ci.yml`（windows 作业）
- Modify: `docs/DEVELOPMENT.md`（Windows 节追加「真机验证程序」用法）、`docs/README.md`（导航行已加，状态改「已复核放行并实现」）

- [ ] **Step 1: ci.yml windows 作业**（在 build 步后追加）：

```yaml
      - name: 写被测物指纹 sidecar
        shell: pwsh
        run: |
          $h = (Get-FileHash target/release/resguard-windows-amd64.exe -Algorithm SHA256).Hash.ToLower()
          "sha256 $h`ncommit $env:GITHUB_SHA`nrun $env:GITHUB_RUN_ID" |
            Set-Content target/release/resguard-windows-amd64.sha256 -NoNewline
      - name: 验证程序自测（PowerShell 5.1）
        shell: powershell   # 5.1，不是 pwsh
        run: scripts/windows-verify/verify.ps1 -SelfTest
      - name: 验证程序 ci-tier 冒烟
        shell: powershell
        run: scripts/windows-verify/verify.ps1 -Tier ci -Mode Report -Exe target/release/resguard.exe -Commit $env:GITHUB_SHA -OutputDir "$env:RUNNER_TEMP\resguard-verify"
      - name: 上传样例报告
        uses: actions/upload-artifact@v4
        with:
          name: resguard-windows-verify-report
          path: ${{ runner.temp }}/resguard-verify/
```

（exe 重命名在 build 步已有；sidecar 与 exe 一起进 `resguard-windows-amd64` artifact。确切的步名/缩进以现 ci.yml 为准，动手前先读。）
- [ ] **Step 2: 收尾门**：CI 六作业全绿（windows 作业新增自测+冒烟两步也绿）；样例报告 artifact 可下载、含 skip 标注全景；`cargo` 门照旧（fmt/clippy/musl/macOS test——脚本不进 cargo，但 lock/门照跑防误伤）。
- [ ] **Step 3: 停轮报告**：任务清单、提交号、CI 链接、SelfTest 覆盖清单、CI 上 skip/blocked 的原因清单、首轮冒烟暴露的产品问题（若有）如实列出。
- [ ] **Step 4: 提交** —— `ci: windows 作业接验证程序自测与 ci-tier 冒烟` + `docs: 真机验证程序文档同步`

---

## SelfTest 覆盖清单（CI 5.1 下全绿为门）

| 层 | 覆盖 |
|---|---|
| 结果模型 | verdict 四分支；skip/blocked 强制 reason；measurements 结构 |
| 纯计算 | CPU 计数器差分公式（含 0 基/负增量/回退防御）；窗口取样边界；内存夹逼判据 |
| 指纹 | OS 指纹整形；sidecar 解析与坏行容忍；commit 来源优先级 |
| 配置 | harness 配置平台规则断言（两开关显式 false，防默认启用拒启） |
| 编排 | tier 过滤；JSONL 单行性；boot 三条件 |

## 收尾门

- CI run 六作业全 success；windows 作业含 `-SelfTest` 与 ci-tier 冒烟两步全绿；artifact 三件（`resguard`、`resguard-windows-amd64`+sidecar、`resguard-windows-verify-report`）核对。
- `-SelfTest` 全绿（5.1）；报告 schema 与规格 §4.1 逐字段一致（自测 + 人工抽查样例）。
- 停轮报告发出后停轮——真机清单的实跑仍待用户真机（doneMeans 的最后一步）。
