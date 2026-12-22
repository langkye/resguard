//! 配置：TOML 加载、校验（L9）、默认值。加载与热重载共用同一套校验。热重载的去重在 `reload`，
//! 文件监听在 `watch`（子计划 3 追加）。

pub mod reload;
pub mod watch;

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// 内存到达目标时，MemAvailable 必须离恢复线还留有余量：底线 + 3% 迟滞，再留 5% 给内核与不可归类的占用。
pub const MEMORY_HEADROOM_PERCENT: f32 = 8.0;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub control: ControlSection,
    pub memory: MemorySection,
    pub store: StoreSection,
    pub api: ApiSection,
    /// 运行计划（P1）：数组表，当前实现最多一条；没有就常开维持。
    pub schedule: Vec<ScheduleSection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ControlSection {
    pub enabled: bool,
    pub target_cpu: f32,
    pub deadband: f32,
    /// 0 = 跟随可见核数。
    pub max_workers: u32,
    /// Phase 1 忽略（可选 cgroup 硬上限推迟到 Phase 2，定案 1b）。
    pub max_cpu_share: f32,
    /// 目标软上限（%）：`target_cpu` 与各端运行时调目标都不得超过它。没写时缺省
    /// `max(90, target_cpu)`——升级到带软上限的版本，老配置的高目标（如 95）不报错，上限即当前目标。
    /// 只经配置文件修改（`ControlPatch` 不含此字段）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_target_cpu: Option<f32>,
}

impl Default for ControlSection {
    fn default() -> Self {
        Self {
            enabled: true,
            target_cpu: 30.0,
            deadband: 5.0,
            max_workers: 0,
            max_cpu_share: 0.0,
            max_target_cpu: None,
        }
    }
}

impl ControlSection {
    /// 生效的目标上限：显式写的 `max_target_cpu` 严格生效；没写时按本节的 `target_cpu`
    /// 取 `max(90, target_cpu)`（升级安全：上限不低于配置里已有的目标）。
    pub fn effective_max_target_cpu(&self) -> f32 {
        self.max_target_cpu
            .unwrap_or(self.target_cpu.max(limits::DEFAULT_MAX_TARGET_CPU))
    }

