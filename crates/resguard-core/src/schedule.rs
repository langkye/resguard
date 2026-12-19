//! 运行计划（P1）：窗口求值的纯函数。配置语义见 `config` 的 `[[schedule]]`；守护进程每拍喂墙钟进来，
//! 得到「当前窗口状态」，与手动开关做与门后交给既有控制律。时区由调用方给：守护进程用系统本地时区，
//! 测试喂固定偏移，结果不随测试机的时区漂。

use std::str::FromStr;

use chrono::{DateTime, Duration, LocalResult, NaiveDate, NaiveDateTime, TimeZone};

use croner::Cron;

/// 一天的毫秒数。
pub const DAY_MS: i64 = 86_400_000;

/// 把「数字 + 单位」拆开：单位是 s / m / h / d / w，数字是非负整数。其余写法都拒绝。
fn split_unit(text: &str) -> Result<(i64, &str), String> {
    let trimmed = text.trim();
    let (digits, unit) = trimmed
        .split_at_checked(trimmed.len().saturating_sub(1))
        .ok_or_else(|| format!("必须是「数字 + s/m/h/d/w」，实际 {text:?}"))?;
    if !matches!(unit, "s" | "m" | "h" | "d" | "w")
        || digits.is_empty()
        || !digits.chars().all(|c| c.is_ascii_digit())
    {
        return Err(format!("必须是「数字 + s/m/h/d/w」，实际 {text:?}"));
    }
    digits
        .parse::<i64>()
        .map(|value| (value, unit))
        .map_err(|_| format!("数字太大了：{text:?}"))
}

/// 解析时长字符串（如 `"30s"`、`"15m"`、`"2h"`、`"1d"`、`"1w"`）成毫秒。范围检查在 `config::validate`。
pub fn parse_duration(text: &str) -> Result<i64, String> {
    let (value, unit) = split_unit(text)?;
    let scale = match unit {
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => DAY_MS,
        _ => 7 * DAY_MS,
    };
    value
        .checked_mul(scale)
        .ok_or_else(|| format!("数字太大了：{text:?}"))
}

/// 固定速率的步长。小时／分钟按本地零点起算的当日网格；天／周按本地日历日（周一起算）取模。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EveryStep {
    Minutes(i64),
    Hours(i64),
    Days(i64),
    Weeks(i64),
}

impl EveryStep {
    fn parse(text: &str) -> Result<Self, String> {
        match split_unit(text) {
            Ok((value, "m")) => Ok(EveryStep::Minutes(value)),
            Ok((value, "h")) => Ok(EveryStep::Hours(value)),
            Ok((value, "d")) => Ok(EveryStep::Days(value)),
            Ok((value, "w")) => Ok(EveryStep::Weeks(value)),
            Ok((_, "s")) => Err(format!("every 不支持秒单位（最小 1m），实际 {text:?}")),
            Err(message) => Err(message),
            _ => unreachable!("split_unit 只放行 s/m/h/d/w"),
        }
    }

    fn describe(self) -> String {
        let (value, unit) = match self {
            EveryStep::Minutes(v) => (v, "m"),
            EveryStep::Hours(v) => (v, "h"),
            EveryStep::Days(v) => (v, "d"),
            EveryStep::Weeks(v) => (v, "w"),
        };
        format!("{value}{unit}")
    }

    /// 步长的毫秒数。
    pub fn ms(self) -> i64 {
        match self {
            EveryStep::Minutes(v) => v * 60_000,
            EveryStep::Hours(v) => v * 3_600_000,
            EveryStep::Days(v) => v * DAY_MS,
            EveryStep::Weeks(v) => v * 7 * DAY_MS,
        }
    }
}

/// 一条计划的触发：固定速率、cron 表达式或绝对时刻，三选一（解析时校验）。
#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    Every { step: EveryStep, raw: String },
    Cron { pattern: Box<Cron>, raw: String },
    At { naive: NaiveDateTime, raw: String },
}

