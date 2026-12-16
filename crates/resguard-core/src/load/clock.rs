//! 读时钟的抽象。真实实现走 libc，测试用 `FakeClock`。

use std::sync::atomic::{AtomicI64, Ordering};

pub trait CpuClock: Send + Sync {
    /// 本线程已经用掉的 CPU 时间（微秒）。
    fn thread_cpu_us(&self) -> i64;
    /// 单调时钟（微秒）。
    fn monotonic_us(&self) -> i64;
}

pub struct SystemClock;

impl CpuClock for SystemClock {
    fn thread_cpu_us(&self) -> i64 {
        cpu_us()
    }

    fn monotonic_us(&self) -> i64 {
        clock_us(libc::CLOCK_MONOTONIC)
    }
}

/// Linux：本线程的 CPU 时间。
#[cfg(target_os = "linux")]
fn cpu_us() -> i64 {
    clock_us(libc::CLOCK_THREAD_CPUTIME_ID)
}

/// macOS 的 `clock_gettime` 没有线程 CPU 时钟。worker 只有一个干活的线程（读控制帧的线程阻塞在读上），
/// 用进程 CPU 时间代替，与线程 CPU 时间只差每秒几微秒。macOS 只是开发环境。
#[cfg(target_os = "macos")]
fn cpu_us() -> i64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 rusage 的合法初值
                                                                 // SAFETY: 传入有效的 rusage 缓冲区。
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return 0;
    }
    let user = usage.ru_utime.tv_sec as i64 * 1_000_000 + usage.ru_utime.tv_usec as i64;
    let system = usage.ru_stime.tv_sec as i64 * 1_000_000 + usage.ru_stime.tv_usec as i64;
    user + system
}

fn clock_us(clock_id: libc::clockid_t) -> i64 {
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 timespec 的合法值
                                                                // SAFETY: 传入有效的 timespec 缓冲区。
    if unsafe { libc::clock_gettime(clock_id, &mut ts) } != 0 {
        return 0;
    }
    ts.tv_sec as i64 * 1_000_000 + ts.tv_nsec as i64 / 1000
}

/// 测试用：每读一次前进一个固定步长，使"忙到预算用完"可以确定性地结束。
/// 线程 CPU 时间与单调时钟共用同一个计数。
pub struct FakeClock {
    ticks_us: AtomicI64,
    quantum_us: i64,
}

impl FakeClock {
    pub fn new(quantum_us: i64) -> Self {
        Self {
            ticks_us: AtomicI64::new(0),
            quantum_us,
        }
    }

    /// 到目前为止走过的微秒数。
    pub fn elapsed_us(&self) -> i64 {
        self.ticks_us.load(Ordering::SeqCst)
    }

    fn tick(&self) -> i64 {
        self.ticks_us.fetch_add(self.quantum_us, Ordering::SeqCst) + self.quantum_us
    }
}

impl CpuClock for FakeClock {
    fn thread_cpu_us(&self) -> i64 {
        self.tick()
    }

    fn monotonic_us(&self) -> i64 {
        self.tick()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fake_clock_advances_by_one_quantum_per_read() {
        let clock = FakeClock::new(1_000);
        assert_eq!(clock.thread_cpu_us(), 1_000);
        assert_eq!(clock.thread_cpu_us(), 2_000);
        assert_eq!(clock.elapsed_us(), 2_000);
    }

    #[test]
    fn the_system_clock_advances() {
        let clock = SystemClock;
        let (mono, cpu) = (clock.monotonic_us(), clock.thread_cpu_us());
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(20) {
            std::hint::black_box(start.elapsed());
        }
        assert!(clock.monotonic_us() - mono >= 20_000);
        assert!(clock.thread_cpu_us() - cpu > 0);
    }
}
