# Windows 移植第一步（条目 12）实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** ResGuard 守护进程在 `x86_64-pc-windows-msvc` 上以只读监控运行：采样与 Linux 同语义、命名管道本地通道、单实例互斥量、Windows 服务安装/启停/卸载，负载维持拒启（规格 [2026-12-18-windows-step1-design.md](../specs/2026-12-18-windows-step1-design.md)）。

**Architecture:** 不引入跨平台抽象 trait——按平台 sibling 模块（collector/windows.rs、load/windows.rs、daemon 各文件 `#[cfg(windows)]` 分支）。唯一重构是 `load/command.rs` 纯类型抽取。Linux/macOS 行为零回归：每个任务提交前全量 `cargo test --workspace` 必须原样通过。Windows 侧行为由 CI Windows 作业（Task 12 落地）与 `#[cfg(windows)]` 测试验证。

**Tech Stack:** Rust stable；`windows-sys 0.101` + `windows-service 0.8`（均 `[target.'cfg(windows)'.dependencies]`）；tokio 命名管道与 Windows 信号；axum 0.8.9 自实现 `Listener`；CI 新增 windows-latest 作业。

**前置约定（适用于所有任务）：**

- 命令都在仓库根下跑；shell 是 zsh。
- Mac 上 `cargo check --target x86_64-pc-windows-msvc` 需要 `rustup target add x86_64-pc-windows-msvc`（规格 D1，放行后由用户确认是否授权；未授权时该命令跳过，以 Task 12 的 Windows 作业为准）。构建脚本（libsqlite3-sys）在 Mac 交叉下未验证——check 失败于 C 构建脚本时如实记录，不算任务失败，改以 CI Windows 作业验证。
- 每个任务完成即提交，提交信息 `<type>: <描述>`，**无署名行**。
- TDD 五步中「跑测试确认失败/通过」在没有对应平台运行时（Mac 上写 Windows 代码）的场合，改为：Linux 全量测试零回归 + `cargo check --target x86_64-pc-windows-msvc`（或 CI 作业）作为本任务的红绿验证；`#[cfg(windows)]` 测试在 Windows 作业上首跑即其 RED→GREEN 记录。
- 规格里标注「实现时核实」的点（如 windows-sys 的 `Win32_System_Time` feature 名、`SYSTEM_PAGEFILE_INFORMATION` 字段单位）在对应任务实现时以 docs.rs/crate 源码核对并回填勘误（勘误记入总览计划 §11，编号从 E-103 起）。

---

### Task 1: `load/command.rs`——抽出平台无关纯类型（重构，检查步骤代替 TDD）

**Files:**
- Create: `crates/resguard-core/src/load/command.rs`
- Modify: `crates/resguard-core/src/load/mod.rs`、`crates/resguard-core/src/load/manager.rs`

- [ ] **Step 1: 建新文件，把三个纯类型从 manager.rs 原样搬过来**

`crates/resguard-core/src/load/command.rs`（内容全部来自 manager.rs 第 18–59 行，逐字搬移，包括注释；import 相应收敛）：

```rust
//! 平台无关的负载命令与结果（从 manager.rs 抽出）：
//! Linux 的 manager 与 Windows 的桩共用同一 API 面（规格 §2）。

use crate::controller::{cpu::CpuAction, memory::MemAction};

/// 回收时发现的异常退出。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadEvent {
    WorkerExited,
    /// 被 OOM 杀或异常退出。控制器的定案 M1 逻辑由此触发。
    HolderExited,
}

/// 一个 tick 的命令，取自 `ControlDecision`。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LoadCommand {
    /// 运行中的 worker 数 = ceil(D)。
    pub workers: u32,
    /// 占空比总预算 D，平摊给每个 worker。
    pub d: f32,
    /// holder 的目标持有量（字节）。`None` = 不需要 holder 进程。
    pub holder_target: Option<u64>,
}

impl LoadCommand {
    /// `holder_alive`：此刻是否有 holder 进程。
    pub fn from_decision(cpu: &CpuAction, mem: &MemAction, holder_alive: bool) -> Self {
        let holder_target = mem
            .holder_needed
            .then_some(mem.target_bytes)
            .filter(|target| *target > 0 || holder_alive);
        Self {
            workers: cpu.desired_workers,
            d: cpu.d,
            holder_target,
        }
    }
}

/// 一次 `apply` 实际发生的进程变化。调用方据此记事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Applied {
    pub spawned_workers: u32,
    pub killed_workers: u32,
    pub spawned_holder: bool,
    pub killed_holder: bool,
}
```

- [ ] **Step 2: manager.rs 删掉搬走的定义，改为 re-export（调用点零改动）**

manager.rs 原第 18–59 行（三个定义与 from_decision）删除，原位置放：

```rust
pub use super::command::{Applied, LoadCommand, LoadEvent};
```

manager.rs 顶部 `use crate::controller::{cpu::CpuAction, memory::MemAction, WorkerState};` 收敛为 `use crate::controller::WorkerState;`（CpuAction/MemAction 随类型搬走；manager.rs 的测试模块自行 `use crate::controller::{cpu::{CpuAction, Zone}, memory::MemAction};`）。

- [ ] **Step 3: mod.rs 挂上新模块**

`crates/resguard-core/src/load/mod.rs` 的模块列表按字母序加 `pub mod command;`（在 `clock` 之后、`cpu_worker` 之前）。

- [ ] **Step 4: 检查步骤——零回归验证（本任务无新行为，无新测试）**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

预期：全部通过，测试数与改动前一致（388 个 Rust 测试）。

- [ ] **Step 5: Commit**

```bash
git add crates/resguard-core/src/load/
git commit -m "refactor: load 命令与结果类型抽出为平台无关的 load/command.rs"
```

---

### Task 2: resguard-core 的 Windows 依赖 + collector 平台分发 + Windows 采样器

**Files:**
- Modify: `crates/resguard-core/Cargo.toml`、`crates/resguard-core/src/collector/mod.rs`
- Create: `crates/resguard-core/src/collector/windows.rs`

- [ ] **Step 1: Cargo.toml 加目标限定依赖**

`crates/resguard-core/Cargo.toml` 末尾追加（features 名与 docs.rs/crate/windows-sys/0.101.0/features 核对过；实现时若 `Win32_System_Time` 类名不符以 features 页为准并回填勘误）：

```toml
[target.'cfg(windows)'.dependencies]
windows-sys = { version = "0.101", features = [
    "Wdk_System_SystemInformation",
    "Win32_Foundation",
    "Win32_System_ProcessStatus",
    "Win32_System_SystemInformation",
    "Win32_System_Threading",
] }
```

- [ ] **Step 2: 写 Windows 采样器**

`crates/resguard-core/src/collector/windows.rs`。**Snapshot 的组装对照 `linux.rs` 的现有写法逐字段对齐**——Linux 侧自身 CPU 进哪个字段，Windows 就进同一字段（本进程 GetProcessTimes 的 delta）；holder 相关字段一律 0（第一步无 holder）。结构体与 stride 判定按规格 §3。

