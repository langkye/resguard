//! 时间的显示格式：stderr 日志与 TUI 共用。

/// Unix 毫秒 → UTC 的 `YYYY-MM-DD HH:MM:SS`。不看时区，所以结果处处相同；也是 `local` 失败时的退路。
pub fn utc(ms: i64) -> String {
    let secs = ms.div_euclid(1_000);
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let clock = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        clock / 3_600,
        clock / 60 % 60,
        clock % 60
    )
}

/// Unix 毫秒 → 本地时间的 `YYYY-MM-DD HH:MM:SS`。时区取系统的；系统给不出时退回 UTC。
#[cfg(unix)]
pub fn local(ms: i64) -> String {
    // 不写类型名：musl 目标上 `libc::time_t` 带 deprecated 标记，`-D warnings` 下是错误。类型由 `localtime_r` 的签名推出来
    let secs = ms.div_euclid(1_000) as _;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 tm 的合法初值
                                                          // SAFETY: 传入的是有效的 time_t 与可写的 tm；localtime_r 不用全局状态，线程安全。
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return utc(ms);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// Windows：unix 毫秒 → FILETIME（UTC，100ns，自 1601-01-01）→ `FileTimeToSystemTime`
/// → `SystemTimeToTzSpecificLocalTime`（规格 §6「实现时核实」：windows-sys 0.101 无
/// `SystemTimeToLocalTime`，按 WDK 的两步路径走）。任一步失败退回 UTC。
#[cfg(windows)]
pub fn local(ms: i64) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    /// 1601-01-01 与 1970-01-01 之间相差的 100ns 单位数（11 644 473 600 秒 × 10⁷）。
    const FILETIME_UNIX_EPOCH_OFFSET: i64 = 116_444_736_000_000_000;
    let ticks = ms * 10_000 + FILETIME_UNIX_EPOCH_OFFSET;
    let filetime = FILETIME {
        dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc_time: SYSTEMTIME = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法初值
                                                                  // SAFETY: 两个指针都指向本函数栈上的有效结构。
    if unsafe { FileTimeToSystemTime(&filetime, &mut utc_time) } == 0 {
        return utc(ms);
    }
    let mut local_time: SYSTEMTIME = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法初值
                                                                    // SAFETY: 首参 NULL 表示用系统当前时区；另两个指针指向栈上的有效结构。
    if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc_time, &mut local_time) } == 0
    {
        return utc(ms);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        local_time.wYear,
        local_time.wMonth,
        local_time.wDay,
        local_time.wHour,
        local_time.wMinute,
        local_time.wSecond
    )
}

/// 天数（1970-01-01 起算，可为负）→ 公历年月日。出自 Howard Hinnant 的 `civil_from_days`。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if m <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        m as u32,
        d as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_renders_the_calendar_date_and_the_clock() {
        assert_eq!(utc(0), "1970-01-01 00:00:00");
        assert_eq!(utc(1_797_292_800_000), "2026-12-15 00:00:00");
        assert_eq!(utc(959_999), "1970-01-01 00:15:59", "毫秒截到秒");
        assert_eq!(utc(951_782_400_000), "2000-02-29 00:00:00", "闰日");
        assert_eq!(utc(-1_000), "1969-12-31 23:59:59", "纪元之前");
    }

    #[test]
    fn local_time_keeps_the_shape_and_follows_the_instant() {
        // 2026-12-15 00:00:00 UTC。今天的时区偏移都是整分钟，所以秒数不随时区变
        let noon = 1_797_292_800_000;
        let first = local(noon);
        let later = local(noon + 1_000);
        assert_eq!((first.len(), &first[10..11]), (19, " "), "{first}");
        assert!(first.ends_with(":00"), "{first}");
        assert_eq!(
            (&later[..17], &later[17..]),
            (&first[..17], "01"),
            "晚一秒：只差秒数：{first} → {later}"
        );
    }
}
