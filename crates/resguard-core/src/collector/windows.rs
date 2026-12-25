//! Windows 采集器（规格 §3）：CPU 走 `NtQuerySystemInformation(SystemProcessorPerformanceInformation)`，
//! 内存走 `GlobalMemoryStatusEx`，swap 走 `SystemPageFileInformation`；负载子进程（worker/holder）
//! 的 CPU 走 `OpenProcess` + `GetProcessTimes`（第二步，与 linux.rs 的 ProcDelta 同构）。

use std::mem::{size_of, zeroed};
use std::ptr;

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessorPerformanceInformation, SYSTEM_INFORMATION_CLASS,
};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, UNICODE_STRING};
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetActiveProcessorCount, GetProcessTimes, ALL_PROCESSOR_GROUPS,
};

use super::delta::{CpuDelta, ProcDelta};
use super::proc::CpuTimes;
use super::{Collector, ProcIds, SampleResult};
use crate::model::Snapshot;

/// 负载子进程 CPU 时间的单位：`GetProcessTimes` 以 100ns 计数，1 单位 = 0.0001 ms。
const PROC_UNIT_MS: f64 = 0.0001;

/// windows-sys 0.101.0 未导出 SystemPageFileInformation 类常量（rg 全源码核实）；
/// 值 18 取自 WDK/winternl.h 的 SYSTEM_INFORMATION_CLASS 枚举。
const SYSTEM_PAGEFILE_INFORMATION: SYSTEM_INFORMATION_CLASS = 18;

/// WDK `SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION`（windows-sys 不含结构体，规格 §3）。
/// 每槽 stride = 48 字节（5×LARGE_INTEGER + ULONG Reserved）。若 CI 对拍测试不一致，
/// 改用 winternl 3 字段变体的步长重解析——判定法见规格 §3 与对拍测试。
#[repr(C)]
#[allow(dead_code)] // dpc/interrupt/reserved 按内核布局完整声明，仅占位不参与计算
struct ProcPerfInfo {
    idle: i64,
    kernel: i64,
    user: i64,
    dpc: i64,
    interrupt: i64,
    reserved: u32,
}
const PERF_STRIDE: usize = 48;
const _: () = assert!(
    size_of::<ProcPerfInfo>() == PERF_STRIDE,
    "stride 与结构体布局不符"
);

/// WDK `SYSTEM_PAGEFILE_INFORMATION`（windows-sys 不含）。布局与单位按 phnt ntexapi.h +
/// SystemInformer pagfiles.c（×PAGE_SIZE 换算）核对：ULONG 计数器在前、UNICODE_STRING 在后；
/// TotalSize/TotalInUse/PeakUsage 单位是页，字节 = 页数 × 页大小（页大小经 GetPerformanceInfo 查询）。
#[repr(C)]
#[allow(dead_code)] // name/peak 按内核布局完整声明，仅占位不参与计算
struct PagefileInfo {
    next: u32,  // NextEntryOffset：0 表示最后一个
    total: u32, // TotalSize（页）
    used: u32,  // TotalInUse（页）
    peak: u32,  // PeakUsage（页）
    name: UNICODE_STRING,
}

pub struct WindowsCollector {
    cpu: CpuDelta,
    /// 负载子进程 CPU 基线（linux.rs 的 ProcDelta 机制同构；pid 消失后由 retain 停止记账）。
    procs: ProcDelta,
}

impl WindowsCollector {
    pub fn new() -> Self {
        Self {
            cpu: CpuDelta::new(),
            procs: ProcDelta::default(),
        }
    }