```rust
//! Windows 采集器（规格 §3）：CPU 走 NtQuerySystemInformation(SystemProcessorPerformanceInformation)，
//! 内存走 GlobalMemoryStatusEx，swap 走 SystemPageFileInformation，自身进程走 GetProcessTimes/GetProcessMemoryInfo。

use std::mem::{size_of, zeroed};
use std::ptr;

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemPageFileInformation, SystemProcessorPerformanceInformation,
};
use windows_sys::Win32::Foundation::UNICODE_STRING;
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{
    GetActiveProcessorCount, GetSystemTimes, GlobalMemoryStatusEx, MEMORYSTATUSEX,
    ALL_PROCESSOR_GROUPS,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::{Collector, ProcIds, SampleResult};
use crate::model::Snapshot;

/// WDK `SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION`（windows-sys 不含结构体，规格 §3）。
/// 每槽 stride = 48 字节（5×LARGE_INTEGER + ULONG）。若对拍测试不一致，改用
/// winternl 3 字段变体的步长重解析——判定法见规格 §3 与下方对拍测试。
#[repr(C)]
struct ProcPerfInfo {
    idle: i64,
    kernel: i64,
    user: i64,
    dpc: i64,
    interrupt: i64,
    reserved: u32,
}
const PERF_STRIDE: usize = 48;

/// WDK `SYSTEM_PAGEFILE_INFORMATION`（windows-sys 不含）。TotalSize/TotalInUse/PeakUsage
/// 单位是字节（实现时以 WDK 文档核对，必要时回填勘误）。
#[repr(C)]
struct PagefileInfo {
    next: u32,
    name: UNICODE_STRING,
    total: i64,
    used: i64,
    peak: i64,
}

pub struct WindowsCollector {
    /// 与 linux.rs 相同的 delta 状态（CpuDelta、自身进程基线）。
    // 成文时按 linux.rs 的字段结构照搬（字段名以 linux.rs 为准）
}

impl WindowsCollector {
    pub fn new() -> Self { ... }

    fn ncpu_raw() -> usize {
        // SAFETY: 参数是常量；GetActiveProcessorCount 无副作用。
        unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) as usize }
    }

    /// 一次调用取全部逻辑核（规格 §3）。返回各核 (user, kernel, idle)，单位 100ns。
    fn cpu_times(&self) -> Result<Vec<(i64, i64, i64)>, String> {
        let n = Self::ncpu_raw();
        let len = n * PERF_STRIDE;
        let mut buffer = vec![0u8; len];
        // SAFETY: buffer 是本函数刚分配的可写内存，长度与 SystemInformationLength 一致。
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessorPerformanceInformation as i32,
                buffer.as_mut_ptr() as *mut _,
                len as u32,
                ptr::null_mut(),
            )
        };
        if status < 0 {
            return Err(format!("NtQuerySystemInformation 失败：status={status:#x}"));
        }
        Ok((0..n)
            .map(|i| {
                let slot = buffer[i * PERF_STRIDE..].as_ptr() as *const ProcPerfInfo;
                // SAFETY: 槽位在缓冲区内；stride 与布局按上方常量注释。
                let info = unsafe { ptr::read_unaligned(slot) };
                (info.user, info.kernel, info.idle)
            })
            .collect())
    }
}

impl Collector for WindowsCollector {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult {
        let cores = match self.cpu_times() {
            Ok(cores) => cores,
            Err(error) => return SampleResult::Failed(error),
        };
        // 各核 busy = user + (kernel − idle)；nice/iowait/irq/softirq/steal = 0（规格 §3 对齐表）。
        // CpuTimes 构造与 CpuDelta::push 的用法与 linux.rs 逐行对齐；
        // push 返回 None（首拍/核数变化/时间未前进）→ SampleResult::Warmup。
        ...
        // 内存：GlobalMemoryStatusEx（dwLength 先置 size_of）→ total/available；
        // swap = pagefile_usage()；自身 = self_usage()。
        // 组装 Snapshot：字段映射与 linux.rs 一致，load_holder 一律 0。
        ...
    }

    fn ncpu(&self) -> usize {
        Self::ncpu_raw()
    }
}

/// 页面文件逐项累加（SystemPageFileInformation 链表遍历）；查询失败或没有页面文件 → (0, 0)（规格 §3）。
fn pagefile_usage() -> (u64, u64) { ... }

/// 本进程 CPU（GetProcessTimes 的 user+kernel，delta 基线存 self 字段）与内存（GetProcessMemoryInfo.WorkingSetSize）。
fn self_usage(&mut self) -> ... { ... }

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimes;

    #[test]
    fn per_core_sums_agree_with_get_system_times() {
        // 规格 §3 stride 判定法：两次相隔约 1 秒的采样，各核 (user+kernel−idle) 增量之和
        // 与 GetSystemTimes 同名增量之比应在 [0.98, 1.02]。
        let first = WindowsCollector::new().cpu_times().unwrap();
        let (up0, uk0, _) = system_times();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let second = WindowsCollector::new().cpu_times().unwrap();
        let (up1, uk1, _) = system_times();
        let core_delta: i64 = second
            .iter()
            .zip(&first)
            .map(|(s, f)| (s.0 - f.0) + (s.1 - f.1) - (s.2 - f.2))
            .sum();
        let sys_delta = (up1 - up0) + (uk1 - uk0);
        let ratio = core_delta as f64 / sys_delta as f64;
        assert!((0.98..=1.02).contains(&ratio), "各核求和与 GetSystemTimes 对拍：{ratio}");
    }

    fn system_times() -> (i64, i64, i64) {
        let (mut idle, mut kernel, mut user) = (0i64, 0i64, 0i64);
        // SAFETY: 三个指针都指向本函数栈上的有效 i64。
        unsafe { assert_ne!(GetSystemTimes(&mut idle, &mut kernel, &mut user), 0) };
        (user, kernel, idle)
    }

    #[test]
    fn pagefile_query_never_panics_and_is_consistent() {
        let (total, used) = pagefile_usage();
        assert!(used <= total, "used {used} <= total {total}");
    }

    #[test]
    fn memory_status_gives_sane_values() {
        let mut status: MEMORYSTATUSEX = unsafe { zeroed() };
        status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        unsafe { assert_ne!(GlobalMemoryStatusEx(&mut status), 0) };
        assert!(status.ullTotalPhys > 0);
        assert!(status.ullAvailPhys <= status.ullTotalPhys);
    }

    #[test]
    fn ncpu_is_at_least_one() {
        assert!(WindowsCollector::ncpu_raw() >= 1);
    }

    #[test]
    fn first_sample_is_warmup_second_is_data() {
        let mut collector = WindowsCollector::new();
        assert!(matches!(collector.sample(&ProcIds::default(), now_ms()), SampleResult::Warmup));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(matches!(collector.sample(&ProcIds::default(), now_ms()), SampleResult::Data(_)));
    }
}
```

上面 `...` 的补全规则（成文时写实代码）：
1. **Snapshot 组装 / CpuTimes 构造 / CpuDelta 用法**：打开 `crates/resguard-core/src/collector/linux.rs`，按它的 snapshot 组装逐字段抄一遍，只换数据源；`load_holder` 一律 0。
2. **自身进程 delta**：linux.rs 的自身 CPU 基线机制照搬，数据源换 GetProcessTimes。

- [ ] **Step 3: collector/mod.rs 平台分发，移除 compile_error**

```rust
#[cfg(target_os = "windows")]
pub mod windows;
```

`platform()` 改为：

```rust
/// 当前平台的采集器。
pub fn platform() -> Box<dyn Collector> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxCollector::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacCollector::new())
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsCollector::new())
    }
}
```

（原 `#[cfg(not(any(target_os = "linux", target_os = "macos")))]` 的 `compile_error!` 分支删除。）

- [ ] **Step 4: 检查步骤——Linux 零回归 + Windows 编译**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo check --target x86_64-pc-windows-msvc -p resguard-core
```

预期：Linux 全绿；resguard-core 在 windows 目标下编译通过（Mac 上 `-sys` 构建脚本失败则如实记录并依赖 Task 12）。

- [ ] **Step 5: Commit**

```bash
git add crates/resguard-core/
git commit -m "feat: Windows 采集器（CPU/内存/页面文件/自身进程）与平台分发"
```

---

### Task 3: load 平台门控 + Windows LoadManager 桩

**Files:**
- Modify: `crates/resguard-core/src/load/mod.rs`、`crates/resguard-core/src/load/budget.rs`（若含 unix API）
- Create: `crates/resguard-core/src/load/windows.rs`

- [ ] **Step 1: mod.rs 门控（budget 预期是纯数学；若 check 暴露 unix API 就一并门控并注明原因）**

```rust
//! 负载执行（架构说明 §2 `load`）：CPU worker 的占空比预算、内存 holder、进程管理、孤儿保护。
//! 系统相关代码只在本模块与 `collector` 内。Windows 上第一步只有桩（规格 §2/§10）。

pub mod budget;
pub mod command;
#[cfg(unix)]
pub mod clock;
#[cfg(unix)]
pub mod cpu_worker;
#[cfg(unix)]
pub mod lines;
#[cfg(unix)]
pub mod manager;
#[cfg(unix)]
pub mod mem_holder;
#[cfg(unix)]
pub mod orphan;
#[cfg(unix)]
pub mod region;
#[cfg(windows)]
pub mod windows;

/// 平台入口：Linux/macOS 走真管理器；Windows 走桩（规格 §2）。
#[cfg(unix)]
pub use manager::LoadManager;
#[cfg(windows)]
pub use windows::LoadManager;
```

- [ ] **Step 2: Windows 桩，同 API 面（manager.rs 的签名逐项照抄）**

`crates/resguard-core/src/load/windows.rs`：

```rust
//! Windows 第一步的 LoadManager 桩（规格 §2/§10）：负载维持不支持，但 API 面与
//! Linux manager 完全一致——零命令成功、非零命令报错走既有「拉起失败下一拍重试」路径。

use std::io;
use std::path::PathBuf;

use super::command::{Applied, LoadCommand, LoadEvent};
use crate::collector::ProcIds;
use crate::controller::WorkerState;

pub struct LoadManager;

impl LoadManager {
    /// `program` 与 `block_size` 参数面与 Linux 一致；第一步无人使用。
    pub fn new(_program: PathBuf, _block_size: usize) -> Self {
        Self
    }

    pub fn apply(&mut self, command: &LoadCommand) -> io::Result<Applied> {
        if command.workers == 0 && command.d == 0.0 && command.holder_target.is_none() {
            Ok(Applied::default())
        } else {
            Err(io::Error::other("本平台暂不支持负载维持"))
        }
    }

    pub fn heartbeat(&mut self) {}

    pub fn reap(&mut self) -> Vec<LoadEvent> {
        Vec::new()
    }

    pub fn proc_ids(&self) -> ProcIds {
        ProcIds::default()
    }

    pub fn worker_state(&self) -> WorkerState {
        WorkerState::NONE
    }

    pub fn holder_alive(&self) -> bool {
        false
    }

    pub fn set_block_size(&mut self, _block_size: usize) {}

    pub fn shutdown(&mut self) {}
}

impl Drop for LoadManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_commands_succeed_and_nonzero_ones_are_refused() {
        let mut manager = LoadManager::new(std::env::current_exe().unwrap(), 1024);
        assert_eq!(manager.apply(&LoadCommand::default()).unwrap(), Applied::default());
        let error = manager
            .apply(&LoadCommand { workers: 1, d: 1.0, holder_target: None })
            .unwrap_err();
        assert!(error.to_string().contains("不支持负载维持"));
        assert_eq!(manager.reap(), Vec::new());
        assert!(!manager.holder_alive());
        assert_eq!(manager.proc_ids(), ProcIds::default());
        assert_eq!(manager.worker_state(), WorkerState::NONE);
        manager.set_block_size(2048);
        manager.heartbeat();
        manager.shutdown();
    }
}
```

- [ ] **Step 3: 检查步骤**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo check --target x86_64-pc-windows-msvc -p resguard-core
```

预期：Linux 全绿（manager 的既有测试原样通过）；core 在 windows 目标完整编译。

- [ ] **Step 4: Commit**

```bash
git add crates/resguard-core/src/load/
git commit -m "feat: load 模块平台门控与 Windows LoadManager 桩"
```

---

