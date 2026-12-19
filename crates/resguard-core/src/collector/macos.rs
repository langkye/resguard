//! macOS 采集器：CPU ticks 走 Mach `host_statistics(HOST_CPU_LOAD_INFO)` 直接 FFI
//! （mach2 0.8 未导出该常量与结构，本机也没有 `kern.cp_time`）；内存走 mach2 的 `host_statistics64`。
//! macOS 只是开发环境：没有 `MemAvailable` 与每核读数，`mem_available` 取 free + inactive + speculative，
//! `cpu_cores` 用 ncpu 份整机值填充。

use mach2::host_info::{host_info64_t, HOST_VM_INFO64_COUNT};
use mach2::kern_return::KERN_SUCCESS;
use mach2::mach_host::host_statistics64;
use mach2::mach_init::mach_host_self;
use mach2::message::mach_msg_type_number_t;
use mach2::vm_statistics::vm_statistics64_data_t;
use mach2::vm_types::integer_t;

use super::delta::{CpuDelta, ProcDelta};
use super::proc::CpuTimes;
use super::{Collector, ProcIds, SampleResult};
use crate::model::Snapshot;

/// `proc_pid_rusage` 的时间单位是 Mach 绝对时间 tick，不是文档口径的纳秒：Apple Silicon 上
/// 1 tick = numer/denom ns（本机实测 125/3 ≈ 41.67 ns），Intel 上 timebase 为 1/1 时恰好等于
/// 1 ns。毫秒换算必须走 `mach_timebase_info`：写死纳秒曾把自贡献低估 41.67 倍，
/// 增益估计随之塌缩，在 Apple Silicon 上造成 0↔max_workers 硬切换振荡。
/// 读不到有效 timebase 时记为 0，由采样路径显式报告失败，避免静默退回错误单位。
const NS_TO_MS: f64 = 0.000_001;

/// `proc_pid_rusage` 的一个时间单位对应的毫秒数（`mach_timebase_info` 换算）。
fn rusage_unit_ms() -> f64 {
    let mut tb = mach2::mach_time::mach_timebase_info_data_t { numer: 0, denom: 0 };
    // SAFETY: 传入的缓冲区与该类型匹配；调用只读系统 timebase 常量。
    let kr = unsafe { mach2::mach_time::mach_timebase_info(&mut tb) };
    if kr == KERN_SUCCESS && tb.numer > 0 && tb.denom > 0 {
        (tb.numer as f64 / tb.denom as f64) * NS_TO_MS
    } else {
        0.0
    }
}
/// `host_statistics` 的 flavor（mach/host_info.h）。mach2 0.8 未导出，按 SDK 头文件写值。
const HOST_CPU_LOAD_INFO: libc::c_int = 3;
/// `cpu_ticks` 的槽位数（mach/machine.h 的 CPU_STATE_MAX = 4）。
const HOST_CPU_LOAD_INFO_COUNT: libc::mach_msg_type_number_t = 4;
/// `cpu_ticks` 各槽位的顺序（mach/machine.h 的 CPU_STATE_*）。
const CPU_STATE_USER: usize = 0;
const CPU_STATE_SYSTEM: usize = 1;
const CPU_STATE_IDLE: usize = 2;
const CPU_STATE_NICE: usize = 3;

unsafe extern "C" {
    /// libSystem 的 `host_statistics`。mach2 0.8 的 mach_host 只导出 64 位变体，这里自行声明。
    fn host_statistics(
        host: libc::mach_port_t,
        flavor: libc::c_int,
        host_info_out: *mut integer_t,
        host_info_outCnt: *mut mach_msg_type_number_t,
    ) -> libc::kern_return_t;
}

/// 32 位 `cpu_ticks` 的回绕延伸：按 100 Hz × 核数累计，约 35–40 天回绕一次。
/// 差分在 32 位域做（`wrapping_sub`），再转宽累计成单调递增的 u64，交给 `CpuDelta` 差分。
#[derive(Debug, Default)]
struct TickUnwrap {
    raw: [u32; 4],
    extended: [u64; 4],
    primed: bool,
}