    fn ncpu_raw() -> usize {
        // SAFETY: 参数是常量；GetActiveProcessorCount 无副作用。
        unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) as usize }
    }

    /// 一次调用取全部逻辑核（规格 §3）。返回各核 (user, kernel, idle)，单位 100ns。
    fn cpu_times() -> Result<Vec<(i64, i64, i64)>, String> {
        let n = Self::ncpu_raw().max(1);
        let len = n * PERF_STRIDE;
        let mut buffer = vec![0u8; len];
        // SAFETY: buffer 是本函数刚分配的可写内存，长度与 SystemInformationLength 一致。
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessorPerformanceInformation,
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

    /// `GlobalMemoryStatusEx`（单次调用）→ (total, available)，单位字节。
    fn memory_status() -> Result<(u64, u64), String> {
        let mut status: MEMORYSTATUSEX = unsafe { zeroed() };
        status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: status 是本函数栈上的有效结构，dwLength 已按结构大小初始化。
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return Err("GlobalMemoryStatusEx 失败".to_string());
        }
        Ok((status.ullTotalPhys, status.ullAvailPhys))
    }

    /// 负载子进程的 CPU 时间（user + kernel，100ns 单位）。pid 取不到（已退出、句柄打不开）按 0 计，
    /// 与 linux.rs 缺失 pid 同语义：不让整个采样失败。
    fn proc_cpu_units(pid: u32) -> u64 {
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: 只读方式打开同机进程；句柄在函数内关闭。
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return 0;
        }
        let (mut creation, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: 四个指针都指向本函数栈上的有效 FILETIME；handle 是刚打开的有效句柄。
        let ok =
            unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
        let units = if ok != 0 {
            filetime_u64(&user) + filetime_u64(&kernel)
        } else {
            0
        };
        // SAFETY: handle 是本函数打开的句柄，只关闭这一次。
        unsafe { CloseHandle(handle) };
        units
    }
}

/// FILETIME（高低两个 u32）拼成 u64。
fn filetime_u64(value: &FILETIME) -> u64 {
    ((value.dwHighDateTime as u64) << 32) | (value.dwLowDateTime as u64)
}

/// 页面文件逐项累加（SystemPageFileInformation 链表遍历，规格 §3）；
/// 查询失败或没有页面文件 → (0, 0)。计数器单位是页：先查页大小再换算成字节。
fn pagefile_usage() -> (u64, u64) {
    let mut perf = PERFORMANCE_INFORMATION {
        cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    // SAFETY: perf 是本函数栈上的有效结构，cb 已按结构大小初始化。
    if unsafe { GetPerformanceInfo(&mut perf, perf.cb) } == 0 {
        return (0, 0);
    }
    let page = perf.PageSize as u64;
    let mut total_pages = 0u64;
    let mut used_pages = 0u64;
    let mut buffer = vec![0u8; 64 * 1024];
    // SAFETY: buffer 是本函数刚分配的可写内存，长度与传入长度一致。
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_PAGEFILE_INFORMATION,
            buffer.as_mut_ptr() as *mut _,
            buffer.len() as u32,
            ptr::null_mut(),
        )
    };
    if status < 0 {
        return (0, 0);
    }
    let entry_size = size_of::<PagefileInfo>();
    let mut offset = 0usize;
    loop {
        if offset + entry_size > buffer.len() {
            break;
        }
        // SAFETY: 槽位在缓冲区内；布局按上方结构体注释。
        let info =
            unsafe { ptr::read_unaligned(buffer.as_ptr().add(offset) as *const PagefileInfo) };
        total_pages += info.total as u64;
        used_pages += info.used as u64;
        let next = info.next as usize;
        if next == 0 || next < entry_size {
            break;
        }
        offset += next;
    }
    (total_pages * page, used_pages * page)
}

/// 各核 `CpuTimes` 逐字段求和为整机读数（Windows 无 /proc/stat 的汇总行）。
fn sum_times(cores: &[CpuTimes]) -> CpuTimes {
    cores.iter().fold(CpuTimes::default(), |acc, c| CpuTimes {
        user: acc.user + c.user,
        nice: acc.nice + c.nice,
        system: acc.system + c.system,
        idle: acc.idle + c.idle,
        iowait: acc.iowait + c.iowait,
        irq: acc.irq + c.irq,
        softirq: acc.softirq + c.softirq,
        steal: acc.steal + c.steal,
    })
}