### Task 4: `timefmt::local` Windows 分支

**Files:**
- Modify: `crates/resguard/src/timefmt.rs`、`crates/resguard/Cargo.toml`

- [ ] **Step 1: Cargo.toml（resguard crate）加目标限定依赖**

```toml
[target.'cfg(windows)'.dependencies]
windows-sys = { version = "0.101", features = ["Win32_Foundation", "Win32_System_Time"] }
```

- [ ] **Step 2: local() 平台分支（既有测试 `local_time_keeps_the_shape_and_follows_the_instant` 两平台都跑，即本任务的红绿载体）**

`local` 拆成两个 cfg 版本；unix 版逐字保留现实现（libc::localtime_r），Windows 版：

```rust
/// Windows：SystemTimeToLocalTime（规格 §6）。系统给不出时退回 UTC。
#[cfg(windows)]
pub fn local(ms: i64) -> String {
    // 实现时以 windows-sys 0.101 的实际导出为准（规格 §6「实现时核实」）：
    // 直接提供 SystemTimeToLocalTime（unix 时间入口）就一步到位；
    // 否则 SystemTimeToFileTime（UTC FILETIME）→ FileTimeToSystemTime（本地 SYSTEMTIME）两步。
    let _ = ms;
    utc(ms) // 成文时替换为真实调用；两条路径失败都退回 utc(ms)
}
```

成文要点：`utc(ms)` 是兜底（与 unix 版同一语义）；`SYSTEMTIME` 的 `wYear/wMonth/wDay/wHour/wMinute/wSecond` 拼与 unix 版相同的 `{:04}-{:02}-{:02} {:02}:{:02}:{:02}` 格式。

- [ ] **Step 3: 检查步骤（既有 timefmt 测试即验收）**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test -p resguard timefmt
cargo check --target x86_64-pc-windows-msvc -p resguard
```

预期：Linux 测试通过（unix 分支未变）；windows 目标编译通过。

- [ ] **Step 4: Commit**

```bash
git add crates/resguard/Cargo.toml Cargo.lock crates/resguard/src/timefmt.rs
git commit -m "feat: timefmt 本地时间 Windows 分支（SystemTimeToLocalTime）"
```

---

### Task 5: paths.rs Windows 分支（管道名、候选、外部实例探测）

**Files:**
- Modify: `crates/resguard/src/daemon/paths.rs`、`crates/resguard/Cargo.toml`

- [ ] **Step 1: Cargo.toml（resguard crate）**

```toml
[target.'cfg(windows)'.dependencies]
windows-sys = { version = "0.101", features = [
    "Win32_Foundation",
    "Win32_Security",
    "Win32_Security_Authorization",
    "Win32_Storage_FileSystem",
    "Win32_System_Threading",
] }
```

- [ ] **Step 2: 常量与 Windows 分支函数（追加在 paths.rs 的 unix 函数之后）**

```rust
/// 测试隔离的基名覆盖（规格 §5；对齐 Unix 的 XDG_RUNTIME_DIR 注入模式）。
pub const RUNTIME_BASE_ENV: &str = "RESGUARD_RUNTIME_BASE";
/// 管道/互斥量对象的默认基名。
pub const DEFAULT_RUNTIME_BASE: &str = "resguard";
/// LocalSystem 的 SID（系统实例判定，规格 §5）。
const LOCAL_SYSTEM_SID: &str = "S-1-5-18";

#[cfg(windows)]
pub mod windows_only {
    //! Windows 的「运行时位置」：命名管道命名与探测（规格 §4/§5）。
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenUser, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::{DEFAULT_RUNTIME_BASE, LOCAL_SYSTEM_SID, RUNTIME_BASE_ENV};

    /// 对象基名：`RESGUARD_RUNTIME_BASE` 覆盖，默认 `resguard`。
    pub fn runtime_base() -> String {
        std::env::var(RUNTIME_BASE_ENV)
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_RUNTIME_BASE.to_owned())
    }

    /// 本进程令牌里的用户 SID 字符串（`S-1-5-21-…-1001`）。
    pub fn own_sid() -> Result<String, String> {
        unsafe {
            let mut token: HANDLE = 0;
            // SAFETY: GetCurrentProcess() 是伪句柄；token 由本函数收口（见下 CloseHandle）。
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err("OpenProcessToken 失败".into());
            }
            let result = sid_from_token(token);
            CloseHandle(token);
            result
        }
    }

    unsafe fn sid_from_token(token: HANDLE) -> Result<String, String> {
        let mut len = 0u32;
        // 第一次调用拿所需长度（必然「失败」）
        let _ = GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut buffer = vec![0u8; len as usize];
        // SAFETY: buffer 按 GetTokenInformation 报告的长度分配。
        if GetTokenInformation(token, TokenUser, buffer.as_mut_ptr() as *mut _, len, &mut len) == 0 {
            return Err("GetTokenInformation(TokenUser) 失败".into());
        }
        let user = buffer.as_ptr() as *const TOKEN_USER;
        let mut string: windows_sys::core::PWSTR = std::ptr::null_mut();
        // SAFETY: sid 来自刚查询的 TOKEN_USER；string 由 LocalFree 释放。
        if ConvertSidToStringSidW((*user).User.Sid, &mut string) == 0 {
            return Err("ConvertSidToStringSidW 失败".into());
        }
        let mut end = 0usize;
        while *string.add(end) != 0 {
            end += 1;
        }
        let sid = String::from_utf16(std::slice::from_raw_parts(string, end))
            .map_err(|e| format!("SID 不是合法 UTF-16：{e}"));
        LocalFree(string as _);
        sid
    }

    /// 系统实例判定：本进程令牌是 LocalSystem（规格 §5）。查询失败按用户实例（保守）。
    pub fn is_system_instance() -> bool {
        own_sid().map(|sid| sid == LOCAL_SYSTEM_SID).unwrap_or(false)
    }

    pub fn system_pipe_name() -> String {
        format!("\\\\.\\pipe\\{}", runtime_base())
    }

    pub fn user_pipe_name() -> Result<String, String> {
        Ok(format!("\\\\.\\pipe\\{}-{}", runtime_base(), own_sid()?))
    }

    /// 客户端候选：先用户实例管道，再系统实例管道（对齐 Unix client_candidates 语义）。
    pub fn client_candidates() -> Vec<PathBuf> {
        let user = user_pipe_name().ok().map(PathBuf::from);
        user.into_iter()
            .chain(std::iter::once(PathBuf::from(system_pipe_name())))
            .collect()
    }

    /// `\\.\pipe\` 目录里基名相同的其他管道（对齐 other_sockets 的探测语义）。
    pub fn other_pipes(own: &std::path::Path) -> Vec<PathBuf> {
        let prefix = format!("\\\\.\\pipe\\{}", runtime_base());
        std::fs::read_dir("\\\\.\\pipe\\")
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.to_string_lossy().starts_with(&prefix))
                    .filter(|path| path != own)
                    .collect()
            })
            .unwrap_or_default()
    }
}
```

（`TOKEN_USER.User.Sid` 字段路径与 `windows_sys::core::PWSTR` 类型名成文时以 windows-sys 0.101 源码为准。）

- [ ] **Step 3: Windows 测试（`#[cfg(windows)]`）**

```rust
#[cfg(windows)]
mod windows_tests {
    use super::windows_only;
    use super::{DEFAULT_RUNTIME_BASE, RUNTIME_BASE_ENV};

    #[test]
    fn the_base_name_follows_the_override_env() {
        std::env::set_var(RUNTIME_BASE_ENV, "resguard-test");
        assert_eq!(windows_only::runtime_base(), "resguard-test");
        std::env::remove_var(RUNTIME_BASE_ENV);
        assert_eq!(windows_only::runtime_base(), DEFAULT_RUNTIME_BASE);
    }

    #[test]
    fn pipe_names_fit_the_256_char_limit() {
        let system = windows_only::system_pipe_name();
        assert_eq!(system, "\\\\.\\pipe\\resguard");
        if let Ok(user) = windows_only::user_pipe_name() {
            assert!(user.len() <= 256, "管道名上限 256（规格 §4）：{user}");
            assert!(user.starts_with(&system));
        }
    }

    #[test]
    fn sid_query_gives_an_s_1_5_shape() {
        let sid = windows_only::own_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
    }

    #[test]
    fn candidates_put_the_user_pipe_first() {
        let candidates = windows_only::client_candidates();
        if let [user, system] = candidates[..] {
            assert_ne!(user, system, "用户管道带 SID 后缀");
            assert!(system.ends_with("resguard"));
        }
    }
}
```

- [ ] **Step 4: 检查步骤**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo check --target x86_64-pc-windows-msvc -p resguard
```

- [ ] **Step 5: Commit**

```bash
git add crates/resguard/Cargo.toml Cargo.lock crates/resguard/src/daemon/paths.rs
git commit -m "feat: paths 的 Windows 分支（管道命名、客户端候选、外部实例探测）"
```

---

### Task 6: lock.rs Windows 分支（命名互斥量）

**Files:**
- Modify: `crates/resguard/src/daemon/lock.rs`、`crates/resguard/Cargo.toml`

- [ ] **Step 1: 互斥量分支（LockError/InstanceLock 语义对齐）**

lock.rs 的 `LockError::AlreadyRunning` 文档注释补一句「Windows 上附管道名」。`InstanceLock` 平台化：

```rust
/// 持有锁的句柄。丢弃即释放锁；`socket_path()` 是之后应当绑定的路径（Unix=socket 文件、Windows=管道名）。
#[derive(Debug)]
pub struct InstanceLock {
    #[cfg(unix)]
    _file: File,
    #[cfg(windows)]
    _handle: HandleBox,
    socket_path: PathBuf,
}

