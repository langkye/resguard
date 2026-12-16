//! Linux `/proc` 的文本解析。纯函数，任何平台都能测。

/// `/proc/stat` 一行 CPU 时间，单位：时钟滴答。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    /// 解析 `cpu  …` 或 `cpu0 …` 行；标签不是 CPU 行或字段不足 8 个时返回 `None`。
    pub fn parse_line(line: &str) -> Option<CpuTimes> {
        let mut fields = line.split_ascii_whitespace();
        let label = fields.next()?;
        let is_cpu = label == "cpu"
            || label
                .strip_prefix("cpu")
                .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()));
        if !is_cpu {
            return None;
        }
        let mut v = [0u64; 8];
        for slot in &mut v {
            *slot = fields.next()?.parse().ok()?;
        }
        let [user, nice, system, idle, iowait, irq, softirq, steal] = v;
        Some(CpuTimes {
            user,
            nice,
            system,
            idle,
            iowait,
            irq,
            softirq,
            steal,
        })
    }

    /// 规格口径的"忙"：user + nice + system。iowait 不计入。
    pub fn busy(&self) -> u64 {
        self.user + self.nice + self.system
    }

    pub fn total(&self) -> u64 {
        self.busy() + self.idle + self.iowait + self.irq + self.softirq + self.steal
    }
}

/// 两个采样点的百分比：(忙, iowait)。总增量为 0 时返回 `None`。
pub fn diff_percent(prev: &CpuTimes, cur: &CpuTimes) -> Option<(f32, f32)> {
    let total = cur.total().checked_sub(prev.total())?;
    if total == 0 {
        return None;
    }
    let share = |then: u64, now: u64| {
        (now.saturating_sub(then) as f32 / total as f32 * 100.0).clamp(0.0, 100.0)
    };
    Some((
        share(prev.busy(), cur.busy()),
        share(prev.iowait, cur.iowait),
    ))
}