    /// 校验 `target` 不超过以本节为锚的生效上限。配置文件校验时锚就是文件自身（缺省上限
    /// 恒不低于文件里的目标，天然满足）；运行时改目标时锚是配置文件里的节——新目标不算数，
    /// 否则缺省上限按新目标现算，对 PUT 就永远不设防了。
    pub fn ensure_target_within_cap(&self, target: f32) -> Result<(), ConfigError> {
        let cap = self.effective_max_target_cpu();
        if target <= cap {
            return Ok(());
        }
        let (provenance, verb) = match self.max_target_cpu {
            Some(_) => (format!("control.max_target_cpu = {cap:.1}"), "调大"),
            None if cap == limits::DEFAULT_MAX_TARGET_CPU => ("缺省 90".to_owned(), "设置"),
            None => (format!("上限随配置里的目标 {:.1}", self.target_cpu), "设置"),
        };
        Err(ConfigError {
            field: "control.target_cpu".into(),
            message: format!(
                "{target:.1} 超过上限 {cap:.1}（{provenance}；需要更高目标时在配置文件{verb} control.max_target_cpu）"
            ),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemorySection {
    pub enabled: bool,
    pub target_percent: f32,
    pub deadband_percent: f32,
    pub safety_floor_percent: f32,
}

impl Default for MemorySection {
    fn default() -> Self {
        Self {
            enabled: true,
            target_percent: 40.0,
            deadband_percent: 3.0,
            safety_floor_percent: 12.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StoreSection {
    pub path: String,
    pub retention_days: u32,
    pub auto_cleanup: bool,
}

impl Default for StoreSection {
    fn default() -> Self {
        Self {
            // unix：`~` 按 HOME 展开到 ~/.local/share/resguard/；
            // Windows：按 %LOCALAPPDATA%（服务下退 %ProgramData%）展开（规格 D9）
            #[cfg(not(windows))]
            path: "~/.local/share/resguard/history.db".into(),
            #[cfg(windows)]
            path: "~/resguard/history.db".into(),
            retention_days: 7,
            auto_cleanup: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiSection {
    pub http_enabled: bool,
    pub http_listen: String,
}

impl Default for ApiSection {
    fn default() -> Self {
        Self {
            http_enabled: true,
            http_listen: "127.0.0.1:7788".into(),
        }
    }
}

/// 一条运行计划：触发（every / cron / at 三选一）+ 窗口时长。窗口内照常维持，窗口外暂停维持
/// （回收 worker、释放 holder；监控与面板照常）。档位与多条计划是第二期，不留半成品字段。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScheduleSection {
    /// 计划总开关：关着时不门控（等同没有计划），四端可拨动并写回本文件。
    pub enabled: bool,
    /// 固定速率，如 `"2h"`；本地墙钟网格对齐（零点／周一）。
    pub every: Option<String>,
    /// cron 起始表达式，5 或 6 字段（分 时 日 月 周[ 秒]），本地时区。
    pub cron: Option<String>,
    /// 一次性绝对本地时刻，`"2030-01-01T08:00"`；不持久化跨重启（时刻已过自然不再触发）。
    pub at: Option<String>,
    /// 每个窗口的时长，如 `"15m"`。
    pub duration: String,
}

impl Default for ScheduleSection {
    fn default() -> Self {
        Self {
            enabled: true,
            every: None,
            cron: None,
            at: None,
            duration: "1h".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigError {
    /// 出错字段的 TOML 路径，如 `control.target_cpu`；解析错误时为空串。
    pub field: String,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.field, self.message)
        }
    }
}

/// 基线没有给出的取值范围（L9）集中在这里。
pub mod limits {
    pub const TARGET_CPU: (f32, f32) = (1.0, 99.0);
    pub const MAX_TARGET_CPU: (f32, f32) = (1.0, 99.0);
    /// `max_target_cpu` 没写时的上限底数：生效上限 = max(90, target_cpu)。
    pub const DEFAULT_MAX_TARGET_CPU: f32 = 90.0;
    pub const DEADBAND: (f32, f32) = (0.0, 20.0);
    pub const MAX_WORKERS: u32 = 1024;
    pub const MAX_CPU_SHARE: (f32, f32) = (0.0, 100.0);
    pub const TARGET_PERCENT: (f32, f32) = (1.0, 99.0);
    pub const DEADBAND_PERCENT: (f32, f32) = (0.0, 20.0);
    pub const SAFETY_FLOOR_PERCENT: (f32, f32) = (1.0, 50.0);
    pub const RETENTION_DAYS: (u32, u32) = (1, 3650);
    /// `schedule.every` 的取值范围（毫秒）：1 分钟到 31 天。
    pub const SCHEDULE_EVERY: (i64, i64) = (60_000, 31 * 86_400_000);
    /// 分钟/小时步长的当日网格上限：1440m = 24h = 一天；更长的周期请用 d/w 单位。
    pub const SCHEDULE_STEP_DAY_MINUTES: i64 = 1440;
    pub const SCHEDULE_STEP_DAY_HOURS: i64 = 24;
    /// `schedule.duration` 的取值范围（毫秒）：1 秒到 7 天。
    pub const SCHEDULE_DURATION: (i64, i64) = (1_000, 7 * 86_400_000);
}

/// CPU 目标对死区的合法性：必须严格落在死区窗口里（`validate` 现行的 cross-field 规则）。
pub fn cpu_target_valid(target: f32, deadband: f32) -> bool {
    target > deadband && target < 100.0 - deadband
}

/// 内存目标对安全底线与预留的合法性（`validate` 现行的 cross-field 规则）。
pub fn memory_target_valid(target: f32, safety_floor_percent: f32) -> bool {
    target + safety_floor_percent + MEMORY_HEADROOM_PERCENT <= 100.0
}

/// CPU 目标步进的整数边界：区间内每个整数都能过 `validate` 与软上限检查，区间外都不能。
/// `max_target_cpu` 是以配置文件为锚的生效软上限（与 `ControlSection::ensure_target_within_cap`
/// 同一个锚）：上界取「死区允许的最大整数」与「软上限允许的最大整数」的较小者。只对
/// `validate` 限定过的输入（deadband、上限都在各自 limits 内）有意义。
pub fn cpu_target_step_bounds(deadband: f32, max_target_cpu: f32) -> (u32, u32) {
    let low = 1u32.max(deadband.floor() as u32 + 1);
    let high = 99u32
        .min((100.0 - deadband).ceil() as u32 - 1)
        .min(max_target_cpu.floor() as u32);
    (low, high)
}

/// 内存目标步进的整数边界，同上；内存目标没有软上限。
pub fn memory_target_step_bounds(safety_floor_percent: f32) -> (u32, u32) {
    let high = 99u32.min((100.0 - MEMORY_HEADROOM_PERCENT - safety_floor_percent).floor() as u32);
    (1, high)
}

/// 解析并校验一段 TOML 文本。
pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let cfg: Config = toml::from_str(text).map_err(|e| ConfigError {
        field: String::new(),
        message: format!("TOML 解析失败：{e}"),
    })?;
    validate(&cfg)?;
    Ok(cfg)
}

pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|e| ConfigError {
        field: String::new(),
        message: format!("读取配置失败：{e}"),
    })?;
    parse(&text)
}

pub fn validate(cfg: &Config) -> Result<(), ConfigError> {
    // Windows 第一步不做负载维持（规格 §7）：开着就拒。启动时 parse→validate 拒启；
    // 运行时修改（settings.set_control/set_memory 校验候选）走同一个 validate，
    // 所以 API 开关也会被 400——平台规则只有这一处（单一来源）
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
    let c = &cfg.control;
    in_range("control.target_cpu", c.target_cpu, limits::TARGET_CPU)?;
    if let Some(cap) = c.max_target_cpu {
        in_range("control.max_target_cpu", cap, limits::MAX_TARGET_CPU)?;
    }
    // 目标不得超过生效上限：显式上限在这里拦；缺省上限（没写时 = max(90, target_cpu)）
    // 恒不低于文件里的目标，对配置文件天然满足（升级安全）。运行时改目标时由
    // `Settings::set_control` 锚在配置文件上再校验一次。
    c.ensure_target_within_cap(c.target_cpu)?;
    in_range("control.deadband", c.deadband, limits::DEADBAND)?;
    // 跨字段：死区上下界必须落在 0–100 内
    if !cpu_target_valid(c.target_cpu, c.deadband) {
        return Err(ConfigError {
            field: "control.deadband".into(),
            message: format!(
                "必须小于 min(target_cpu, 100 − target_cpu)，实际 {}",
                c.deadband
            ),
        });
    }
    if c.max_workers > limits::MAX_WORKERS {
        return Err(ConfigError {
            field: "control.max_workers".into(),
            message: format!("必须不超过 {}", limits::MAX_WORKERS),
        });
    }
    in_range(
        "control.max_cpu_share",
        c.max_cpu_share,
        limits::MAX_CPU_SHARE,
    )?;

    let m = &cfg.memory;
    in_range(
        "memory.target_percent",
        m.target_percent,
        limits::TARGET_PERCENT,
    )?;
    in_range(
        "memory.deadband_percent",
        m.deadband_percent,
        limits::DEADBAND_PERCENT,
    )?;
    in_range(
        "memory.safety_floor_percent",
        m.safety_floor_percent,
        limits::SAFETY_FLOOR_PERCENT,
    )?;
    // 跨字段：内存到达目标时不能贴近安全底线
    if !memory_target_valid(m.target_percent, m.safety_floor_percent) {
        return Err(ConfigError {
            field: "memory.target_percent".into(),
            message: format!(
                "target_percent + safety_floor_percent 须不超过 {}",
                100.0 - MEMORY_HEADROOM_PERCENT
            ),
        });
    }

    let s = &cfg.store;
    if !(limits::RETENTION_DAYS.0..=limits::RETENTION_DAYS.1).contains(&s.retention_days) {
        return Err(ConfigError {
            field: "store.retention_days".into(),
            message: format!(
                "必须在 {}–{} 之间",
                limits::RETENTION_DAYS.0,
                limits::RETENTION_DAYS.1
            ),
        });
    }
    if s.path.is_empty() {
        return Err(ConfigError {
            field: "store.path".into(),
            message: "不能为空；绝对路径、~ 开头或相对路径（相对本配置文件所在目录）都行".into(),
        });
    }

    let a = &cfg.api;
    let addr = std::net::SocketAddr::from_str(&a.http_listen).map_err(|_| ConfigError {
        field: "api.http_listen".into(),
        message: format!("必须是 IP:端口，实际 {}", a.http_listen),
    })?;
    if !addr.ip().is_loopback() {
        return Err(ConfigError {
            field: "api.http_listen".into(),
            message: format!("只允许绑定回环地址，实际 {}", a.http_listen),
        });
    }
    if addr.port() == 0 {
        return Err(ConfigError {
            field: "api.http_listen".into(),
            message: "端口不能为 0".into(),
        });
    }

    validate_schedule(cfg)?;
    Ok(())
}

/// `[[schedule]]` 的校验：条数上限、触发三选一、区间、固定速率时 duration 必须小于 every、cron 即时解析。
/// 与其他节同一套错误形状（字段路径 + 原因），文件与 API 报的是同一份。
fn validate_schedule(cfg: &Config) -> Result<(), ConfigError> {
    let Some(section) = cfg.schedule.first() else {
        return Ok(());
    };
    if cfg.schedule.len() > 1 {
        return Err(ConfigError {
            field: "schedule".into(),
            message: "当前实现最多一条 [[schedule]]；多条计划并存属第二期".into(),
        });
    }
    let duration =
        crate::schedule::parse_duration(&section.duration).map_err(|message| ConfigError {
            field: "schedule.duration".into(),
            message,
        })?;
    if !(limits::SCHEDULE_DURATION.0..=limits::SCHEDULE_DURATION.1).contains(&duration) {
        return Err(ConfigError {
            field: "schedule.duration".into(),
            message: format!(
                "必须在 {}–{} 之间",
                describe_duration(limits::SCHEDULE_DURATION.0),
                describe_duration(limits::SCHEDULE_DURATION.1)
            ),
        });
    }
    let (every, cron, at) = (
        section.every.as_deref(),
        section.cron.as_deref(),
        section.at.as_deref(),
    );
    let provided = [every.is_some(), cron.is_some(), at.is_some()]
        .into_iter()
        .filter(|p| *p)
        .count();
    if provided != 1 {
        return Err(ConfigError {
            field: "schedule".into(),
            message: "every / cron / at 必须恰好提供其中一个".into(),
        });
    }
    // 各触发各自解析，字段名落在具体的键上
    let trigger = if let Some(raw) = every {
        crate::schedule::Trigger::parse(Some(raw), None, None).map_err(|message| ConfigError {
            field: "schedule.every".into(),
            message,
        })?
    } else if let Some(raw) = cron {
        crate::schedule::Trigger::parse(None, Some(raw), None).map_err(|message| ConfigError {
            field: "schedule.cron".into(),
            message,
        })?
    } else {
        let raw = at.expect("已确认只有 at");
        crate::schedule::Trigger::parse(None, None, Some(raw)).map_err(|message| ConfigError {
            field: "schedule.at".into(),
            message,
        })?
    };
    if let crate::schedule::Trigger::Every { step, raw } = &trigger {
        // 分钟/小时是「当日网格」（每天从本地零点排起）：超过一天的步长只会每天触发一次，
        // 与「每 30 小时」的直觉静默不符，在校验边界直接拒绝；毫秒范围检查保留。
        let unit = match step {
            crate::schedule::EveryStep::Minutes(m) if *m > limits::SCHEDULE_STEP_DAY_MINUTES => {
                "分钟"
            }
            crate::schedule::EveryStep::Hours(h) if *h > limits::SCHEDULE_STEP_DAY_HOURS => "小时",
            _ => "",
        };
        if !unit.is_empty() {
            return Err(ConfigError {
                field: "schedule.every".into(),
                message: format!(
                    "{unit}步长不能超过一天（m ≤ {}、h ≤ {}），更长周期请用 d/w 单位，实际 {raw}",
                    limits::SCHEDULE_STEP_DAY_MINUTES,
                    limits::SCHEDULE_STEP_DAY_HOURS
                ),
            });
        }
        let every = crate::schedule::parse_duration(raw).map_err(|message| ConfigError {
            field: "schedule.every".into(),
            message,
        })?;
        if !(limits::SCHEDULE_EVERY.0..=limits::SCHEDULE_EVERY.1).contains(&every) {
            return Err(ConfigError {
                field: "schedule.every".into(),
                message: format!(
                    "必须在 {}–{} 之间，实际 {raw}",
                    describe_duration(limits::SCHEDULE_EVERY.0),
                    describe_duration(limits::SCHEDULE_EVERY.1)
                ),
            });
        }
        if duration >= every {
            return Err(ConfigError {
                field: "schedule.duration".into(),
                message: format!("必须小于 every（{raw}），否则窗口首尾相接、等价常开"),
            });
        }
    }
    Ok(())
}

/// 校验错误里的时长写法：毫秒数 → `1m` / `7d` 这样的最短整单位表示。
fn describe_duration(ms: i64) -> String {
    for (unit, scale) in [
        ("w", 7 * 86_400_000i64),
        ("d", 86_400_000),
        ("h", 3_600_000),
        ("m", 60_000),
    ] {
        if ms % scale == 0 && ms / scale > 0 {
            return format!("{}{}", ms / scale, unit);
        }
    }
    format!("{}s", ms / 1000)
}

fn in_range(field: &str, value: f32, (low, high): (f32, f32)) -> Result<(), ConfigError> {
    if !value.is_finite() || value < low || value > high {
        return Err(ConfigError {
            field: field.into(),
            message: format!("必须在 {low}–{high} 之间，实际 {value}"),
        });
    }
    Ok(())
}

/// `max_workers = 0` 表示跟随可见核数（规格 §4.1，2026-12-16 起；此前是 `min(核数, 4)`）。
pub fn max_workers_or_default(configured: u32, ncpu: usize) -> u32 {
    if configured == 0 {
        (ncpu as u32).max(1)
    } else {
        configured
    }
}

/// 把 `~` 展开成 `home`；其他路径原样返回。`~` 开头而没有 `home` 时返回 `None`。
pub fn expand_path(raw: &str, home: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let Some(rest) = raw.strip_prefix('~') else {
        return Some(PathBuf::from(raw));
    };
    let mut path = PathBuf::from(home?);
    path.push(rest.trim_start_matches('/'));
    Some(path)
}

/// 平台化测试夹具（仅测试编译）：Windows 第一步要求两个维持开关都关着（规格 §7），
/// `q` 把夹具文本里 `[control]`/`[memory]` 的 enabled 整理成 false（已有的开关行改掉、
/// 缺的在表头后补上、缺的表补在文末），其余文本原样；unix 原样返回。
/// 与 `resguard` crate 的 `daemon::fixture::q` 是同一套变换（跨 crate 各持一份测试件）。
#[cfg(test)]
pub(crate) fn q(text: &str) -> String {
    #[cfg(windows)]
    {
        maintenance_off(text)
    }
    #[cfg(not(windows))]
    {
        text.to_owned()
    }
}

/// 变换本体（Windows 编译；unix 上夹具本来就合法，`q` 不经过它）。
#[cfg(all(test, windows))]
fn maintenance_off(text: &str) -> String {
    // 预扫：两个维持表是否出现、是否已有 enabled 行（有就不在表头再补，避免重复键）
    let mut control_seen = false;
    let mut memory_seen = false;
    let mut control_has = false;
    let mut memory_has = false;
    let mut section = "";
    for line in text.lines() {
        match line.trim() {
            "[control]" => {
                control_seen = true;
                section = "control";
            }
            "[memory]" => {
                memory_seen = true;
                section = "memory";
            }
            _ if line.trim_start().starts_with('[') => section = "",
            _ => {}
        }
        if matches!(section, "control" | "memory")
            && line.contains('=')
            && line
                .trim()
                .split('=')
                .next()
                .is_some_and(|key| key.trim() == "enabled")
        {
            if section == "control" {
                control_has = true;
            } else {
                memory_has = true;
            }
        }
    }

    let mut out = String::with_capacity(text.len() + 48);
    section = "";
    for line in text.lines() {
        match line.trim() {
            "[control]" => {
                section = "control";
                out.push_str(line);
                out.push('\n');
                if !control_has {
                    out.push_str("enabled = false\n");
                }
                continue;
            }
            "[memory]" => {
                section = "memory";
                out.push_str(line);
                out.push('\n');
                if !memory_has {
                    out.push_str("enabled = false\n");
                }
                continue;
            }
            _ if line.trim_start().starts_with('[') => section = "",
            _ => {}
        }
        if matches!(section, "control" | "memory")
            && line.contains('=')
            && line
                .trim()
                .split('=')
                .next()
                .is_some_and(|key| key.trim() == "enabled")
        {
            out.push_str("enabled = false\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }

    // 缺的表补在文末（前面空一行，与 toml_edit 追加新表的排版一致）
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    for (header, seen) in [("[control]", control_seen), ("[memory]", memory_seen)] {
        if seen {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(header);
        out.push_str("\nenabled = false\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// 与仓库首页「配置」一节的示例逐项一致（去掉注释）。store.path 的默认值按平台分叉（规格 D9）。
    #[cfg(not(windows))]
    const README: &str = r#"
[control]
enabled = true
target_cpu = 30.0
deadband = 5.0
max_workers = 0
max_cpu_share = 0.0

[memory]
enabled = true
target_percent = 40.0
deadband_percent = 3.0
safety_floor_percent = 12.0

[store]
path = "~/.local/share/resguard/history.db"
retention_days = 7
auto_cleanup = true

[api]
http_enabled = true
http_listen = "127.0.0.1:7788"
"#;

    #[cfg(windows)]
    const README: &str = r#"
[control]
enabled = true
target_cpu = 30.0
deadband = 5.0
max_workers = 0
max_cpu_share = 0.0

[memory]
enabled = true
target_percent = 40.0
deadband_percent = 3.0
safety_floor_percent = 12.0

[store]
path = "~/resguard/history.db"
retention_days = 7
auto_cleanup = true

[api]
http_enabled = true
http_listen = "127.0.0.1:7788"
"#;

    fn err(text: &str) -> ConfigError {
        parse(text).expect_err("应被拒绝")
    }

    // unix：空文件给 README 默认值（维持开着是合法的）。Windows 分支见下一条
    #[cfg(not(windows))]
    #[test]
    fn an_empty_file_gives_the_readme_defaults() {
        assert_eq!(parse("").unwrap(), Config::default());
    }

    /// Windows 第一步：空文件给 README 默认值，而默认维持开着 → 平台规则整体拒启（规格 §7/D2）；
    /// 开关关掉后其余默认值仍须与文档一致。
    #[cfg(windows)]
    #[test]
    fn an_empty_file_is_refused_and_agrees_with_the_documented_defaults_once_off() {
        assert_eq!(err("").field, "control.enabled");
        let config = parse(&q("")).unwrap();
        assert_eq!(
            config.control,
            ControlSection {
                enabled: false,
                ..Default::default()
            }
        );
        assert_eq!(
            config.memory,
            MemorySection {
                enabled: false,
                ..Default::default()
            }
        );
        assert_eq!(config.store, StoreSection::default());
        assert_eq!(config.api, ApiSection::default());
    }

    // Windows 第一步不做负载维持（规格 §7）：只在本平台编译（红绿见 Windows CI 作业）
    #[cfg(windows)]
    #[test]
    fn windows_refuses_enabled_maintenance() {
        let mut config = Config::default();
        config.control.enabled = true;
        let error = validate(&config).unwrap_err();
        assert_eq!(error.field, "control.enabled");
        assert!(
            error.message.contains("Windows 第一步不支持负载维持"),
            "{error}"
        );

        let mut config = Config::default();
        config.control.enabled = false;
        config.memory.enabled = true;
        let error = validate(&config).unwrap_err();
        assert_eq!(error.field, "memory.enabled");
        assert!(
            error.message.contains("Windows 第一步不支持内存维持"),
            "{error}"
        );

        let mut config = Config::default();
        config.control.enabled = false;
        config.memory.enabled = false;
        assert!(validate(&config).is_ok(), "关着就合法");
    }

    // unix：README 示例与默认值一致（维持开着合法）。Windows 分支见下一条
    #[cfg(not(windows))]
    #[test]
    fn the_readme_example_parses_to_the_same_defaults() {
        assert_eq!(parse(README).unwrap(), Config::default());
    }

    /// Windows：README（维持开着）按平台规则拒启；开关关掉后其余默认值与 README 一致。
    #[cfg(windows)]
    #[test]
    fn the_readme_example_is_refused_and_agrees_with_the_defaults_once_off() {
        assert_eq!(err(README).field, "control.enabled");
        let mut expected = Config::default();
        expected.control.enabled = false;
        expected.memory.enabled = false;
        assert_eq!(parse(&q(README)).unwrap(), expected);
    }

    #[test]
    fn an_unknown_key_is_rejected() {
        let e = err("[control]\ntarget = 30.0\n");
        assert!(e.message.contains("unknown field"), "{e}");
    }

    #[test]
    fn out_of_range_values_name_the_offending_field() {
        for (text, field) in [
            ("[control]\ntarget_cpu = 0.5\n", "control.target_cpu"),
            ("[control]\ntarget_cpu = 100.0\n", "control.target_cpu"),
            ("[control]\ndeadband = 25.0\n", "control.deadband"),
            ("[control]\nmax_workers = 5000\n", "control.max_workers"),
            (
                "[control]\nmax_cpu_share = 150.0\n",
                "control.max_cpu_share",
            ),
            ("[memory]\ntarget_percent = 0.0\n", "memory.target_percent"),
            (
                "[memory]\ndeadband_percent = -1.0\n",
                "memory.deadband_percent",
            ),
            (
                "[memory]\nsafety_floor_percent = 0.0\n",
                "memory.safety_floor_percent",
            ),
            ("[store]\nretention_days = 0\n", "store.retention_days"),
            ("[store]\nretention_days = 4000\n", "store.retention_days"),
        ] {
            assert_eq!(err(&q(text)).field, field, "{text}");
        }
    }

    #[test]
    fn deadband_must_fit_inside_the_scale_on_both_sides() {
        // 死区上下界都要落在 0–100 内
        assert_eq!(
            err(&q("[control]\ntarget_cpu = 4.0\n")).field,
            "control.deadband"
        );
        assert_eq!(
            err(&q("[control]\ntarget_cpu = 96.0\n")).field,
            "control.deadband"
        );
        parse(&q("[control]\ntarget_cpu = 6.0\n")).unwrap();
    }

    #[test]
    fn memory_target_must_leave_headroom_above_the_safety_floor() {
        // 85 + 12 + 8 > 100：内存到达目标时 MemAvailable 会贴着底线
        assert_eq!(
            err(&q("[memory]\ntarget_percent = 85.0\n")).field,
            "memory.target_percent"
        );
        parse(&q("[memory]\ntarget_percent = 80.0\n")).unwrap();
    }

    #[test]
    fn a_missing_max_target_cpu_defaults_to_max_of_90_and_the_target() {
        // 没写就是缺省上限 max(90, target_cpu)：常规目标下限 90；老配置的高目标（如 95 配小死区）
        // 升级到带软上限的版本不报错，上限即当前目标
        let cfg = parse(&q("[control]\ntarget_cpu = 30.0\n")).unwrap();
        assert_eq!(cfg.control.max_target_cpu, None);
        assert_eq!(cfg.control.effective_max_target_cpu(), 90.0);
        let old = parse(&q("[control]\ntarget_cpu = 95.0\ndeadband = 4.0\n")).unwrap();
        assert_eq!(old.control.effective_max_target_cpu(), 95.0);
        assert_eq!(
            parse(&q("")).unwrap().control.effective_max_target_cpu(),
            90.0
        );
    }

    #[test]
    fn an_explicit_max_target_cpu_is_used_verbatim() {
        for cap in [1.0, 90.0, 99.0] {
            // 目标取在上限上（死区跟着压小，别让交叉校验抢戏）：写多少就是多少
            let text =
                format!("[control]\ntarget_cpu = {cap}\ndeadband = 0.5\nmax_target_cpu = {cap}\n");
            let cfg = parse(&q(&text)).unwrap();
            assert_eq!(cfg.control.max_target_cpu, Some(cap), "{text}");
            assert_eq!(cfg.control.effective_max_target_cpu(), cap, "{text}");
        }
        for bad in ["0.5", "100.0", "nan"] {
            let text = format!("[control]\nmax_target_cpu = {bad}\n");
            assert_eq!(err(&q(&text)).field, "control.max_target_cpu", "{text}");
        }
    }

    #[test]
    fn a_target_above_an_explicit_cap_is_rejected_with_guidance() {
        let e = err(&q(
            "[control]\ntarget_cpu = 95.0\ndeadband = 2.0\nmax_target_cpu = 90.0\n",
        ));
        assert_eq!(e.field, "control.target_cpu");
        assert!(e.message.contains("超过上限 90.0"), "{e}");
        assert!(e.message.contains("control.max_target_cpu"), "{e}");
        // 恰好等于上限：放行
        parse(&q("[control]\ntarget_cpu = 90.0\nmax_target_cpu = 90.0\n")).unwrap();
    }

    #[test]
    fn a_target_above_the_default_cap_gets_the_pointer_to_the_config_file() {
        // 缺省上限对配置文件恒满足（见上一条）；这条文案只在运行时改目标时出现——
        // 守护进程拿配置文件里的节当锚（`Settings::set_control`），这里直接锚出两条。
        let section = parse(&q("[control]\ntarget_cpu = 30.0\n")).unwrap().control;
        let e = section.ensure_target_within_cap(91.0).unwrap_err();
        assert_eq!(e.field, "control.target_cpu");
        assert!(
            e.message
                .contains("91.0 超过上限 90.0（缺省 90；需要更高目标时在配置文件设置 control.max_target_cpu）"),
            "{e}"
        );
        let old = parse(&q("[control]\ntarget_cpu = 95.0\ndeadband = 4.0\n"))
            .unwrap()
            .control;
        let e = old.ensure_target_within_cap(96.0).unwrap_err();
        assert!(e.message.contains("96.0 超过上限 95.0"), "{e}");
        assert!(e.message.contains("目标 95.0"), "{e}");
    }

    #[test]
    fn the_cap_and_the_deadband_cross_check_both_apply() {
        // 目标越过了显式上限：先报更根本的那条
        assert_eq!(
            err(&q(
                "[control]\ntarget_cpu = 96.0\ndeadband = 5.0\nmax_target_cpu = 90.0\n"
            ))
            .field,
            "control.target_cpu"
        );
        // 目标在上限内：死区交叉校验照旧拦人
        assert_eq!(
            err(&q(
                "[control]\ntarget_cpu = 92.0\ndeadband = 8.0\nmax_target_cpu = 95.0\n"
            ))
            .field,
            "control.deadband"
        );
        // 两条都满足：放行
        parse(&q(
            "[control]\ntarget_cpu = 92.0\ndeadband = 2.0\nmax_target_cpu = 95.0\n",
        ))
        .unwrap();
    }

    #[test]
    fn nan_and_infinity_are_rejected() {
        assert_eq!(
            err(&q("[control]\ntarget_cpu = nan\n")).field,
            "control.target_cpu"
        );
        assert_eq!(
            err(&q("[control]\ndeadband = inf\n")).field,
            "control.deadband"
        );
    }

    #[test]
    fn http_must_listen_on_loopback_with_a_real_port() {
        // 「配置 0.0.0.0 直接拒绝启动」（设计规格 §5.1）
        assert_eq!(
            err(&q("[api]\nhttp_listen = \"0.0.0.0:7788\"\n")).field,
            "api.http_listen"
        );
        assert_eq!(
            err(&q("[api]\nhttp_listen = \"192.168.1.2:7788\"\n")).field,
            "api.http_listen"
        );
        assert_eq!(
            err(&q("[api]\nhttp_listen = \"127.0.0.1:0\"\n")).field,
            "api.http_listen"
        );
        assert_eq!(
            err(&q("[api]\nhttp_listen = \"localhost:7788\"\n")).field,
            "api.http_listen"
        );
        parse(&q("[api]\nhttp_listen = \"[::1]:7788\"\n")).unwrap();
    }

    #[test]
    fn store_path_may_be_absolute_tilde_or_relative_but_not_empty() {
        // 相对路径放行（2026-12-17 零配置直启）：基准 = 提供它的配置文件所在目录（launch 展开）
        parse(&q("[store]\npath = \"../var/data/history.db\"\n")).unwrap();
        parse(&q("[store]\npath = \"var/data/history.db\"\n")).unwrap();
        parse(&q("[store]\npath = \"/var/lib/resguard/history.db\"\n")).unwrap();
        // 空串仍然拒绝
        assert_eq!(err(&q("[store]\npath = \"\"\n")).field, "store.path");
    }

    #[test]
    fn expand_path_uses_the_given_home() {
        let home = std::ffi::OsStr::new("/home/alice");
        assert_eq!(
            expand_path("~/.local/x.db", Some(home)),
            Some(PathBuf::from("/home/alice/.local/x.db"))
        );
        assert_eq!(expand_path("/etc/x", None), Some(PathBuf::from("/etc/x")));
        assert_eq!(expand_path("~/x.db", None), None);
    }

    #[test]
    fn load_reports_an_unreadable_file() {
        let e = load(Path::new("/nonexistent/resguard.toml")).expect_err("应失败");
        assert!(e.message.contains("读取"), "{e}");
    }

    #[test]
    fn a_schedule_section_parses_with_its_defaults() {
        // 没有 [[schedule]] 就没有计划（完全向后兼容）
        assert!(parse(&q("")).unwrap().schedule.is_empty());
        let cfg = parse(&q("[[schedule]]\nevery = \"2h\"\n")).unwrap();
        assert_eq!(cfg.schedule.len(), 1);
        let section = &cfg.schedule[0];
        assert!(section.enabled, "缺省开启");
        assert_eq!(section.duration, "1h", "缺省窗口时长");
        assert_eq!(
            (
                section.every.as_deref(),
                section.cron.as_deref(),
                section.at.as_deref()
            ),
            (Some("2h"), None, None)
        );
        let cfg = parse(&q(
            "[[schedule]]\ncron = \"0 8 * * 1-5\"\nduration = \"10h\"\nenabled = false\n",
        ))
        .unwrap();
        assert_eq!(cfg.schedule[0].duration, "10h");
        assert!(!cfg.schedule[0].enabled);
    }

    #[test]
    fn schedule_validation_names_the_offending_field() {
        for (text, field) in [
            ("[[schedule]]\n", "schedule"),
            (
                "[[schedule]]\nevery = \"2h\"\ncron = \"0 8 * * *\"\n",
                "schedule",
            ),
            (
                "[[schedule]]\nevery = \"2h\"\nat = \"2030-01-01T08:00\"\n",
                "schedule",
            ),
            ("[[schedule]]\nevery = \"30s\"\n", "schedule.every"),
            ("[[schedule]]\nevery = \"32d\"\n", "schedule.every"),
            ("[[schedule]]\nevery = \"xx\"\n", "schedule.every"),
            ("[[schedule]]\ncron = \"99 * * * *\"\n", "schedule.cron"),
            (
                "[[schedule]]\ncron = \"0 8 * * 1-5 2030\"\n",
                "schedule.cron",
            ),
            ("[[schedule]]\nat = \"2026-13-01T08:00\"\n", "schedule.at"),
            ("[[schedule]]\nat = \"2030-01-01 08:00\"\n", "schedule.at"),
            (
                "[[schedule]]\nevery = \"2h\"\nduration = \"0s\"\n",
                "schedule.duration",
            ),
            (
                "[[schedule]]\nevery = \"2h\"\nduration = \"8d\"\n",
                "schedule.duration",
            ),
            (
                "[[schedule]]\nevery = \"2h\"\nduration = \"2h\"\n",
                "schedule.duration",
            ),
            (
                "[[schedule]]\nevery = \"30m\"\nduration = \"45m\"\n",
                "schedule.duration",
            ),
        ] {
            assert_eq!(err(&q(text)).field, field, "{text}");
        }
        // 边界上的值放行：1m / 31d / 1s / 7d / duration 恰好小于 every
        parse(&q("[[schedule]]\nevery = \"1m\"\nduration = \"59s\"\n")).unwrap();
        parse(&q("[[schedule]]\nevery = \"31d\"\nduration = \"7d\"\n")).unwrap();
    }

    #[test]
    fn minute_and_hour_steps_above_one_day_are_rejected() {
        // 分钟/小时是「当日网格」：超过一天的步长只会每天触发一次，与「每 30 小时」的直觉不符，直接拒绝。
        for raw in ["1500m", "30h"] {
            let text = format!("[[schedule]]\nevery = {raw:?}\nduration = \"15m\"\n");
            let error = parse(&q(&text)).unwrap_err();
            assert_eq!(error.field, "schedule.every", "{raw}");
            assert!(
                error.message.contains("不能超过一天") && error.message.contains("d/w"),
                "{raw}: {}",
                error.message
            );
        }
        // 恰好一天放行：1440m / 24h 就是「每天零点」的网格语义
        parse(&q("[[schedule]]\nevery = \"1440m\"\nduration = \"1h\"\n")).unwrap();
        parse(&q("[[schedule]]\nevery = \"24h\"\nduration = \"1h\"\n")).unwrap();
    }

    #[test]
    fn enormous_schedule_intervals_are_rejected_without_panicking() {
        for raw in [
            "9223372036854775807h",
            "99999999999999999w",
            "9223372036854775807m",
        ] {
            let text = format!("[[schedule]]\nevery = {raw:?}\nduration = \"1s\"\n");
            assert_eq!(parse(&q(&text)).unwrap_err().field, "schedule.every");
        }
    }

    #[test]
    fn only_one_schedule_is_currently_supported() {
        assert_eq!(
            err(&q(
                "[[schedule]]\nevery = \"1h\"\n\n[[schedule]]\nevery = \"2h\"\n"
            ))
            .field,
            "schedule"
        );
    }

    #[test]
    fn a_schedule_rejects_unknown_fields_including_future_tiers() {
        // 第二期的档位字段不留半成品接口：写进来直接拒绝
        let e = err("[[schedule]]\nevery = \"2h\"\ntier_cpu_target = 30.0\n");
        assert!(e.message.contains("unknown field"), "{e}");
        let e = err("[[schedule]]\nevery = \"2h\"\ntier_mem_enabled = true\n");
        assert!(e.message.contains("unknown field"), "{e}");
    }

    #[test]
    fn the_predicates_reject_the_window_edges() {
        assert!(cpu_target_valid(6.0, 5.0));
        assert!(cpu_target_valid(94.0, 5.0));
        assert!(!cpu_target_valid(5.0, 5.0));
        assert!(!cpu_target_valid(95.0, 5.0));
        assert!(memory_target_valid(80.0, 12.0));
        assert!(!memory_target_valid(80.5, 12.0));
        assert!(memory_target_valid(1.0, 50.0));
    }

    #[test]
    fn the_bounds_take_the_documented_example_values() {
        // 死区规则给 6–94；软上限（缺省 90，以配置文件为锚）把上界压到 90
        assert_eq!(cpu_target_step_bounds(5.0, 90.0), (6, 90));
        assert_eq!(
            cpu_target_step_bounds(5.0, 95.0),
            (6, 94),
            "上限 95 不再收紧"
        );
        assert_eq!(cpu_target_step_bounds(0.5, 99.0), (1, 99));
        assert_eq!(cpu_target_step_bounds(1.0, 90.0), (2, 90));
        assert_eq!(memory_target_step_bounds(12.0), (1, 80));
        assert_eq!(memory_target_step_bounds(1.0), (1, 91));
    }

    #[test]
    fn the_step_bounds_admit_exactly_the_integers_the_api_accepts() {
        // 谓词 + in_range + 软上限（以配置文件为锚，与 `Settings::set_control` 同锚）的合取，
        // 对整数等价于步进边界：区间内每个整数 PUT 都被接受，区间外都被 400。两端公式错了测试必红。
        for deadband in [0.0, 0.5, 1.0, 3.0, 5.0, 12.0, 20.0] {
            for cap in [90.0, 95.0, 99.0] {
                let (low, high) = cpu_target_step_bounds(deadband, cap);
                for n in 0u32..=100 {
                    let valid = (limits::TARGET_CPU.0..=limits::TARGET_CPU.1).contains(&(n as f32))
                        && cpu_target_valid(n as f32, deadband)
                        && n as f32 <= cap;
                    assert_eq!(
                        (low..=high).contains(&n),
                        valid,
                        "deadband {deadband}、上限 {cap}：整数 {n} 与步进边界 {low}–{high} 不一致"
                    );
                }
            }
        }
        for safety_floor in [1.0, 8.0, 12.0, 30.0, 50.0] {
            let (low, high) = memory_target_step_bounds(safety_floor);
            for n in 0u32..=100 {
                let valid = (limits::TARGET_PERCENT.0..=limits::TARGET_PERCENT.1)
                    .contains(&(n as f32))
                    && memory_target_valid(n as f32, safety_floor);
                assert_eq!(
                    (low..=high).contains(&n),
                    valid,
                    "safety_floor {safety_floor}：整数 {n} 与步进边界 {low}–{high} 不一致"
                );
            }
        }
    }

    #[test]
    fn max_workers_zero_means_the_visible_core_count() {
        assert_eq!(max_workers_or_default(0, 2), 2);
        assert_eq!(
            max_workers_or_default(0, 16),
            16,
            "不再压到 4：大机器上 4 个 worker 够不着 30% 的目标"
        );
        assert_eq!(max_workers_or_default(0, 0), 1, "数不出核数时至少 1 个");
        assert_eq!(max_workers_or_default(3, 16), 3, "显式配置优先");
    }
}