/// 裸句柄的 RAII 收口：丢弃即 CloseHandle。
#[cfg(windows)]
struct HandleBox(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for HandleBox {
    fn drop(&mut self) {
        // SAFETY: 每个句柄只在这里关一次。
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}
```

Windows 分支：

```rust
/// Windows：命名互斥量做单实例保护（规格 §5）。`Global\` 前缀统一会话命名空间——
/// 服务（会话 0，默认全局命名空间）与用户会话（默认会话内）不加前缀会互不可见、双实例并存。
/// 已核实：内核对象的 Global 前缀只需特权的是文件映射与符号链接，互斥量不需要。
#[cfg(windows)]
pub fn acquire_windows() -> Result<InstanceLock, LockError> {
    use windows_sys::Win32::Foundation::{GetLastError, WAIT_ABANDONED};
    use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

    let base = paths::windows_only::runtime_base();
    let system = paths::windows_only::is_system_instance();
    let sid_part = if system {
        "system".to_owned()
    } else {
        paths::windows_only::own_sid().map_err(LockError::Io)?
    };
    let pipe = if system {
        std::path::PathBuf::from(paths::windows_only::system_pipe_name())
    } else {
        std::path::PathBuf::from(paths::windows_only::user_pipe_name().map_err(LockError::Io)?)
    };
    let mutex_name = wide(&format!("Global\\{base}-instance-{sid_part}"));
    // SAFETY: mutex_name 是本函数构造的以 NUL 结尾的宽字符串；句柄由 HandleBox 收口。
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
    if handle == 0 {
        return Err(LockError::Io(format!(
            "CreateMutexW 失败：{}",
            unsafe { GetLastError() }
        )));
    }
    // SAFETY: handle 是刚创建的互斥量句柄；0 超时 = 立即返回。
    let wait = unsafe { WaitForSingleObject(handle, 0) };
    if wait != 0 && wait != WAIT_ABANDONED {
        drop(HandleBox(handle));
        return Err(LockError::AlreadyRunning(pipe));
    }
    // WAIT_ABANDONED：持有者崩溃，内核已把所有权交给我们，视为获得（规格 §5）。
    Ok(InstanceLock { _handle: HandleBox(handle), socket_path: pipe })
}

/// str → 以 NUL 结尾的宽字符串（不含 NUL 的 Vec<u16> + as_ptr 语义：CreateMutexW 的入参要 NUL 结尾）。
#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
```

- [ ] **Step 2: Windows 测试（`#[cfg(windows)]`）**

```rust
#[cfg(windows)]
mod windows_tests {
    use super::*;
    use crate::daemon::paths::{windows_only, RUNTIME_BASE_ENV};

    #[test]
    fn the_mutex_is_exclusive_within_the_base_and_freed_on_drop() {
        std::env::set_var(RUNTIME_BASE_ENV, format!("resguard-test-{}", std::process::id()));
        let first = acquire_windows().unwrap();
        let again = acquire_windows().unwrap_err();
        assert!(matches!(again, LockError::AlreadyRunning(_)), "{again:?}");
        drop(first);
        assert!(acquire_windows().is_ok(), "句柄关闭后可以再拿");
        std::env::remove_var(RUNTIME_BASE_ENV);
    }

    #[test]
    fn the_error_carries_the_pipe_name() {
        std::env::set_var(RUNTIME_BASE_ENV, format!("resguard-test-{}", std::process::id()));
        let lock = acquire_windows().unwrap();
        let error = acquire_windows().unwrap_err();
        if let LockError::AlreadyRunning(path) = error {
            assert_eq!(path, lock.socket_path().to_path_buf(), "报告的是既有实例的管道名");
        } else {
            panic!("应为 AlreadyRunning");
        }
        drop(lock);
        std::env::remove_var(RUNTIME_BASE_ENV);
    }
}
```

- [ ] **Step 3: 检查步骤**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo check --target x86_64-pc-windows-msvc -p resguard
```

- [ ] **Step 4: Commit**

```bash
git add crates/resguard/Cargo.toml Cargo.lock crates/resguard/src/daemon/lock.rs
git commit -m "feat: 单实例锁 Windows 分支（命名互斥量，Global 前缀）"
```

---

### Task 7: http1 缓冲解析 + serve.rs 管道 listener + client.rs Windows 通道

**Files:**
- Modify: `crates/resguard-api/src/http1.rs`、`crates/resguard/src/daemon/serve.rs`、`crates/resguard/src/client.rs`、`crates/resguard/Cargo.toml`

- [ ] **Step 1: http1.rs 增加 `take_response`（TDD：先写失败测试）**

先在 http1.rs 测试模块加（RED）：

```rust
#[test]
fn a_buffered_response_is_taken_when_complete() {
    let mut buffer = message("200 OK", "hi").to_vec();
    let taken = take_response(&mut buffer).unwrap().unwrap();
    assert_eq!(taken.status, 200);
    assert_eq!(taken.body, b"hi");
    assert!(buffer.is_empty(), "已消费的字节要移除");
}

#[test]
fn an_incomplete_buffered_response_asks_for_more() {
    let full = message("200 OK", "hi");
    let mut buffer = full[..full.len() - 1].to_vec();
    assert!(take_response(&mut buffer).unwrap().is_none(), "差一个字节：不完整");
    buffer.extend_from_slice(&full[full.len() - 1..]);
    assert!(take_response(&mut buffer).unwrap().is_some());
}

#[test]
fn a_garbage_buffered_response_is_an_error_not_a_wait() {
    let mut buffer = b"not http at all\r\n\r\n".to_vec();
    assert!(take_response(&mut buffer).is_err(), "语法坏是错误，不是等待");
}
```

跑 `cargo test -p resguard-api take_response` 确认编译失败（函数不存在，RED）。

实现（GREEN）——复用内部 read_head/read_body 跑在 Cursor 上，EOF 类错误归为「不完整」，语法坏仍是错误（与 `a_truncated_or_empty_answer_is_an_error_not_an_empty_success` 同一语义的两分）：

```rust
/// 从缓冲里取一条完整应答，已消费的字节从 buffer 移除。`Ok(None)` = 还不完整，需要更多字节。
/// 与 `read_response` 同一套解析规则（内部 read_head/read_body 直接复用，跑在 Cursor 上）。
/// EOF 类错误在这里视为不完整；残缺（语法坏）仍是错误。给 Windows 管道客户端的读循环用（规格 §4）。
pub fn take_response(buffer: &mut Vec<u8>) -> io::Result<Option<Response>> {
    let mut cursor = io::Cursor::new(&buffer[..]);
    let taken = read_response(&mut cursor);
    let consumed = cursor.position() as usize;
    match taken {
        Ok(response) => {
            buffer.drain(..consumed);
            Ok(Some(response))
        }
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(error),
    }
}
```

（成文时核对 read_head/read_body 对「读到一半」实际抛的 kind：Cursor 耗尽时 `fill_buf` 返回空 → 现实现的「提前关闭」错误若不是 UnexpectedEof 而是自定义消息，则把判定收敛为「该消息即 None」；以三条测试全绿为准。）

跑 `cargo test -p resguard-api take_response` 三条全绿；再跑 `cargo test -p resguard-api` 全量，read_response 既有测试不动。

- [ ] **Step 2: serve.rs 管道 listener（Windows）**

serve.rs 追加（windows-sys features `Win32_Security`/`Win32_Security_Authorization` 已由 Task 5 加入）：

```rust
/// Windows：命名管道上服务 API（规格 §4）。axum 0.8.9 的 Listener 只有 Tcp/Unix 实现——
/// 自写适配器：accept 前先建下一个实例（官方推荐模式）。
#[cfg(windows)]
pub async fn serve_pipe(name: PathBuf, router: axum::Router) -> io::Result<()> {
    let mut listener = PipeListener::new(name)?;
    axum::serve(listener, router).await
}
```

`PipeListener` 实现 axum 的 `Listener`（trait 签名已核实：`type Io: AsyncRead + AsyncWrite + Unpin + Send + 'static; type Addr: Send; fn accept(&mut self) -> impl Future<Output = (Self::Io, Self::Addr)> + Send; fn local_addr(&self) -> io::Result<Self::Addr>;`）：

```rust
#[cfg(windows)]
struct PipeListener {
    name: PathBuf,
    /// 备用的下一个实例：accept 之间常备一个（官方推荐模式）。
    server: Option<tokio::net::windows::named_pipe::NamedPipeServer>,
    /// 首实例带 first_pipe_instance(true)：名字被占（别的实例在跑）时在创建处报错。
    first: bool,
}

#[cfg(windows)]
impl PipeListener {
    fn new(name: PathBuf) -> io::Result<Self> {
        let server = make_instance(&name, true)?;
        Ok(Self { name, server: Some(server), first: false })
    }

    /// 取出已连接的实例；没有就等连接。返回前先建好下一个实例。
    /// `connect()` 是 async，本方法因此也是 async。
    async fn take_connected(&mut self) -> (tokio::net::windows::named_pipe::NamedPipeServer, PathBuf) {
        let mut server = self.server.take().expect("accept 之间必须有实例");
        loop {
            match server.connect().await {
                Ok(()) => break,
                // ERROR_PIPE_CONNECTED(535) / ERROR_NO_DATA(232)：客户端已先连上。
                // tokio 的 connect() 通常已按已连接处理；这里防御性再认一次。
                Err(error)
                    if error.raw_os_error() == Some(535) || error.raw_os_error() == Some(232) =>
                {
                    break;
                }
                Err(error) => {
                    eprintln!("resguard: 管道实例异常（{error}），重建");
                    server = match make_instance(&self.name, false) {
                        Ok(replacement) => replacement,
                        Err(rebuild) => {
                            eprintln!("resguard: 重建管道实例失败：{rebuild}");
                            // 对齐 serve.rs 的 accept 重试语义：小睡后重试
                            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                            continue;
                        }
                    };
                }
            }
        }
        loop {
            match make_instance(&self.name, false) {
                Ok(next) => {
                    self.server = Some(next);
                    break;
                }
                Err(error) => {
                    eprintln!("resguard: 预建下一个管道实例失败：{error}");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        }
        (server, self.name.clone())
    }
}

/// axum 的 Listener 实现（trait 签名已核实：type Io/Addr + accept + local_addr）。
#[cfg(windows)]
impl axum::serve::Listener for PipeListener {
    type Io = tokio::net::windows::named_pipe::NamedPipeServer;
    type Addr = PathBuf;

    fn accept(&mut self) -> impl Future<Output = (Self::Io, Self::Addr)> + Send {
        async move { self.take_connected().await }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.name.clone())
    }
}
```

（`first_pipe_instance(true)` 只用于首个实例——`PipeListener::new` 建首实例时传 `true`，之后一律 `false`；`first` 字段不再需要，成文时以 `make_instance` 的参数为准。）

实例创建（显式 DACL，规格 §4）：

```rust
/// 建一个带显式 DACL 的管道实例（规格 §4：SDDL 白名单 + REJECT_REMOTE_CLIENTS）。
#[cfg(windows)]
fn make_instance(name: &Path, first: bool) -> io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use tokio::net::windows::named_pipe::ServerOptions;

    let sddl = sddl_for_current_instance();
    let security = sddl_attributes(&sddl)?;
    let mut options = ServerOptions::new()
        .reject_remote_clients(true)
        .max_instances(64);
    options = options.first_pipe_instance(first);
    unsafe { options.create_with_security_attributes_raw(&name.to_string_lossy(), &security) }
}

/// 本实例的 SDDL：系统实例 SYSTEM+Administrators；用户实例 owner SID+SYSTEM+Administrators（规格 §4）。
#[cfg(windows)]
fn sddl_for_current_instance() -> String {
    if paths::windows_only::is_system_instance() {
        "D:P(A;;GA;;;SY)(A;;GA;;;BA)".to_owned()
    } else {
        let sid = paths::windows_only::own_sid().expect("用户实例必须有 SID");
        format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)(A;;GA;;;BA)")
    }
}

/// SDDL → SECURITY_ATTRIBUTES 的打包字节（ConvertStringSecurityDescriptorToSecurityDescriptorW）。
#[cfg(windows)]
fn sddl_attributes(sddl: &str) -> io::Result<[u8; size_of::<SECURITY_ATTRIBUTES>()]> {
    // 成文时按 windows-sys 0.101 的 SECURITY_ATTRIBUTES 布局逐字段填：
    // nLength = size_of、lpSecurityDescriptor = 转换出的描述符指针、bInheritHandle = 0。
    // 转换失败 → io::Error::other(原因)。描述符的释放交给管道句柄存在期（进程生命周期内不释放亦可——
    // 实例常驻，为简单起见不追踪释放；文档注明）。
    ...
}
```

- [ ] **Step 3: serve_local 统一入口 + client.rs Windows 通道**

serve.rs：

```rust
/// 平台统一入口：Unix=Unix socket，Windows=命名管道（规格 §2 的交接点）。
#[cfg(unix)]
pub fn serve_local(path: PathBuf, router: axum::Router) -> impl Future<Output = io::Result<()>> + Send {
    serve_unix(path, router)
}

#[cfg(windows)]
pub fn serve_local(path: PathBuf, router: axum::Router) -> impl Future<Output = io::Result<()>> + Send {
    serve_pipe(path, router)
}
```

client.rs 的 Windows 通道（`request` 与 `connect_any` 的 cfg 分支；应答解析走 `take_response`，与 Unix 同一套解析规则）：

```rust
/// Windows：管道上的一条同步请求（规格 §4）。短命单线程运行时 + 5 秒超时。
#[cfg(windows)]
fn request_windows(
    path: &Path,
    method: &str,
    target: &str,
    body: Option<&str>,
) -> Result<http1::Response, ClientError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| ClientError::Io(format!("建不了 tokio 运行时：{e}")))?;
    runtime.block_on(async {
        let open = tokio::net::windows::named_pipe::ClientOptions::new().open(path);
        let mut stream = match open {
            Ok(stream) => stream,
            Err(error) => return Err(ClientError::Connect(format!("连不上 {}：{error}", path.display()))),
        };
        let mut request_bytes = Vec::new();
        http1::write_request(&mut request_bytes, method, target, body).map_err(io_error)?;
        let answer = tokio::time::timeout(TIMEOUT, async {
            stream.write_all(&request_bytes).await.map_err(io_error)?;
            stream.flush().await.map_err(io_error)?;
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                if let Some(response) = http1::take_response(&mut buffer).map_err(io_error)? {
                    return Ok(response);
                }
                let n = stream.read(&mut chunk).await.map_err(io_error)?;
                if n == 0 {
                    return Err(ClientError::Protocol("连接在应答完成前关闭".into()));
                }
                buffer.extend_from_slice(&chunk[..n]);
            }
        })
        .await;
        match answer {
            Ok(result) => result,
            Err(_) => Err(ClientError::Io("应答超时".into())),
        }
    })
}
```

`Client::request` 加 cfg 分支调它；`connect_any` 的 Windows 分支：`ClientOptions::new().open(path)` 成功即认为在监听（句柄立即丢弃），全失败才报 `ClientError::Connect`（文案同现状）。

- [ ] **Step 4: 测试**

- http1：Step 1 三条（Linux 上红绿齐全）+ 全量回归。
- 管道端到端（`#[cfg(windows)]`，放 Task 11 一并建的 `tests/` 新文件 `tests/windows_channel.rs`）：环境变量注入测试基名 → 子进程起 `daemon`（合法最小配置）→ `Client::connect_any(&paths::windows_only::client_candidates())` → `status()` 成功 → daemon stop。此测试在 Windows 作业上首跑（RED→GREEN 记录在 CI）。

- [ ] **Step 5: 检查步骤**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo check --target x86_64-pc-windows-msvc -p resguard-api -p resguard
```

- [ ] **Step 6: Commit**

```bash
git add crates/resguard-api/src/http1.rs crates/resguard/src/daemon/serve.rs crates/resguard/src/client.rs Cargo.lock
git commit -m "feat: 命名管道本地通道（axum Listener 适配器、SDDL、同步客户端）"
```

---

### Task 8: launch.rs 平台化（关停源、启动分支、Env/store 默认值、worker 拒启）

**Files:**
- Modify: `crates/resguard/src/daemon/launch.rs`、`crates/resguard/src/daemon/config_file.rs`、`crates/resguard-core/src/config/mod.rs`（默认值）、`crates/resguard/src/daemon/worker_main.rs`、`crates/resguard/src/main.rs`

- [ ] **Step 1: Signals 平台面统一（规格 §5「关停源由平台提供」；Windows 无 SIGHUP → hangup 是永不触发的 pending）**

launch.rs 的 `Signals` 改造为平台各自实现、主循环同一写法：

```rust
/// 平台提供的信号面：退出触发（stop）与重载触发（hangup）。
struct Signals {
    #[cfg(unix)]
    hangup: Signal,
    #[cfg(unix)]
    terminate: Signal,
    #[cfg(unix)]
    interrupt: Signal,
    #[cfg(windows)]
    ctrl_c: tokio::signal::windows::CtrlCStream, // 名字以 tokio 1.54 的 ctrl_c() 返回类型为准
    #[cfg(windows)]
    ctrl_break: /* ctrl_break() 返回类型，成文时照抄 */,
    #[cfg(windows)]
    service_stop: tokio::sync::mpsc::UnboundedReceiver<()>,
}

impl Signals {
    fn install() -> io::Result<Self> {
        #[cfg(unix)]
        {
            Ok(Self {
                hangup: signal(SignalKind::hangup())?,
                terminate: signal(SignalKind::terminate())?,
                interrupt: signal(SignalKind::interrupt())?,
            })
        }
        #[cfg(windows)]
        {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let _ = SERVICE_STOP.set(tx);
            Ok(Self {
                ctrl_c: tokio::signal::windows::ctrl_c()?,
                ctrl_break: tokio::signal::windows::ctrl_break()?,
                service_stop: rx,
            })
        }
    }

    /// 退出触发（两平台语义一致）。
    async fn stop(&mut self) {
        #[cfg(unix)]
        {
            tokio::select! {
                _ = self.terminate.recv() => (),
                _ = self.interrupt.recv() => (),
            }
        }
        #[cfg(windows)]
        {
            tokio::select! {
                _ = self.ctrl_c.recv() => (),
                _ = self.ctrl_break.recv() => (),
                Some(()) = self.service_stop.recv() => (),
            }
        }
    }

    /// 重载触发。Windows 没有 SIGHUP：永不触发（热重载只靠文件监听，规格 D8）。
    async fn hangup(&mut self) {
        #[cfg(unix)]
        {
            self.hangup.recv().await;
        }
        #[cfg(windows)]
        {
            std::future::pending::<()>().await;
        }
    }
}

/// SCM 处理器（Task 10）往这里发「请退出」。
#[cfg(windows)]
static SERVICE_STOP: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<()>> = std::sync::OnceLock::new();

#[cfg(windows)]
pub fn service_stop_sender() -> tokio::sync::mpsc::UnboundedSender<()> {
    // Signals::install 之前有人要 sender（理论上不会）：兜底建一个丢弃的通道
    SERVICE_STOP.get_or_init(|| tokio::sync::mpsc::unbounded_channel().0).clone()
}
```

`serve_until_signal` 的 select! 相应改为：

```rust
_ = signals.hangup() => reload(shared, config_file.as_deref()),
Some(()) = reload_rx.recv() => reload(shared, config_file.as_deref()),
_ = signals.stop() => break None,
```

（`signals.stop()`/`signals.hangup()` 是 async 方法，select 里 `_ = signals.stop() => ...` 直接可用。）

- [ ] **Step 2: start() 的 Windows 分支**

launch.rs：

```rust
// 先拿锁，再做别的（定案 M3）：
#[cfg(unix)]
{
    let xdg_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    let runtime_dir = paths::runtime_dir(xdg_runtime_dir.as_deref());
    paths::ensure_runtime_dir(
        &runtime_dir,
        xdg_runtime_dir.as_deref().filter(|dir| !dir.is_empty()).is_some(),
    )
    .map_err(StartError::Io)?;
    let instance = lock::acquire(&runtime_dir).map_err(StartError::Lock)?;
    ...
}
#[cfg(windows)]
{
    // Windows 没有运行时目录：内核对象即运行时位置（规格 §5）
    let instance = lock::acquire_windows().map_err(StartError::Lock)?;
    ...
}
```

（两个分支各自构造 `Ready` 的其余公共部分——成文时把公共代码提出分支外，只有 runtime_dir/lock 两行进 cfg。）

`is_root()` 平台化：

```rust
/// 以系统身份运行的是系统实例（规格 §5）：unix=root，Windows=LocalSystem。
#[cfg(unix)]
fn is_root() -> bool {
    // SAFETY: geteuid 只读进程自己的有效用户号，不碰内存，哪儿都能调。
    let euid = unsafe { libc::geteuid() };
    euid == 0
}

#[cfg(windows)]
fn is_root() -> bool {
    paths::windows_only::is_system_instance()
}
```

`serve::serve_unix(socket, api_router(...))` 改为 `serve::serve_local(socket, api_router(...))`（Task 7）。`warn_foreign_instances`：Windows 分支用 `paths::windows_only::other_pipes(socket)` + `ClientOptions 打开探测`（与 lock 探测共用一个小函数，成文时落在 paths.rs）。

- [ ] **Step 3: Env 与 store 默认值的 Windows 分支（规格 §6/D9）**

`config_file.rs` 的 `Env::from_env()`：

```rust
#[cfg(windows)]
{
    // 用户级查找/写回目标用 %APPDATA%；`~` 展开（store.path）用 %LOCALAPPDATA%，
    // 服务（系统实例）下 LOCALAPPDATA 缺失时退 %ProgramData%（规格 D9）。
    let home = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("ProgramData"));
    Self {
        xdg_config_home: std::env::var_os("APPDATA").filter(|value| !value.is_empty()),
        home,
        system_config: std::env::var_os("ProgramData")
            .map(|dir| PathBuf::from(dir).join("resguard").join("config.toml"))
            .unwrap_or_default(),
        cwd: std::env::current_dir().ok(),
    }
}
```

`resolve()` 的候选构造补一行（Windows：`ProgramData` 缺失时 system_config 是空相对路径——跳过它，比猜路径诚实；规格 §6）：

```rust
#[cfg(windows)]
let system = env.system_config.is_absolute().then(|| env.system_config.clone());
```

`config::Config::default()` 的 `store.path` 默认值（resguard-core/src/config/mod.rs）：

```rust
// unix: "~/.local/share/resguard/history.db"（现状不动）
#[cfg(windows)]
// "~" 的展开基准由 Env.home 提供（%LOCALAPPDATA% 或 %ProgramData%，规格 D9）
store.path = "~/resguard/history.db"
```

README 默认值测试（`an_empty_file_gives_the_readme_defaults`）按 cfg 分支期望值，两分支与文档同源。

- [ ] **Step 4: worker 拒启（规格 §10-2）**

worker_main.rs `run()` 顶部：

```rust
#[cfg(windows)]
{
    let _ = (role, block_size, parent);
    eprintln!("resguard: Windows 第一步不支持负载维持（worker 不能在本平台运行）");
    return EXIT_SETUP_FAILED;
}
```

- [ ] **Step 5: 测试**

- 既有 launch 测试（relative_store_paths…）Linux 原样通过。
- `#[cfg(windows)]` 单测（launch.rs 测试区）：`service_stop_sender()` 可发可收——`Signals::install()` 后 sender 发 `()`，`signals.stop()` 在 `tokio::time::timeout(Duration::from_millis(100), ...)` 内完成。
- worker 拒启（`#[cfg(windows)]` 集成，进 Task 11 建的 `tests/windows_channel.rs`）：子进程 `resguard worker --role cpu` 退出码 2、stderr 含「不支持」。

- [ ] **Step 6: 检查步骤**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo check --target x86_64-pc-windows-msvc -p resguard
```

- [ ] **Step 7: Commit**

```bash
git add crates/
git commit -m "feat: 启动与退出流程平台化（关停信号面、Env/store 默认值、worker 拒启）"
```

---

### Task 9: config::validate 平台规则 + status 平台能力字段 + TUI/网页不可用表示

**Files:**
- Modify: `crates/resguard-core/src/config/mod.rs`（validate）、`crates/resguard-api/src/proto.rs`（StatusResponse）、`crates/resguard/src/daemon/core.rs`（填充）、`crates/resguard/src/tui/run.rs`、`web/app.mjs`、`web/view.mjs`、相关测试

- [ ] **Step 1: validate 的平台规则（规格 §7；TDD——先写测试）**

`crates/resguard-core/src/config/mod.rs` 测试区加（RED）：

```rust
#[cfg(windows)]
#[test]
fn windows_refuses_enabled_maintenance() {
    let mut config = Config::default();
    config.control.enabled = true;
    let error = validate(&config).unwrap_err();
    assert_eq!(error.field, "control.enabled");
    assert!(error.message.contains("Windows 第一步不支持负载维持"));

    let mut config = Config::default();
    config.control.enabled = false;
    config.memory.enabled = true;
    let error = validate(&config).unwrap_err();
    assert_eq!(error.field, "memory.enabled");

    let mut config = Config::default();
    config.control.enabled = false;
    config.memory.enabled = false;
    assert!(validate(&config).is_ok(), "关着就合法");
}
```

实现（GREEN）：`validate(cfg)` 开头加：

```rust
#[cfg(windows)]
{
    if cfg.control.enabled {
        return Err(ConfigError {
            field: "control.enabled".into(),
            message: "Windows 第一步不支持负载维持，请把 control.enabled 设为 false".into(),
        });
    }
    if cfg.memory.enabled {
        return Err(ConfigError {
            field: "memory.enabled".into(),
            message: "Windows 第一步不支持内存维持，请把 memory.enabled 设为 false".into(),
        });
    }
}
```

（Linux/macOS 上这段编译不存在——零回归由全量测试保证。）

- [ ] **Step 2: StatusResponse 加只读 PlatformView（TDD：先在 proto 序列化测试加期望——失败——再实现）**

proto.rs：

```rust
/// 平台能力（规格 §7）：只读。`maintenance` 是 `supported` / `unsupported`。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlatformView {
    pub os: &'static str,
    pub maintenance: &'static str,
}