impl Trigger {
    /// 从配置的三个字段解析；`every` / `cron` / `at` 必须恰好提供一个。
    pub fn parse(
        every: Option<&str>,
        cron: Option<&str>,
        at: Option<&str>,
    ) -> Result<Self, String> {
        let provided = [every.is_some(), cron.is_some(), at.is_some()]
            .into_iter()
            .filter(|p| *p)
            .count();
        if provided == 0 {
            return Err("every / cron / at 必须提供其中一个".into());
        }
        if provided > 1 {
            return Err("every / cron / at 只能提供其中一个".into());
        }
        if let Some(raw) = every {
            return Ok(Trigger::Every {
                step: EveryStep::parse(raw)?,
                raw: raw.trim().to_owned(),
            });
        }
        if let Some(raw) = cron {
            return Ok(Trigger::Cron {
                pattern: Box::new(Cron::from_str(raw.trim()).map_err(|e| e.to_string())?),
                raw: raw.trim().to_owned(),
            });
        }
        let raw = at.expect("已确认只有 at");
        let trimmed = raw.trim();
        let naive = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S")
            .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M"))
            .map_err(|_| format!("at 必须是 YYYY-MM-DDTHH:MM[:SS] 的本地时刻，实际 {raw:?}"))?;
        Ok(Trigger::At {
            naive,
            raw: trimmed.to_owned(),
        })
    }

    /// 展示用的触发描述，如 `every 2h`、`cron 0 8 * * 1-5`、`at 2030-01-01T08:00`。
    pub fn describe(&self) -> String {
        match self {
            Trigger::Every { step, .. } => format!("every {}", step.describe()),
            Trigger::Cron { raw, .. } => format!("cron {raw}"),
            Trigger::At { raw, .. } => format!("at {raw}"),
        }
    }
}

/// 一次求值出的窗口状态（4.7）：窗口与下次的开始时刻；一次性计划过期后全为 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// `now` 是否落在窗口 `[start, end)` 里（与计划开关无关）。
    pub in_window: bool,
    /// 窗口开始（Unix 毫秒）：在窗口内是本窗口，否则是下一个窗口；过期的一次性计划为 `None`。
    pub start_ms: Option<i64>,
    /// 与 `start_ms` 对应的窗口结束（Unix 毫秒）。
    pub end_ms: Option<i64>,
    /// 下一个开始时刻（Unix 毫秒）：窗口内是本窗口结束后的下一个，否则与 `start_ms` 相同。
    pub next_ms: Option<i64>,
    /// 一次性计划的时刻已整体过去。
    pub expired: bool,
}

/// 求值（4.1 接续规则）：找 `now − duration` 之后第一个触发时刻，落在 `now` 上即窗口活跃。
/// 每拍重算、不缓存状态：休眠唤醒、时钟跳变都自然自愈。
pub fn evaluate<Tz: TimeZone>(trigger: &Trigger, duration_ms: i64, now_ms: i64, tz: &Tz) -> Window {
    let candidate = next_after(trigger, now_ms.saturating_sub(duration_ms), tz);
    match candidate {
        Some(start) if start <= now_ms => {
            let end = start.saturating_add(duration_ms);
            Window {
                in_window: true,
                start_ms: Some(start),
                end_ms: Some(end),
                next_ms: next_after(trigger, end.saturating_sub(1), tz),
                expired: false,
            }
        }
        Some(next) => Window {
            in_window: false,
            start_ms: Some(next),
            end_ms: Some(next.saturating_add(duration_ms)),
            next_ms: Some(next),
            expired: false,
        },
        None => Window {
            in_window: false,
            start_ms: None,
            end_ms: None,
            next_ms: None,
            expired: true,
        },
    }
}

/// 严格晚于 `after_ms` 的下一个触发时刻（Unix 毫秒）。
fn next_after<Tz: TimeZone>(trigger: &Trigger, after_ms: i64, tz: &Tz) -> Option<i64> {
    match trigger {
        Trigger::Every { step, .. } => next_every(*step, after_ms, tz),
        Trigger::Cron { pattern, .. } => {
            let mut after = instant(after_ms, tz)?;
            loop {
                let found = pattern.find_next_occurrence(&after, false).ok()?;
                // croner 会把 DST 缺失时刻顺延到缺口之后；计划约定是跳过该次不存在的触发。
                if pattern.is_time_matching(&found).ok()? {
                    return Some(found.timestamp_millis());
                }
                after = found;
            }
        }
        Trigger::At { naive, .. } => {
            let at = resolve(naive, tz)?;
            (at > after_ms).then_some(at)
        }
    }
}