impl TickUnwrap {
    /// 推入一次原始读数，返回延伸后的计数。首个读数只建立基线（延伸值从 0 起）。
    fn push(&mut self, raw: [u32; 4]) -> [u64; 4] {
        if self.primed {
            for (slot, (old, new)) in self
                .extended
                .iter_mut()
                .zip(self.raw.iter().zip(raw.iter()))
            {
                *slot += new.wrapping_sub(*old) as u64;
            }
        }
        self.raw = raw;
        self.primed = true;
        self.extended
    }
}

pub struct MacCollector {
    cpu: CpuDelta,
    procs: ProcDelta,
    ticks: TickUnwrap,
    ncpu: usize,
    page_size: u64,
    /// `proc_pid_rusage` 时间单位的毫秒数：构造时读一次 timebase（tick 被当纳秒会低估 41.67 倍）。
    rusage_unit_ms: f64,
}

impl MacCollector {
    pub fn new() -> Self {
        // SAFETY: sysconf 只读取系统常量。
        let ncpu = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as usize;
        // SAFETY: 同上。
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as u64;
        Self {
            cpu: CpuDelta::new(),
            procs: ProcDelta::default(),
            ticks: TickUnwrap::default(),
            ncpu,
            page_size,
            rusage_unit_ms: rusage_unit_ms(),
        }
    }
}

impl Default for MacCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl Collector for MacCollector {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult {
        let result = self.sample_inner(procs, now_ms);
        if result.is_err() {
            // 失败后丢掉差分基线：下一次成功读取重新预热，不跨空档差分。
            // ticks 的延伸基线保留：延伸计数单调递增，与差分预热无关。
            self.cpu = CpuDelta::new();
            self.procs = ProcDelta::default();
        }
        match result {
            Ok(result) => result,
            Err(message) => SampleResult::Failed(message),
        }
    }

    fn ncpu(&self) -> usize {
        self.ncpu
    }
}

impl MacCollector {
    fn sample_inner(&mut self, procs: &ProcIds, now_ms: i64) -> Result<SampleResult, String> {
        if self.rusage_unit_ms <= 0.0 {
            return Err("mach_timebase_info 失败或返回无效比例".into());
        }
        let raw = host_cpu_load().ok_or("host_statistics(HOST_CPU_LOAD_INFO) 失败")?;
        let ext = self.ticks.push(raw);
        let aggregate = CpuTimes {
            user: ext[CPU_STATE_USER],
            nice: ext[CPU_STATE_NICE],
            system: ext[CPU_STATE_SYSTEM],
            idle: ext[CPU_STATE_IDLE],
            ..Default::default()
        };
        let vm = vm_stats().ok_or("host_statistics64(HOST_VM_INFO64) 失败")?;
        let mem_total = mem_total().ok_or("sysctl(hw.memsize) 失败")?;
        let mem_available =
            (vm.free_count as u64 + vm.inactive_count as u64 + vm.speculative_count as u64)
                * self.page_size;
        let (swap_total, swap_used) = swap_bytes().ok_or("sysctl(vm.swapusage) 失败")?;
        let (loadavg1, loadavg5, loadavg15) = load_average().ok_or("getloadavg 失败")?;

        self.procs
            .retain(procs.workers.iter().copied().chain(procs.holder));
        let mut load_worker = 0.0;
        for pid in &procs.workers {
            if let Some((cpu_ticks, _)) = proc_rusage(*pid) {
                load_worker += self
                    .procs
                    .push(*pid, cpu_ticks, self.rusage_unit_ms, now_ms, self.ncpu)
                    .unwrap_or(0.0);
            }
        }
        let mut load_holder = 0.0;
        if let Some(pid) = procs.holder {
            if let Some((cpu_ticks, _)) = proc_rusage(pid) {
                load_holder = self
                    .procs
                    .push(pid, cpu_ticks, self.rusage_unit_ms, now_ms, self.ncpu)
                    .unwrap_or(0.0);
            }
        }
        let Some(cpu) = self.cpu.push(aggregate, vec![aggregate; self.ncpu], now_ms) else {
            return Ok(SampleResult::Warmup);
        };
        Ok(SampleResult::Data(Box::new(Snapshot {
            ts: now_ms,
            cpu_total: cpu.busy,
            cpu_iowait: 0.0,
            cpu_cores: vec![cpu.busy; self.ncpu],
            mem_total,
            mem_used: mem_total.saturating_sub(mem_available),
            mem_available,
            swap_total,
            swap_used,
            loadavg1,
            loadavg5,
            loadavg15,
            load_worker,
            load_holder,
        })))
    }
}