/// 当前平台的能力视图。Windows 第一步：维持不可用；第二步置 supported 即全线解锁（规格 §10-4）。
pub fn platform_view() -> PlatformView {
    #[cfg(windows)]
    {
        PlatformView { os: "windows", maintenance: "unsupported" }
    }
    #[cfg(not(windows))]
    {
        PlatformView {
            os: if cfg!(target_os = "macos") { "macos" } else { "linux" },
            maintenance: "supported",
        }
    }
}
```

`StatusResponse` 加 `pub platform: PlatformView,`；`core.rs` 的 `status()` 组装处加 `platform: resguard_api::proto::platform_view(),`。proto 单测加序列化形状断言（两平台各一条，cfg 分支）：Linux/macOS 上 `"maintenance":"supported"`。

- [ ] **Step 3: TUI 不可用表示（锚点：`crates/resguard/src/tui/run.rs` 的 `Request::SetEnabled` 分支（约 180 行）与内存开关对应分支）**

- 按键处理器：`status.platform.maintenance == "unsupported"` 时，不发请求，改设提示文本「Windows 第一步：负载维持不可用」（走 run.rs 现有的提示/消息状态字段——成文时以现有提示机制为准）。
- 设置视图：CPU 组与内存组的开关行尾注「（本平台不可用）」。
- TUI 测试（run.rs 既有 FakeDaemon 夹具）：夹具 status 带 `platform: PlatformView { os: "windows", maintenance: "unsupported" }` → 按开关键后 FakeDaemon 的 `control`/`set_memory` 未被调用、提示行出现文案；`maintenance: "supported"` → 行为与现状一致。

- [ ] **Step 4: 网页不可用表示（锚点：`web/app.mjs` renderControl（116–149 行）、`web/view.mjs` 概览句）**

`web/app.mjs`：

```js
function renderControl(control) {
  const unsupported = state.status?.platform?.maintenance === "unsupported";
  byId("toggle").disabled = !control || unsupported;
  byId("toggle").textContent = unsupported ? "本平台不支持维持" : control?.enabled ? "暂停维持" : "开启维持";
  // target/target-down/target-up 行为不变（目标是关闭态的既有语义）
}
```

内存开关同样处理（`memory-toggle` 行）。`web/view.mjs` 概览句在 unsupported 时显示「Windows 第一步：负载维持不可用」。node 测试（`web/test/`）：unsupported 时按钮 disabled、文案正确；supported 时与现状一致。

- [ ] **Step 5: 检查步骤**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
node --test "web/test/*.test.mjs"
cargo check --target x86_64-pc-windows-msvc -p resguard-core -p resguard-api -p resguard
```