impl Collector for WindowsCollector {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult {
        match self.sample_inner(procs, now_ms) {
            Ok(result) => result,
            Err(message) => {
                // 失败后丢掉基线：下一次成功读取重新预热，不跨空档差分
                self.cpu = CpuDelta::new();
                self.procs = ProcDelta::default();
                SampleResult::Failed(message)
            }
        }
    }

    fn ncpu(&self) -> usize {
        Self::ncpu_raw()
    }
}

impl WindowsCollector {
    fn sample_inner(&mut self, procs: &ProcIds, now_ms: i64) -> Result<SampleResult, String> {
        let raw = Self::cpu_times()?;
        // 各核 busy = user + (kernel − idle)：user/kernel/idle 原样入 CpuTimes，
        // system = kernel − idle（饱和减），nice/iowait/irq/softirq/steal = 0（规格 §3 对齐表）。
        let cores: Vec<CpuTimes> = raw
            .iter()
            .map(|(user, kernel, idle)| CpuTimes {
                // `.iter()` 的元组解构绑定是 `&i64`：先解引用再取 max（Windows CI 首编修正）
                user: (*user).max(0) as u64,
                system: kernel.saturating_sub(*idle).max(0) as u64,
                idle: (*idle).max(0) as u64,
                ..Default::default()
            })
            .collect();
        let aggregate = sum_times(&cores);
        let (mem_total, mem_available) = Self::memory_status()?;
        let (swap_total, swap_used) = pagefile_usage();
        let ncpu = cores.len().max(1);
        // 负载子进程（worker/holder）的 CPU：GetProcessTimes delta 进 load_worker / load_holder
        // （规格 §3 第二步）。daemon 自身不计入（O4=A：自己的开销不是被测负载）。
        // ProcDelta 基线须在 cpu.push（Warmup 只记基线不产出）之前推入，retain 对齐 linux.rs。
        self.procs
            .retain(procs.workers.iter().copied().chain(procs.holder));
        let mut load_worker = 0.0;
        for pid in &procs.workers {
            load_worker += self
                .procs
                .push(*pid, Self::proc_cpu_units(*pid), PROC_UNIT_MS, now_ms, ncpu)
                .unwrap_or(0.0);
        }
        let mut load_holder = 0.0;
        if let Some(pid) = procs.holder {
            load_holder = self
                .procs
                .push(pid, Self::proc_cpu_units(pid), PROC_UNIT_MS, now_ms, ncpu)
                .unwrap_or(0.0);
        }
        let Some(cpu) = self.cpu.push(aggregate, cores, now_ms) else {
            return Ok(SampleResult::Warmup);
        };
        Ok(SampleResult::Data(Box::new(Snapshot {
            ts: now_ms,
            cpu_total: cpu.busy,
            cpu_iowait: cpu.iowait,
            cpu_cores: cpu.cores,
            mem_total,
            mem_used: mem_total.saturating_sub(mem_available),
            mem_available,
            swap_total,
            swap_used,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker,
            load_holder,
        })))
    }
}