/// 整机 CPU 滴答（user/system/idle/nice）。读失败返回 `None`，采样按 spec §3.2 跳过该点。
fn host_cpu_load() -> Option<[u32; 4]> {
    let mut ticks = [0u32; HOST_CPU_LOAD_INFO_COUNT as usize];
    let mut count = HOST_CPU_LOAD_INFO_COUNT;
    // SAFETY: host 是本进程的 host port；ticks 是 4 个 natural_t（u32）的缓冲区，count 与容量一致。
    let kr = unsafe {
        host_statistics(
            mach_host_self(),
            HOST_CPU_LOAD_INFO,
            ticks.as_mut_ptr() as *mut integer_t,
            &mut count,
        )
    };
    (kr == KERN_SUCCESS).then_some(ticks)
}

fn vm_stats() -> Option<vm_statistics64_data_t> {
    let mut vm: vm_statistics64_data_t = unsafe { std::mem::zeroed() }; // SAFETY: 纯数据结构
    let mut count = HOST_VM_INFO64_COUNT;
    // SAFETY: 缓冲区与计数由同一类型推出；HOST_VM_INFO64 = 4（mach/host_info.h）。
    let kr = unsafe {
        host_statistics64(
            mach_host_self(),
            libc::HOST_VM_INFO64,
            &mut vm as *mut _ as host_info64_t,
            &mut count,
        )
    };
    (kr == KERN_SUCCESS).then_some(vm)
}

fn mem_total() -> Option<u64> {
    let mut mib = [libc::CTL_HW, libc::HW_MEMSIZE];
    let mut value: u64 = 0;
    let mut len: usize = std::mem::size_of::<u64>();
    // SAFETY: 缓冲区长度与类型匹配。
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            &mut value as *mut u64 as *mut libc::c_void,
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then_some(value)
}

