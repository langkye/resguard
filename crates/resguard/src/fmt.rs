//! 数值的显示格式：命令行与 TUI 共用。网页有一份同约定的实现（`web/model.mjs`）。

/// 字节数 → `B` / `KiB` / `MiB` / `GiB` / `TiB`，保留一位小数；不足 1 KiB 时是整数字节。
pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut scaled = value as f64;
    let mut unit = 0;
    while scaled >= 1024.0 && unit < UNITS.len() - 1 {
        scaled /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value} B")
    } else {
        format!("{scaled:.1} {}", UNITS[unit])
    }
}

/// 毫秒时长 → 人读的形式：`45 秒`、`3 分 05 秒`、`2 小时 03 分`、`1 天 4 小时`。负数按 0 算。
pub fn duration(ms: i64) -> String {
    let secs = ms.max(0) / 1_000;
    let (mins, sec) = (secs / 60, secs % 60);
    let (hours, min) = (mins / 60, mins % 60);
    if secs < 60 {
        return format!("{secs} 秒");
    }
    if mins < 60 {
        return format!("{mins} 分 {sec:02} 秒");
    }
    if hours < 24 {
        return format!("{hours} 小时 {min:02} 分");
    }
    format!("{} 天 {} 小时", hours / 24, hours % 24)
}

/// 百分比，保留一位小数。
pub fn pct(value: f32) -> String {
    format!("{value:.1}")
}

/// `zone` 是英文标识，这里翻成文字。命令行与 TUI 共用；不认识的值原样给出。
pub fn zone_label(zone: &str) -> &str {
    match zone {
        "below" => "低于目标",
        "inside" => "死区内",
        "above" => "高于目标",
        "warmup" => "预热中",
        other => other,
    }
}

/// 内存维持的 `phase`，同上。
pub fn phase_label(phase: &str) -> &str {
    match phase {
        "normal" => "正常",
        "floor-tripped" => "安全底线已触发",
        "backoff" => "等待重填",
        "recovering" => "恢复中",
        other => other,
    }
}

/// `part` 占 `whole` 的百分比；`whole` 为 0（还没采到）时按 0 算。
pub fn ratio(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        return 0.0;
    }
    part as f32 / whole as f32 * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_pick_the_largest_unit_that_fits() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.0 KiB");
        assert_eq!(bytes(1_536), "1.5 KiB");
        assert_eq!(bytes(3 * (1 << 20)), "3.0 MiB");
        assert_eq!(bytes((1 << 30) + 512 * (1 << 20)), "1.5 GiB");
        assert_eq!(bytes(1 << 40), "1.0 TiB");
    }

    #[test]
    fn durations_read_like_a_clock() {
        assert_eq!(duration(0), "0 秒");
        assert_eq!(duration(45_999), "45 秒");
        assert_eq!(duration(185_000), "3 分 05 秒");
        assert_eq!(duration(7_380_000), "2 小时 03 分");
        assert_eq!(duration(100_800_000), "1 天 4 小时");
    }

    #[test]
    fn a_negative_duration_is_shown_as_zero() {
        assert_eq!(duration(-5_000), "0 秒");
    }

    #[test]
    fn zones_and_phases_are_translated_and_unknowns_pass_through() {
        assert_eq!(zone_label("below"), "低于目标");
        assert_eq!(zone_label("inside"), "死区内");
        assert_eq!(zone_label("above"), "高于目标");
        assert_eq!(zone_label("warmup"), "预热中");
        assert_eq!(zone_label("sideways"), "sideways");
        assert_eq!(phase_label("normal"), "正常");
        assert_eq!(phase_label("floor-tripped"), "安全底线已触发");
        assert_eq!(phase_label("backoff"), "等待重填");
        assert_eq!(phase_label("recovering"), "恢复中");
        assert_eq!(phase_label("puzzled"), "puzzled");
    }

    #[test]
    fn a_ratio_of_nothing_is_zero() {
        assert_eq!(ratio(0, 0), 0.0);
        assert_eq!(ratio(1 << 30, 4 << 30), 25.0);
    }
}