/// 固定速率的下一个触发时刻。
fn next_every<Tz: TimeZone>(step: EveryStep, after_ms: i64, tz: &Tz) -> Option<i64> {
    let date = instant(after_ms, tz)?.date_naive();
    match step {
        // 分钟／小时：本地零点起算的当日网格（不超过 24h），跨日从下一个零点重来
        EveryStep::Minutes(n) | EveryStep::Hours(n) => {
            let step_ms = match step {
                EveryStep::Minutes(v) => v * 60_000,
                _ => n * 3_600_000,
            };
            for offset in [-1, 0, 1, 2] {
                let Some(day) = date.checked_add_signed(Duration::days(offset)) else {
                    continue;
                };
                let midnight = day.and_hms_opt(0, 0, 0)?;
                let mut elapsed = 0;
                while elapsed < DAY_MS {
                    // 在本地墙钟上加步长后再解析时区，不能在 Unix 零点上加毫秒：DST 日会漂一小时。
                    let naive = midnight.checked_add_signed(Duration::milliseconds(elapsed))?;
                    if let Some(ts) = resolve(&naive, tz).filter(|ts| *ts > after_ms) {
                        return Some(ts);
                    }
                    elapsed += step_ms;
                }
            }
            None
        }
        // 天：本地日历日序号（1970-01-01 为 0）整除
        EveryStep::Days(n) => {
            let mut day = date;
            // 多看一个周期：下一网格日的零点可能因时区调整而不存在。
            for _ in 0..=2 * n + 1 {
                if day_index(day).rem_euclid(n) == 0 {
                    if let Some(ts) = midnight_of(day, tz) {
                        if ts > after_ms {
                            return Some(ts);
                        }
                    }
                }
                day = day.succ_opt()?;
            }
            None
        }
        // 周：本地周一起算的周序号整除，触发在该周一零点
        EveryStep::Weeks(n) => {
            let mut day = date;
            // 同样容许跳过一个不存在的周一零点。
            for _ in 0..=2 * 7 * n + 1 {
                let days_from_monday_epoch = day_index(day) + 3;
                if days_from_monday_epoch.rem_euclid(7) == 0
                    && days_from_monday_epoch.div_euclid(7).rem_euclid(n) == 0
                {
                    if let Some(ts) = midnight_of(day, tz) {
                        if ts > after_ms {
                            return Some(ts);
                        }
                    }
                }
                day = day.succ_opt()?;
            }
            None
        }
    }
}

/// 本地日历日距 1970-01-01 的天数（可为负）。
fn day_index(date: NaiveDate) -> i64 {
    date.signed_duration_since(NaiveDate::from_ymd_opt(1970, 1, 1).expect("合法日期"))
        .num_days()
}

/// 毫秒 → 时区里的时刻。真实时间戳总能换算；给不出的（如超出范围）按无触发处理。
fn instant<Tz: TimeZone>(ms: i64, tz: &Tz) -> Option<DateTime<Tz>> {
    tz.timestamp_millis_opt(ms).single()
}

/// 本地某日的零点（Unix 毫秒）。夏令时把零点跳过去的地区当天没有零点：按无触发处理。
fn midnight_of<Tz: TimeZone>(date: NaiveDate, tz: &Tz) -> Option<i64> {
    resolve(&date.and_hms_opt(0, 0, 0)?, tz)
}