/// (swap 总量, swap 已用)，字节。
fn swap_bytes() -> Option<(u64, u64)> {
    let mut usage: libc::xsw_usage = unsafe { std::mem::zeroed() }; // SAFETY: 纯数据结构
    let mut size: usize = std::mem::size_of::<libc::xsw_usage>();
    // SAFETY: 缓冲区长度与类型匹配。
    let rc = unsafe {
        libc::sysctlbyname(
            c"vm.swapusage".as_ptr(),
            &mut usage as *mut _ as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then(|| {
        (
            usage.xsu_total,
            usage.xsu_total.saturating_sub(usage.xsu_avail),
        )
    })
}

fn load_average() -> Option<(f32, f32, f32)> {
    let mut v = [0f64; 3];
    // SAFETY: 缓冲区长度与调用参数一致。
    if unsafe { libc::getloadavg(v.as_mut_ptr(), 3) } != 3 {
        return None;
    }
    Some((v[0] as f32, v[1] as f32, v[2] as f32))
}

/// (累计 CPU 时间——Mach tick 单位，见 `rusage_unit_ms`，驻留字节)。进程已退出时返回 `None`。
fn proc_rusage(pid: u32) -> Option<(u64, u64)> {
    let mut ri: libc::rusage_info_v2 = unsafe { std::mem::zeroed() }; // SAFETY: 纯数据结构
                                                                      // SAFETY: 缓冲区长度与 flavor 匹配。
    let rc = unsafe {
        libc::proc_pid_rusage(
            pid as i32,
            libc::RUSAGE_INFO_V2,
            &mut ri as *mut _ as *mut libc::rusage_info_t,
        )
    };
    (rc == 0).then(|| (ri.ri_user_time + ri.ri_system_time, ri.ri_resident_size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_samples_yield_a_plausible_snapshot() {
        let mut c = MacCollector::new();
        assert_eq!(c.sample(&ProcIds::default(), 1_000), SampleResult::Warmup);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let SampleResult::Data(s) = c.sample(&ProcIds::default(), 2_100) else {
            panic!("第二次采样应产出数据")
        };
        assert!((0.0..=100.0).contains(&s.cpu_total));
        assert_eq!(s.cpu_cores.len(), c.ncpu());
        assert!(s.mem_total > 0);
        assert_eq!(s.mem_used, s.mem_total - s.mem_available);
    }

    // 整机滴答（HOST_CPU_LOAD_INFO）在安静时段约 1 Hz 成批推进：本机实测读数可冻结
    // 约 1 s，120 ms 固定间隔有约 2/3 概率落在同一批内得到零增量（勘误 E-92）。改为
    // 轮询等待滴答相对基准真实变化后再采第二拍；上限兜底，超时仍按原断言判定。
    const TICK_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(2);
    const TICK_WAIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

    /// 轮询等待整机滴答相对 `baseline` 变化。滴答单调不减：轮询退出时第二拍的
    /// 基准必不等于第一拍，差分必有数据。读数失败（None）时直接返回，交由原断言判定。
    fn wait_for_host_tick_change(baseline: Option<[u32; 4]>) {
        if baseline.is_none() {
            return;
        }
        let deadline = std::time::Instant::now() + TICK_WAIT_LIMIT;
        while host_cpu_load() == baseline && std::time::Instant::now() < deadline {
            std::thread::sleep(TICK_POLL_INTERVAL);
        }
    }

    #[test]
    fn a_missing_process_counts_as_zero() {
        let mut c = MacCollector::new();
        let procs = ProcIds {
            workers: vec![i32::MAX as u32],
            holder: None,
        };
        c.sample(&procs, 1_000);
        wait_for_host_tick_change(host_cpu_load());
        assert!(matches!(c.sample(&procs, 2_100), SampleResult::Data(_)));
    }

    #[test]
    fn cpu_ticks_wraparound_is_extended_in_the_32_bit_domain() {
        let mut unwrap = TickUnwrap::default();
        let first = unwrap.push([u32::MAX - 4, 10, 20, 30]);
        assert_eq!(first, [0; 4], "首个读数只建立延伸基线");
        let ext = unwrap.push([3, 10, 20, 30]);
        assert_eq!(
            ext,
            [8, 0, 0, 0],
            "user 从 u32::MAX-4 走到 3 跨回绕共 8 个滴答"
        );
        let ext = unwrap.push([5, 11, 20, 30]);
        assert_eq!(ext, [10, 1, 0, 0], "延伸后的计数单调递增");
    }

    /// `ps -o time=` 的 `M:SS.cc`（或 `H:MM:SS.cc`）解析成毫秒。解析不了返回 `None`。
    fn ps_cputime_ms(output: &str) -> Option<u64> {
        let text = output.trim();
        let (clock, centis) = text.split_once('.')?;
        let centis: u64 = centis.parse().ok()?;
        let mut total_ms = centis * 10;
        let mut factor = 1_000u64;
        for part in clock.rsplit(':') {
            total_ms += part.parse::<u64>().ok()? * factor;
            factor *= 60;
        }
        Some(total_ms)
    }

    /// 用 wall 时钟毫秒当采样时间戳。
    fn wall_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }

    /// 断言或外部命令失败时也回收 burner，不能让失败的测试留下满烧进程。
    struct Burner(std::process::Child);

    impl Drop for Burner {
        fn drop(&mut self) {
            if let Err(error) = self.0.kill() {
                eprintln!("清理 burner 失败：{error}");
            }
            if let Err(error) = self.0.wait() {
                eprintln!("回收 burner 失败：{error}");
            }
        }
    }

    fn child_cpu_ms(pid: u32) -> u64 {
        let output = std::process::Command::new("ps")
            .args(["-o", "time=", "-p", &pid.to_string()])
            .output()
            .expect("执行 ps 失败");
        assert!(output.status.success(), "ps 查询失败：{output:?}");
        ps_cputime_ms(&String::from_utf8_lossy(&output.stdout)).expect("ps 读不出 cputime")
    }

    /// rusage 单位的对账测试：子进程满烧 0.5 秒后暂停，其区间真值由 `ps -o time=`
    /// 独立测得；采集器的 `load_worker` 必须达到真值的一半以上。
    /// 修复前（tick 被当纳秒）只有真值的 1/41.67，此测试必红。
    #[test]
    fn a_spinning_child_is_accounted_close_to_its_true_cpu() {
        use std::process::{Command, Stdio};
        let child = Burner(
            Command::new("yes")
                .stdout(Stdio::null())
                .spawn()
                .expect("拉不起 burner 子进程"),
        );
        let mut c = MacCollector::new();
        let procs = ProcIds {
            workers: vec![child.0.id()],
            holder: None,
        };
        let t0 = wall_ms();
        c.sample(&procs, t0);
        let baseline = host_cpu_load();
        let ps0 = child_cpu_ms(child.0.id());
        std::thread::sleep(std::time::Duration::from_millis(500));
        // SAFETY: 只暂停本测试创建且尚未回收的子进程；Drop 随后 SIGKILL 并 wait。
        assert_eq!(unsafe { libc::kill(child.0.id() as i32, libc::SIGSTOP) }, 0);
        // 整机 tick 可能按约 1 Hz 成批推进；等待时 burner 已暂停，不延长加载时间。
        wait_for_host_tick_change(baseline);
        let t1 = wall_ms();
        let SampleResult::Data(s) = c.sample(&procs, t1) else {
            panic!("整机 tick 推进后第二拍应产出数据");
        };
        let ps1 = child_cpu_ms(child.0.id());
        drop(child);
        let truth = (ps1 - ps0) as f32 / (t1 - t0) as f32 * 100.0 / c.ncpu() as f32;
        assert!(truth > 0.0, "burner 没有实际消耗 CPU，不能验证单位");
        assert!(
            s.load_worker >= truth * 0.5,
            "load_worker {} 远低于 ps 真值 {}（是否又把 tick 当了纳秒？）",
            s.load_worker,
            truth
        );
        assert!(
            s.load_worker <= truth * 2.0,
            "load_worker {} 超出真值 {} 两倍",
            s.load_worker,
            truth
        );
    }

    #[test]
    fn an_unavailable_timebase_fails_sampling_instead_of_assuming_nanoseconds() {
        let mut collector = MacCollector::new();
        collector.rusage_unit_ms = 0.0;
        assert!(matches!(
            collector.sample(&ProcIds::default(), 1_000),
            SampleResult::Failed(message) if message.contains("mach_timebase_info")
        ));
    }

    #[test]
    fn the_rusage_unit_is_the_mach_timebase() {
        // timebase 换算与平台一致：Intel 上 1 tick = 1 ns（= NS_TO_MS），
        // Apple Silicon 上 125/3 ns ≈ 41.67 × NS_TO_MS。物理上 tick 不小于 1 ns，
        // 也不太可能超过 1 µs——按这两个界卡，不写死平台。
        let unit = rusage_unit_ms();
        assert!(unit >= NS_TO_MS, "tick 不可能小于 1 ns：{unit}");
        assert!(unit <= NS_TO_MS * 1000.0, "换算系数异常放大：{unit}");
    }
}