- [ ] **Step 6: Commit**

```bash
git add crates/ web/
git commit -m "feat: Windows 第一步拒启规则与四端不可用表示（validate/platform 字段/TUI/网页）"
```

---

### Task 10: 服务化 service.rs + Event Log 日志 + CLI service 子命令

**Files:**
- Create: `crates/resguard/src/daemon/service.rs`、`crates/resguard/src/daemon/log.rs`
- Modify: `crates/resguard/src/daemon/mod.rs`、`crates/resguard/src/daemon/shared.rs`、`crates/resguard/src/cli.rs`、`crates/resguard/src/main.rs`、`crates/resguard/Cargo.toml`

- [ ] **Step 1: Cargo.toml（resguard crate）**

```toml
[target.'cfg(windows)'.dependencies]
windows-service = "0.8"
```

（windows-sys 的 features 已在 Task 4/5/6 逐步加全：Foundation/Security/Security_Authorization/Storage_FileSystem/System_EventLog/System_Threading/System_Time。EventLog/Time 若未加在此补。）

- [ ] **Step 2: log.rs——平台中立事件输出（console 行为零回归由全量测试覆盖；Event Log 分支的 `#[cfg(windows)]` 测试在 Windows 作业首跑）**

```rust
//! 事件输出（规格 §5）：控制台 → stderr（现状）；服务模式 → Windows Event Log。

#[cfg(windows)]
use std::sync::OnceLock;

/// Event Log 源句柄；服务模式置位成功后才有。
#[cfg(windows)]
static EVENT_LOG: OnceLock<isize> = OnceLock::new();

/// 服务模式置位：注册事件源 `ResGuard`（规格 §5）。打不开就留在 stderr——日志是辅助，不因它拒启。
#[cfg(windows)]
pub fn enable_service_mode() {
    // SAFETY: 参数是常量宽字符串；句柄存进 EVENT_LOG，进程生命周期内不注销（文档注明）。
    unsafe {
        let handle = windows_sys::Win32::System::EventLog::RegisterEventSourceW(
            std::ptr::null(),
            wide("ResGuard").as_ptr(),
        );
        let _ = EVENT_LOG.set(handle);
    }
}

/// 一行事件。控制台语义与现状逐字节一致（shared.rs 现有格式不变）。
pub fn emit(text: &str) {
    #[cfg(windows)]
    {
        if let Some(&handle) = EVENT_LOG.get() {
            report_event(handle, text);
            return;
        }
    }
    eprintln!("{text}");
}

#[cfg(windows)]
fn report_event(handle: isize, text: &str) {
    use windows_sys::Win32::System::EventLog::{ReportEventW, EVENTLOG_INFORMATION_TYPE};
    // SAFETY: handle 是 RegisterEventSourceW 的句柄；字符串数组只含本函数栈上的指针。
    unsafe {
        let message = wide(text).as_ptr();
        let strings = [message];
        ReportEventW(
            handle,
            EVENTLOG_INFORMATION_TYPE,
            0,
            0,
            std::ptr::null(),
            1,
            0,
            strings.as_ptr() as *const _,
            std::ptr::null(),
        );
    }
}
```