/// 本地墙钟时刻 → Unix 毫秒。 ambiguous（秋季回拨的那一小时）取较早的一次。
fn resolve<Tz: TimeZone>(naive: &NaiveDateTime, tz: &Tz) -> Option<i64> {
    let dt = match tz.from_local_datetime(naive) {
        LocalResult::Single(dt) => dt,
        LocalResult::Ambiguous(earlier, _) => earlier,
        LocalResult::None => return None,
    };
    let ms = dt.timestamp_millis();
    // 系统时区库可能把缺口左边界作为旧偏移放行；往返核对，避免把不存在的零点顺延触发。
    (instant(ms, tz)?.naive_local() == *naive).then_some(ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, FixedOffset, NaiveDate};

    /// UTC+8：东八区，整数偏移、无夏令时，测试的期望值手算即可。
    fn tz() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    /// 本地墙钟（东八区）→ Unix 毫秒。
    fn ms(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
        tz().with_ymd_and_hms(y, mo, d, h, mi, s)
            .unwrap()
            .timestamp_millis()
    }

    /// 本地那一天的零点（东八区）。
    fn midnight(y: i32, mo: u32, d: u32) -> i64 {
        ms(y, mo, d, 0, 0, 0)
    }

    const MIN: i64 = 60_000;
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;

    #[test]
    fn durations_parse_with_a_single_unit() {
        assert_eq!(parse_duration("30s").unwrap(), 30_000);
        assert_eq!(parse_duration("15m").unwrap(), 15 * MIN);
        assert_eq!(parse_duration(" 2h ").unwrap(), 2 * HOUR);
        assert_eq!(parse_duration("1d").unwrap(), DAY);
        assert_eq!(parse_duration("1w").unwrap(), 7 * DAY);
        assert_eq!(parse_duration("0m").unwrap(), 0, "范围检查在 validate 里");
        for bad in ["", "1.5h", "5x", "h", "1 m", "1m30s", "-5m", "１ｈ"] {
            assert!(parse_duration(bad).is_err(), "应拒绝：{bad:?}");
        }
    }

    #[test]
    fn a_trigger_needs_exactly_one_of_every_cron_at() {
        assert!(Trigger::parse(Some("2h"), None, None).is_ok());
        assert!(Trigger::parse(None, Some("0 8 * * 1-5"), None).is_ok());
        assert!(Trigger::parse(None, None, Some("2030-01-01T08:00")).is_ok());
        assert!(Trigger::parse(None, None, None).is_err(), "一个都没有");
        assert!(Trigger::parse(Some("2h"), Some("0 8 * * *"), None).is_err());
        assert!(Trigger::parse(Some("2h"), None, Some("2030-01-01T08:00")).is_err());
        assert!(Trigger::parse(None, Some("0 8 * * *"), Some("2030-01-01T08:00")).is_err());
    }

    #[test]
    fn triggers_describe_their_source() {
        assert_eq!(
            Trigger::parse(Some("2h"), None, None).unwrap().describe(),
            "every 2h"
        );
        assert_eq!(
            Trigger::parse(None, Some("0 8 * * 1-5"), None)
                .unwrap()
                .describe(),
            "cron 0 8 * * 1-5"
        );
        assert_eq!(
            Trigger::parse(None, None, Some("2030-01-01T08:00"))
                .unwrap()
                .describe(),
            "at 2030-01-01T08:00"
        );
    }

    fn evaluate_str(
        every: Option<&str>,
        cron: Option<&str>,
        at: Option<&str>,
        duration_ms: i64,
        now_ms: i64,
    ) -> Window {
        let trigger = Trigger::parse(every, cron, at).unwrap();
        evaluate(&trigger, duration_ms, now_ms, &tz())
    }

    #[test]
    fn a_fixed_rate_aligns_to_the_local_clock_grid() {
        // 每 15 分钟、窗口 5 分钟：14:00–14:05 活跃，之后等 14:15
        let w = evaluate_str(Some("15m"), None, None, 5 * MIN, ms(2026, 12, 18, 14, 3, 0));
        assert!(w.in_window && !w.expired);
        assert_eq!(
            (w.start_ms, w.end_ms),
            (
                Some(ms(2026, 12, 18, 14, 0, 0)),
                Some(ms(2026, 12, 18, 14, 5, 0))
            )
        );
        assert_eq!(w.next_ms, Some(ms(2026, 12, 18, 14, 15, 0)));
        let w = evaluate_str(Some("15m"), None, None, 5 * MIN, ms(2026, 12, 18, 14, 6, 0));
        assert!(!w.in_window);
        assert_eq!(
            (w.start_ms, w.next_ms),
            (
                Some(ms(2026, 12, 18, 14, 15, 0)),
                Some(ms(2026, 12, 18, 14, 15, 0))
            )
        );
        // 整点触发的那一拍：半开区间 [start, end) 的左端算在窗口内
        let w = evaluate_str(
            Some("15m"),
            None,
            None,
            5 * MIN,
            ms(2026, 12, 18, 14, 15, 0),
        );
        assert!(w.in_window);
        // 窗口结束的那一拍：右端不算
        let w = evaluate_str(Some("15m"), None, None, 5 * MIN, ms(2026, 12, 18, 14, 5, 0));
        assert!(!w.in_window, "半开区间的右端点已经出窗");
    }

    #[test]
    fn an_hourly_grid_counts_from_local_midnight() {
        // 每 2 小时、窗口 15 分钟：网格 0、2、4…点
        let w = evaluate_str(
            Some("2h"),
            None,
            None,
            15 * MIN,
            ms(2026, 12, 18, 14, 10, 0),
        );
        assert!(w.in_window);
        assert_eq!(w.end_ms, Some(ms(2026, 12, 18, 14, 15, 0)));
        assert_eq!(
            w.next_ms,
            Some(ms(2026, 12, 18, 16, 0, 0)),
            "本窗口结束后的下一个开始"
        );
        let w = evaluate_str(Some("2h"), None, None, 15 * MIN, ms(2026, 12, 18, 1, 30, 0));
        assert!(!w.in_window);
        assert_eq!(w.start_ms, Some(ms(2026, 12, 18, 2, 0, 0)));
        // 网格对齐的是东八区的零点：01:00 不是 2 小时网格上的点
        let w = evaluate_str(Some("2h"), None, None, 15 * MIN, ms(2026, 12, 18, 1, 0, 1));
        assert!(!w.in_window);
    }

    #[test]
    fn a_daily_rate_fires_at_local_midnight_of_matching_days() {
        // 每 1 天、窗口 10 小时：今天 00:00–10:00
        let w = evaluate_str(
            Some("1d"),
            None,
            None,
            10 * HOUR,
            ms(2026, 12, 18, 9, 59, 0),
        );
        assert!(w.in_window);
        assert_eq!(w.start_ms, Some(midnight(2026, 12, 18)));
        assert_eq!(w.next_ms, Some(midnight(2026, 12, 19)));
        let w = evaluate_str(
            Some("1d"),
            None,
            None,
            10 * HOUR,
            ms(2026, 12, 18, 10, 0, 0),
        );
        assert!(!w.in_window, "10:00 已出窗");
        assert_eq!(w.start_ms, Some(midnight(2026, 12, 19)));
    }

    #[test]
    fn a_multi_day_rate_counts_calendar_days_from_the_epoch() {
        // 每 2 天：日序号（1970-01-01 为 0）取模。测试里用同一规则推期望值。
        let day_index = |y: i32, m: u32, d: u32| {
            NaiveDate::from_ymd_opt(y, m, d)
                .unwrap()
                .signed_duration_since(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap())
                .num_days()
        };
        // 找 2026-12-18 之后（含当天）第一个偶数日
        let mut day = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        while day_index(day.year(), day.month(), day.day()) % 2 != 0 {
            day = day.succ_opt().unwrap();
        }
        let expected = midnight(day.year(), day.month(), day.day());
        let now_offset = day
            .signed_duration_since(NaiveDate::from_ymd_opt(2026, 12, 18).unwrap())
            .num_days();
        let w = evaluate_str(
            Some("2d"),
            None,
            None,
            HOUR,
            ms(2026, 12, 18 + now_offset as u32, 0, 30, 0),
        );
        if now_offset == 0 {
            assert!(w.in_window, "当天就是触发日");
        }
        assert_eq!(w.start_ms, Some(expected));
        // 奇数日的白天：不活跃，等下一个偶数日
        if day_index(2026, 12, 19) % 2 != 0 {
            let w = evaluate_str(Some("2d"), None, None, HOUR, ms(2026, 12, 19, 12, 0, 0));
            assert!(!w.in_window);
            let next = if day_index(2026, 12, 21) % 2 == 0 {
                midnight(2026, 12, 21)
            } else {
                expected
            };
            assert_eq!(w.start_ms, Some(next));
        }
    }

    #[test]
    fn a_weekly_rate_fires_on_local_mondays() {
        // 每 1 周、窗口 1 小时：2026-12-14 是周一
        let w = evaluate_str(Some("1w"), None, None, HOUR, ms(2026, 12, 14, 0, 30, 0));
        assert!(w.in_window);
        assert_eq!(w.start_ms, Some(midnight(2026, 12, 14)));
        assert_eq!(w.next_ms, Some(midnight(2026, 12, 21)));
        // 周二不在窗口
        let w = evaluate_str(Some("1w"), None, None, HOUR, ms(2026, 12, 15, 0, 30, 0));
        assert!(!w.in_window);
        assert_eq!(w.start_ms, Some(midnight(2026, 12, 21)));
        // 每两周：12-14 那周触发，12-21 那周不触发
        let w = evaluate_str(Some("2w"), None, None, HOUR, ms(2026, 12, 21, 0, 30, 0));
        assert_eq!(w.start_ms, Some(midnight(2026, 12, 28)), "周序号取模");
    }

    #[test]
    fn cron_gives_window_starts_and_the_first_field_is_the_minute() {
        // 周一到周五的 08:00 开 10 小时
        let trigger = |now| evaluate_str(None, Some("0 8 * * 1-5"), None, 10 * HOUR, now);
        let w = trigger(ms(2026, 12, 18, 12, 0, 0)); // 周五
        assert!(w.in_window);
        assert_eq!(w.start_ms, Some(ms(2026, 12, 18, 8, 0, 0)));
        assert_eq!(w.end_ms, Some(ms(2026, 12, 18, 18, 0, 0)));
        assert_eq!(w.next_ms, Some(ms(2026, 12, 21, 8, 0, 0)), "周末不触发");
        assert!(!trigger(ms(2026, 12, 18, 18, 0, 0)).in_window, "18:00 出窗");
        let w = trigger(ms(2026, 12, 19, 9, 0, 0)); // 周六
        assert!(!w.in_window);
        assert_eq!(w.start_ms, Some(ms(2026, 12, 21, 8, 0, 0)));
    }

    #[test]
    fn cron_expressions_may_carry_a_seconds_field() {
        // 6 字段：秒 分 时 日 月 周 → 每天 08:30:00
        let w = evaluate_str(
            None,
            Some("0 30 8 * * *"),
            None,
            MIN,
            ms(2026, 12, 18, 8, 30, 0),
        );
        assert!(w.in_window);
        assert_eq!(w.start_ms, Some(ms(2026, 12, 18, 8, 30, 0)));
        let w = evaluate_str(
            None,
            Some("0 30 8 * * *"),
            None,
            MIN,
            ms(2026, 12, 18, 8, 29, 59),
        );
        assert!(!w.in_window);
    }

    #[test]
    fn a_one_shot_plan_covers_one_absolute_interval() {
        let at = ms(2030, 1, 1, 8, 0, 0);
        // 之前：待触发
        let w = evaluate_str(None, None, Some("2030-01-01T08:00"), HOUR, at - MIN);
        assert!(!w.in_window && !w.expired);
        assert_eq!((w.start_ms, w.end_ms), (Some(at), Some(at + HOUR)));
        assert_eq!(w.next_ms, Some(at), "还没到点：下次就是它");
        // 窗口中（含重启接续：从中间的任意时刻看都在窗口里）
        let w = evaluate_str(None, None, Some("2030-01-01T08:00"), HOUR, at + 30 * MIN);
        assert!(w.in_window && !w.expired);
        assert_eq!(w.next_ms, None, "一次性计划没有下一次");
        // 过后：已过期
        let w = evaluate_str(None, None, Some("2030-01-01T08:00"), HOUR, at + 2 * HOUR);
        assert!(!w.in_window && w.expired);
        assert_eq!(
            (w.start_ms, w.end_ms, w.next_ms),
            (None, None, None),
            "过期后窗口与下次都不可用"
        );
    }

    #[test]
    fn starting_mid_window_still_counts_as_active() {
        // 4.1 接续规则：每 1 小时开 30 分钟，14:20 重启照样接上 14:00 的窗口
        let w = evaluate_str(
            Some("1h"),
            None,
            None,
            30 * MIN,
            ms(2026, 12, 18, 14, 20, 0),
        );
        assert!(w.in_window);
        assert_eq!(w.start_ms, Some(ms(2026, 12, 18, 14, 0, 0)));
        assert_eq!(w.end_ms, Some(ms(2026, 12, 18, 14, 30, 0)));
    }

    #[test]
    fn a_minute_scale_plan_evaluates_across_day_boundaries() {
        // 23:58 的窗口跨到次日 00:01；网格按各自的本地零点对齐
        let w = evaluate_str(
            Some("2m"),
            None,
            None,
            3 * MIN,
            ms(2026, 12, 18, 23, 59, 30),
        );
        assert!(w.in_window);
        assert_eq!(w.start_ms, Some(ms(2026, 12, 18, 23, 58, 0)));
        let w = evaluate_str(Some("2m"), None, None, MIN, ms(2026, 12, 18, 23, 59, 0));
        assert!(!w.in_window);
        assert_eq!(
            w.next_ms,
            Some(ms(2026, 12, 19, 0, 0, 0)),
            "次日零点是新的网格原点"
        );
    }

    #[test]
    fn evaluating_uses_the_given_timezone_not_the_system_one() {
        // 同一规则换时区求值：UTC 1970-01-01 00:00 与东八区 2026-12-18 14:00
        // 都落在「本地两小时网格」的原点族上
        let trigger = Trigger::parse(Some("2h"), None, None).unwrap();
        let utc = FixedOffset::west_opt(0).unwrap();
        let w = evaluate(&trigger, MIN, 0, &utc);
        assert!(w.in_window, "UTC 1970-01-01 00:00 正在网格原点上");
        let w = evaluate(&trigger, MIN, ms(2026, 12, 18, 14, 0, 0), &tz());
        assert!(w.in_window, "东八区 14:00 也是本地网格点");
    }
}