impl Default for WindowsCollector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    fn now_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }

    fn data(result: SampleResult) -> Snapshot {
        match result {
            SampleResult::Data(s) => *s,
            other => panic!("应产出数据，实际 {other:?}"),
        }
    }

    fn system_times() -> (i64, i64, i64) {
        let (mut idle, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: 三个指针都指向本函数栈上的有效 FILETIME。
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        assert_ne!(ok, 0);
        (
            filetime_u64(&user) as i64,
            filetime_u64(&kernel) as i64,
            filetime_u64(&idle) as i64,
        )
    }

    #[test]
    fn per_core_sums_agree_with_get_system_times() {
        // 规格 §3 stride 判定法：两次相隔约 1 秒的采样，各核 (user+kernel−idle) 增量之和
        // 与 GetSystemTimes 同名增量之比应在 [0.98, 1.02]。
        // GetSystemTimes 的 KernelTime 含 Idle，分子分母都要减去 Idle 增量（计划测试漏减）。
        let first = WindowsCollector::cpu_times().unwrap();
        let (up0, uk0, ui0) = system_times();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let second = WindowsCollector::cpu_times().unwrap();
        let (up1, uk1, ui1) = system_times();
        let core_delta: i64 = second
            .iter()
            .zip(&first)
            .map(|(s, f)| (s.0 - f.0) + (s.1 - f.1) - (s.2 - f.2))
            .sum();
        let sys_delta = (up1 - up0) + (uk1 - uk0) - (ui1 - ui0);
        assert!(sys_delta > 0, "GetSystemTimes 增量应大于 0");
        let ratio = core_delta as f64 / sys_delta as f64;
        assert!(
            (0.98..=1.02).contains(&ratio),
            "各核求和与 GetSystemTimes 对拍：{ratio}"
        );
    }

    #[test]
    fn pagefile_query_never_panics_and_is_consistent() {
        let (total, used) = pagefile_usage();
        assert!(used <= total, "used {used} <= total {total}");
    }

    #[test]
    fn memory_status_gives_sane_values() {
        let (total, available) = WindowsCollector::memory_status().unwrap();
        assert!(total > 0);
        assert!(available <= total);
    }

    #[test]
    fn ncpu_is_at_least_one() {
        assert!(WindowsCollector::ncpu_raw() >= 1);
        let collector = WindowsCollector::new();
        assert!(collector.ncpu() >= 1);
    }

    #[test]
    fn first_sample_is_warmup_second_is_data() {
        let mut collector = WindowsCollector::new();
        assert!(matches!(
            collector.sample(&ProcIds::default(), now_ms()),
            SampleResult::Warmup
        ));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let snapshot = data(collector.sample(&ProcIds::default(), now_ms()));
        assert!((0.0..=100.0).contains(&snapshot.cpu_total));
        assert!(!snapshot.cpu_cores.is_empty());
        assert!(snapshot.mem_total > 0 && snapshot.mem_used <= snapshot.mem_total);
        assert!(snapshot.load_holder == 0.0);
        // D3：Windows 第一步 loadavg 恒 0
        assert_eq!(
            (snapshot.loadavg1, snapshot.loadavg5, snapshot.loadavg15),
            (0.0, 0.0, 0.0)
        );
    }

    #[test]
    fn children_cpu_shows_up_as_load_worker() {
        let mut collector = WindowsCollector::new();
        // 自身 pid 充当"子进程"替身：走真实的 OpenProcess + GetProcessTimes 计量路径
        //（真子进程的对拍在 resguard crate 的 windows_load.rs 集成测试）。
        let procs = ProcIds {
            workers: vec![std::process::id()],
            holder: None,
        };
        assert!(matches!(
            collector.sample(&procs, now_ms()),
            SampleResult::Warmup
        ));
        // 让本测试进程忙 300 ms，"子进程" CPU 才被统计到（linux.rs real_proc 测试同法）
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(300) {
            std::hint::black_box(start.elapsed());
        }
        let snapshot = data(collector.sample(&procs, now_ms()));
        assert!(
            snapshot.load_worker > 0.0,
            "忙循环 300 ms 后子进程 CPU 应被统计到"
        );
        assert_eq!(snapshot.load_holder, 0.0);
    }

    #[test]
    fn holder_cpu_lands_on_load_holder_not_load_worker() {
        let mut collector = WindowsCollector::new();
        let procs = ProcIds {
            workers: vec![],
            holder: Some(std::process::id()),
        };
        assert!(matches!(
            collector.sample(&procs, now_ms()),
            SampleResult::Warmup
        ));
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(300) {
            std::hint::black_box(start.elapsed());
        }
        let snapshot = data(collector.sample(&procs, now_ms()));
        assert!(
            snapshot.load_holder > 0.0,
            "忙循环后 holder CPU 应落在 load_holder"
        );
        assert_eq!(
            snapshot.load_worker, 0.0,
            "worker 通道不应计入 holder 的 CPU"
        );
    }
}