`shared.rs` 的 `DaemonShared::print` 改为经 `crate::daemon::log::emit(&format!(...))`（格式串原样搬进 emit 的调用方）——现有 stderr 断言测试不动。

- [ ] **Step 3: service.rs——install/uninstall/start/stop/run**

完整骨架（windows-service 0.8.1 的模块清单已核实：service/service_control_handler/service_dispatcher/service_manager + ServiceFailureActions/ServiceAction/ServiceActionType/ServiceFailureResetPeriod；方法名成文时以 crate 源码为准）：

```rust
//! Windows 服务化（规格 §5）：install|uninstall|start|stop|run。
//! 对齐 packaging/resguard.service 的语义：Restart=always（failure actions，delay 2s）、TimeoutStopSec=10。

use std::path::PathBuf;
use std::process::ExitCode;

/// SCM 里的服务名。
pub const SERVICE_NAME: &str = "resguard";
/// failure actions 的重启延迟（RestartSec=2 的对等物）。
const RESTART_DELAY_MS: u32 = 2_000;

/// `resguard service <action>` 的处理入口（main.rs 分派）。
pub fn handle(action: super::super::cli::ServiceAction) -> ExitCode {
    let result = match action {
        ServiceAction::Install { config } => install(config),
        ServiceAction::Uninstall => uninstall(),
        ServiceAction::Start => start(),
        ServiceAction::Stop => stop(),
        ServiceAction::Run { config } => return run(config),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("resguard: {message}");
            ExitCode::from(super::launch::EXIT_FAILURE)
        }
    }
}

fn install(config: Option<PathBuf>) -> Result<(), String> {
    // 1. 预检配置（规格 D12）：默认 %ProgramData%\resguard\config.toml；
    //    读文件 → 解析 → validate（平台规则含在内）——失败拒绝安装并给出原因。
    // 2. binPath："<current_exe>" service run --config "<path>"（路径带空格安全：整体加引号）。
    // 3. windows_service::service_manager::ServiceManager::local_computer()
    //    .create_service(ServiceInfo { name: SERVICE_NAME, display_name: "ResGuard",
    //    start_type: AutoStart, executable: …, launch_arguments: […] })。
    // 4. failure actions：SC_ACTION_RESTART × RESTART_DELAY_MS，reset period 86400 秒
    //    （对齐 systemd Restart=always/RestartSec=2，规格 D10）。
}

fn uninstall() -> Result<(), String> { /* open(SERVICE_NAME, DELETE) → delete */ }

fn start() -> Result<(), String> { /* open(START) → start */ }

fn stop() -> Result<(), String> { /* open(STOP) → stop（等停止完成，上限 10 秒） */ }

fn run(config: Option<PathBuf>) -> ExitCode {
    // 服务进程入口：先置服务模式日志，再进入 dispatch。
    crate::daemon::log::enable_service_mode();
    // define_windows_service!(ffi_service_main, service_main) 的 service_main：
    //   service_control_handler::register(SERVICE_NAME, handler) →
    //   handler: STOP/SHUTDOWN → launch::service_stop_sender().send(())，回报 StopPending；
    //           Interrogate → 回报当前状态（windows-service 要求必须接受）；
    //   报 Running 后同步调 launch::daemon(config)（前台主路径原样复用）。
    //   daemon 返回 → 报 Stopped。
}
```

- [ ] **Step 4: CLI 子命令（cfg(windows) 变体；Unix 帮助/测试不变）**

cli.rs：

```rust
/// Windows 服务管理（规格 §5）。只在 Windows 构建中存在。
#[cfg(windows)]
Service {
    #[command(subcommand)]
    action: ServiceAction,
},

/// `resguard service` 的动作。
#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, clap::Subcommand)]
pub enum ServiceAction {
    /// 安装服务（先预检配置；失败拒绝安装）
    Install {
        /// 配置文件路径（默认 %ProgramData%\resguard\config.toml）
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
    },
    /// 卸载服务
    Uninstall,
    /// 启动服务
    Start,
    /// 停止服务
    Stop,
    /// 内部使用：SCM 入口
    #[command(hide = true)]
    Run {
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
    },
}
```

main.rs 的 match 加：

```rust
#[cfg(windows)]
Command::Service { action } => crate::daemon::service::handle(action),
```

daemon/mod.rs 挂 `pub mod log;`、`#[cfg(windows)] pub mod service;`。

- [ ] **Step 5: 测试（`#[cfg(windows)]`）**

- CLI 解析：`service install --config x.toml` / `uninstall|start|stop` / `service run --config x.toml` 各解析正确（cli.rs 测试区）。
- install 的预检（service.rs 单测，不真装服务）：坏配置（`control.enabled = true`）→ Err 且信息含 `control.enabled`。
- 集成（Windows 作业）：`service install --config <临时合法配置>` → SCM 查询存在 → `uninstall` → 查询不存在。服务启动稳态不在此测（真机清单）。
- log：`emit` 在未置服务模式时写 stderr（现状）；`enable_service_mode` 后不 panic（Event Log 打不开也留 stderr）。

- [ ] **Step 6: 检查步骤**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo check --target x86_64-pc-windows-msvc -p resguard
```

- [ ] **Step 7: Commit**

```bash
git add crates/resguard/ Cargo.lock
git commit -m "feat: Windows 服务化（install/uninstall/start/stop/run、Event Log、故障恢复）"
```

---

### Task 11: 测试支撑平台化 + 集成测试门控清单落地

**Files:**
- Modify: `crates/resguard/tests/support/mod.rs`、各 unix-only 集成测试文件头部
- Create: `crates/resguard/tests/windows_channel.rs`

- [ ] **Step 1: support/mod.rs 平台分支**

```rust
impl Daemon {
    /// 停止守护进程。Unix=SIGTERM；Windows=CTRL_BREAK_EVENT + 新进程组（规格 §8/D11）。
    pub fn stop(&mut self) {
        #[cfg(unix)]
        self.signal(libc::SIGTERM);
        #[cfg(windows)]
        self.generate_ctrl_break();
    }
    // …现有方法…
}