/// 解析 `/proc/stat`：第一行汇总 + 各核。
pub fn parse_stat(text: &str) -> Option<(CpuTimes, Vec<CpuTimes>)> {
    let mut aggregate = None;
    let mut cores = Vec::new();
    for line in text.lines() {
        let Some(times) = CpuTimes::parse_line(line) else {
            continue;
        };
        if line.starts_with("cpu ") {
            aggregate = Some(times);
        } else {
            cores.push(times);
        }
    }
    aggregate.map(|a| (a, cores))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemInfo {
    pub mem_total: u64,
    pub mem_available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

/// 解析 `/proc/meminfo`（kB → 字节）。缺少 `MemTotal` 或 `MemAvailable` 返回 `None`；没有 swap 时为 0。
pub fn parse_meminfo(text: &str) -> Option<MemInfo> {
    let kb = |key: &str| -> Option<u64> {
        let line = text.lines().find(|l| l.starts_with(key))?;
        line.split_ascii_whitespace().nth(1)?.parse().ok()
    };
    let mem_total = kb("MemTotal:")?;
    let mem_available = kb("MemAvailable:")?;
    let swap_total = kb("SwapTotal:").unwrap_or(0);
    Some(MemInfo {
        mem_total: mem_total * 1024,
        mem_available: mem_available * 1024,
        swap_total: swap_total * 1024,
        swap_used: swap_total.saturating_sub(kb("SwapFree:").unwrap_or(0)) * 1024,
    })
}

/// 解析 `/proc/loadavg` 的前三个数。
pub fn parse_loadavg(text: &str) -> Option<(f32, f32, f32)> {
    let mut numbers = text
        .split_ascii_whitespace()
        .map(|token| token.parse::<f32>().ok());
    let first = numbers.next()??;
    let second = numbers.next()??;
    let third = numbers.next()??;
    Some((first, second, third))
}

/// 解析 `/proc/<pid>/stat`，返回 (utime, stime)。进程名可能含空格与括号，所以从最后一个 `)` 之后取字段。
pub fn parse_pid_stat(text: &str) -> Option<(u64, u64)> {
    let after_comm = text.rsplit_once(')')?.1;
    // ')' 之后依次是 state ppid pgrp session tty_nr tpgid flags minflt cminflt majflt cmajflt utime stime
    let mut fields = after_comm.split_ascii_whitespace().skip(11);
    let utime = fields.next()?.parse().ok()?;
    let stime = fields.next()?.parse().ok()?;
    Some((utime, stime))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT_T0: &str = "cpu  100 0 100 700 0 0 100 0 0 0\ncpu0 50 0 50 350 0 0 50 0 0 0\ncpu1 50 0 50 350 0 0 50 0 0 0\nintr 12345\nctxt 6789\n";
    const STAT_T1: &str = "cpu  250 0 250 900 0 0 100 0 0 0\ncpu0 125 0 125 450 0 0 50 0 0 0\ncpu1 125 0 125 450 0 0 50 0 0 0\n";
    const MEMINFO: &str = "MemTotal:        2048000 kB\nMemFree:          400000 kB\nMemAvailable:    1228800 kB\nBuffers:           20000 kB\nSwapCached:        10000 kB\nSwapTotal:       1048576 kB\nSwapFree:         524288 kB\n";
    const PID_STAT: &str =
        "4242 (resguard wor) S 1 4242 4242 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 1 0 12 0\n";

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn parse_stat_returns_aggregate_and_each_core() {
        let (total, cores) = parse_stat(STAT_T0).unwrap();
        assert_eq!(total.user, 100);
        assert_eq!(cores.len(), 2);
        assert_eq!(cores[1].idle, 350);
    }

    #[test]
    fn parse_line_rejects_lines_that_are_not_cpu_time() {
        assert_eq!(CpuTimes::parse_line("intr 12345"), None);
        assert_eq!(CpuTimes::parse_line("cpu 1 2 3"), None);
    }

    #[test]
    fn busy_counts_user_nice_system_and_excludes_iowait() {
        let (t, _) = parse_stat(STAT_T0).unwrap();
        assert_eq!(t.busy(), 200);
        assert_eq!(t.total(), 1000);
    }

    #[test]
    fn diff_percent_is_busy_over_total_delta() {
        let (prev, prev_cores) = parse_stat(STAT_T0).unwrap();
        let (cur, cur_cores) = parse_stat(STAT_T1).unwrap();
        let (busy, iowait) = diff_percent(&prev, &cur).unwrap();
        assert!(close(busy, 60.0), "{busy}"); // 忙 +300，总量 +500
        assert!(close(iowait, 0.0));
        assert!(close(
            diff_percent(&prev_cores[0], &cur_cores[0]).unwrap().0,
            60.0
        ));
    }

    #[test]
    fn diff_percent_is_none_when_no_time_has_passed() {
        let (t, _) = parse_stat(STAT_T0).unwrap();
        assert_eq!(diff_percent(&t, &t), None);
    }

    #[test]
    fn parse_meminfo_converts_kb_to_bytes_and_derives_swap_used() {
        let mem = parse_meminfo(MEMINFO).unwrap();
        assert_eq!(mem.mem_total, 2048000 * 1024);
        assert_eq!(mem.mem_available, 1228800 * 1024);
        assert_eq!(mem.swap_total, 1048576 * 1024);
        assert_eq!(mem.swap_used, 524288 * 1024);
    }

    #[test]
    fn parse_meminfo_requires_total_and_available_and_allows_no_swap() {
        assert_eq!(parse_meminfo("MemTotal: 1 kB\n"), None);
        let mem = parse_meminfo("MemTotal: 100 kB\nMemAvailable: 40 kB\n").unwrap();
        assert_eq!((mem.swap_total, mem.swap_used), (0, 0));
    }

    #[test]
    fn parse_loadavg_reads_three_averages() {
        let load = parse_loadavg("0.52 0.58 0.59 1/234 5678\n").unwrap();
        assert!(close(load.0, 0.52) && close(load.1, 0.58) && close(load.2, 0.59));
        assert_eq!(parse_loadavg("garbage"), None);
    }

    #[test]
    fn parse_pid_stat_finds_cpu_fields_after_a_comm_with_spaces() {
        assert_eq!(parse_pid_stat(PID_STAT), Some((5, 3)));
        assert_eq!(parse_pid_stat("no comm here"), None);
    }
}