#[cfg(windows)]
impl Daemon {
    /// GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 进程组)。子进程须以 CREATE_NEW_PROCESS_GROUP 拉起。
    fn generate_ctrl_break(&mut self) {
        // SAFETY: 只向本测试拉起的进程组发事件。
        unsafe {
            assert_ne!(
                windows_sys::Win32::System::Console::GenerateConsoleCtrlEvent(
                    windows_sys::Win32::System::Console::CTRL_BREAK_EVENT,
                    self.pid,
                ),
                0
            );
        }
    }
}
```

配套改动（先把 `crates/resguard/Cargo.toml` 里 windows-sys 的 features 列表追加 `"Win32_System_Console"`——`GenerateConsoleCtrlEvent` 用，feature 名已对 crates.io 的 0.101.0 清单核实存在）：
- `hang_up()`、`XDG_RUNTIME_DIR` 注入 → `#[cfg(unix)]`。
- Windows 注入 `RESGUARD_RUNTIME_BASE = format!("resguard-test-{}", std::process::id())`（每个测试进程独占命名空间，对齐 Unix tempdir 的隔离）。
- Windows 的 spawn 分支：`CommandExt::creation_flags(CREATE_NEW_PROCESS_GROUP)`（0x200）。
- `wait_listening` 的等待目标（socket 文件存在）Windows 改为「管道可打开」（成文时用 `ClientOptions::open` 探测，成功即关闭）。

- [ ] **Step 2: 门控清单落地（每个文件头部一句理由注释）**

| 文件 | 门控 | 理由 |
| --- | --- | --- |
| `tests/worker.rs` | `#![cfg(unix)]` | 负载维持子系统本身（Windows 拒启已单测） |
| `tests/e2e.rs` | `#![cfg(unix)]` | Linux 容器语义 |
| `tests/packaging.rs` | `#![cfg(unix)]` | systemd 单元 |
| `tests/daemon_reload.rs` | SIGHUP 用例逐个 `#[cfg(unix)]`；文件监听重载用例保持两平台 | SIGHUP 是 Unix 机制 |
| 其余（cli/commands/daemon/tui/web/zero_config/config） | 不门控 | 平台中立 |

- [ ] **Step 3: windows_channel.rs（Task 7/8/10 的集成测试落点）**

```rust
//! Windows 通道端到端（规格 §4/§5/§7）：daemon 起在管道上，客户端全程可用。
#![cfg(windows)]

mod support;

use resguard::daemon::paths::{windows_only, RUNTIME_BASE_ENV};

#[test]
fn daemon_and_client_meet_on_the_named_pipe() {
    std::env::set_var(RUNTIME_BASE_ENV, format!("resguard-it-{}", std::process::id()));
    let mut daemon = support::Daemon::spawn(&["--config", support::minimal_config().path()]);
    support::wait_pipe_ready(windows_only::system_pipe_name());
    let client = resguard::client::Client::connect_any(&windows_only::client_candidates()).unwrap();
    let status = client.status().unwrap();
    assert_eq!(status.platform.os, "windows");
    assert_eq!(status.platform.maintenance, "unsupported");
    // 拒启规则（Task 9）：开着维持的配置起不来
    assert!(support::spawn_refused(support::config_with_control_enabled()).contains("不支持负载维持"));
    // worker 拒启（Task 8）
    assert_eq!(support::run_worker_and_wait_exit_code(), 2);
    daemon.stop();
    std::env::remove_var(RUNTIME_BASE_ENV);
}
```

（support 的 Windows 侧辅助 `wait_pipe_ready`/`minimal_config`/`spawn_refused`/`run_worker_and_wait_exit_code` 成文时落在 support/mod.rs 的 cfg(windows) 区——语义即注释所述。）

- [ ] **Step 4: 检查步骤**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo check --target x86_64-pc-windows-msvc --workspace --all-targets
```

预期：Linux 全绿；workspace（含测试）在 windows 目标编译通过——Task 12 windows 测试作业的前置。

- [ ] **Step 5: Commit**

```bash
git add crates/resguard/tests/
git commit -m "test: 集成测试平台隔离与 Windows 通道端到端（停止方式、unix 专项门控）"
```

---

### Task 12: Windows CI 作业 + artifact + check-ci.sh 核对

**Files:**
- Modify: `.github/workflows/ci.yml`

- [ ] **Step 1: 先读现有作业（锚点：checkout@v4、dtolnay/rust-toolchain@stable、upload-artifact@v4 是既定 pin）**

新增作业（action 与版本照抄现有 pin，不引入新第三方 action）：

```yaml
  windows:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo clippy --workspace --all-targets -- -D warnings
      - run: cargo test --workspace
      - run: cargo build --release
      - name: Rename artifact
        shell: bash
        run: mv target/release/resguard.exe resguard-windows-amd64.exe
      - uses: actions/upload-artifact@v4
        with:
          name: resguard-windows-amd64
          path: resguard-windows-amd64.exe
```

（`cargo fmt --check` 平台无关，Linux lint 作业已覆盖，windows 作业不重复。容器 e2e 不进 windows 作业（Linux-only）。覆盖率留 Linux（规格 §8）。）

- [ ] **Step 2: 核对 check-ci.sh 与 CI 绿灯**

```bash
bash scripts/check-ci.sh
```

预期：九条必需命令仍能在 ci.yml 中找到（都在 Linux 作业里）。推送后后台守望 `gh run watch <headSha 的 run> --exit-status`；取 windows 作业日志确认 `#[cfg(windows)]` 测试执行数 > 0（采样对拍、锁、管道端到端、CLI、validate 规则、服务 install/uninstall）。

- [ ] **Step 3: Commit**

```bash
git add .github/workflows/ci.yml
git commit -m "ci: Windows 作业（clippy/test/build + resguard-windows-amd64 artifact）"
```

---

### Task 13: 文档同步 + 收尾门

**Files:**
- Modify: `README.md`（平台支持表、阶段表）、`docs/DEVELOPMENT.md`（跨平台节、服务安装说明、FAQ）、`docs/architecture.md`（§1/§5/§7/§8）、`docs/superpowers/specs/2026-12-14-resguard-design.md`（总览 §9 Windows 行）、`docs/README.md`（导航状态行）

- [ ] **Step 1: 按规格 §9 的同步清单逐文件改写**（内容要点已列在规格，逐条落实；总览 §9 把 Phase 3 的「Windows 支持」改写为「Windows 第一步（条目 12）已实现、第二步（条目 13）占位」；服务安装说明含 install/start/stop/uninstall、Event Log、故障恢复对齐 systemd 的说明）

- [ ] **Step 2: 收尾门（全绿才算完）**

```bash
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
node --test "web/test/*.test.mjs"
bash scripts/check-ci.sh
python3 -I "$HOME/Library/Application Support/orca/chat-scratch/b4f6db964ad3a9006d2cc36ee2befd26/resguard-doc-work/scripts/check_links.py" docs
git diff --check
rg -n "/U[s]ers/|langkye/\.claude" README.md docs/DEVELOPMENT.md docs/architecture.md docs/superpowers/specs/2026-12-14-resguard-design.md docs/superpowers/specs/2026-12-18-windows-step1-design.md docs/superpowers/plans/2026-12-18-windows-step1.md docs/README.md
```

预期：全部通过（敏感扫描 exit 1 = 无命中）；覆盖率以 Linux 作业的 llvm-cov Lines ≥ 80% 为准（Windows 不引入覆盖率工具——规格 §8）。

- [ ] **Step 3: Commit + 推送 + CI 守望 + 停轮报告**

```bash
git add -A
git commit -m "docs: Windows 第一步平台文档同步（README/DEVELOPMENT/architecture/路线图/导航）"
git push -u origin macmini/windows-step1
```

停轮报告按用户要求：任务清单、提交号、红绿记录、CI 链接、「CI 可验 / 须真机」两清单、三个最大风险。

---

## 计划自检（writing-plans 规定）

**1. 规格覆盖：**
- §1 构建/CI/依赖 → Task 2/4/5/10（Cargo deps）+ Task 12（Windows 作业与 artifact）
- §2 平台边界 → Task 1（command.rs 抽取）、2/3（collector/load）、7/8（交接点）
- §3 采样 → Task 2
- §4 通道 → Task 5（命名/候选/探测）、7（listener/SDDL/客户端）、11（端到端）
- §5 锁/退出/服务化 → Task 6（锁）、8（信号面）、10（服务化/Event Log）
- §6 路径与文件 → Task 4（时区）、5（运行时位置）、8（Env/store 默认值/system_config 绝对性）、13（README 默认值同源）
- §7 拒启与四端 → Task 9
- §8 测试策略 → Task 11
- §9 文档同步 → Task 13
- §10 前瞻 → Task 3（桩）、8（worker 拒启）、9（platform 字段）
- §12 D1 → 前置约定；D2/D3/D4/D5/D6/D8/D9/D10/D12 → Task 2/9/6/10/7/8/8/10/10；D7 → Task 12；D11 → Task 11

**2. 占位扫描：** 上文标注「成文时」的补全点（collector Snapshot 组装对照 linux.rs、windows-sys 具体类型名、SDDL 属性打包、tokio ctrl 类型名、windows-service 方法名、support 的 Windows 辅助）都是**以现有代码或 crate 源码为准的机械补全**——方向、签名、语义已在计划定死，没有「TBD/以后再说」类占位。

**3. 类型一致性：** `LoadCommand`/`Applied`/`LoadEvent`（Task 1 定义 = Task 3 桩 = manager 共用）；`InstanceLock.socket_path`（Task 6 Windows 分支保留同名字段 = launch 的 `ready.socket` 用法不变）；`serve_local`（Task 7 定义 = Task 8 调用）；`http1::take_response(&mut Vec<u8>) -> io::Result<Option<Response>>`（Task 7 两处一致）；`PlatformView`/`platform_view()`（Task 9 的 proto/core/TUI/web 四处一致）；`service_stop_sender()`（Task 8 Signals ↔ Task 10 SCM handler）；`RUNTIME_BASE_ENV`/`windows_only::` 函数名（Task 5 定义 = Task 6/8/11 使用）。
