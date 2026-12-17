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
}

impl Default for ControlSection {
    fn default() -> Self {
        Self {
            enabled: true,
            target_cpu: 30.0,
            deadband: 5.0,
            max_workers: 0,
            max_cpu_share: 0.0,
        }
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
            path: "~/.local/share/resguard/history.db".into(),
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
    pub const DEADBAND: (f32, f32) = (0.0, 20.0);
    pub const MAX_WORKERS: u32 = 1024;
    pub const MAX_CPU_SHARE: (f32, f32) = (0.0, 100.0);
    pub const TARGET_PERCENT: (f32, f32) = (1.0, 99.0);
    pub const DEADBAND_PERCENT: (f32, f32) = (0.0, 20.0);
    pub const SAFETY_FLOOR_PERCENT: (f32, f32) = (1.0, 50.0);
    pub const RETENTION_DAYS: (u32, u32) = (1, 3650);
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
    let c = &cfg.control;
    in_range("control.target_cpu", c.target_cpu, limits::TARGET_CPU)?;
    in_range("control.deadband", c.deadband, limits::DEADBAND)?;
    // 跨字段：死区上下界必须落在 0–100 内
    if c.deadband >= c.target_cpu.min(100.0 - c.target_cpu) {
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
    if m.target_percent + m.safety_floor_percent + MEMORY_HEADROOM_PERCENT > 100.0 {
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
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// 与仓库首页「配置」一节的示例逐项一致（去掉注释）。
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

    fn err(text: &str) -> ConfigError {
        parse(text).expect_err("应被拒绝")
    }

    #[test]
    fn an_empty_file_gives_the_readme_defaults() {
        assert_eq!(parse("").unwrap(), Config::default());
    }

    #[test]
    fn the_readme_example_parses_to_the_same_defaults() {
        assert_eq!(parse(README).unwrap(), Config::default());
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
            assert_eq!(err(text).field, field, "{text}");
        }
    }

    #[test]
    fn deadband_must_fit_inside_the_scale_on_both_sides() {
        // 死区上下界都要落在 0–100 内
        assert_eq!(
            err("[control]\ntarget_cpu = 4.0\n").field,
            "control.deadband"
        );
        assert_eq!(
            err("[control]\ntarget_cpu = 96.0\n").field,
            "control.deadband"
        );
        parse("[control]\ntarget_cpu = 6.0\n").unwrap();
    }

    #[test]
    fn memory_target_must_leave_headroom_above_the_safety_floor() {
        // 85 + 12 + 8 > 100：内存到达目标时 MemAvailable 会贴着底线
        assert_eq!(
            err("[memory]\ntarget_percent = 85.0\n").field,
            "memory.target_percent"
        );
        parse("[memory]\ntarget_percent = 80.0\n").unwrap();
    }

    #[test]
    fn nan_and_infinity_are_rejected() {
        assert_eq!(
            err("[control]\ntarget_cpu = nan\n").field,
            "control.target_cpu"
        );
        assert_eq!(err("[control]\ndeadband = inf\n").field, "control.deadband");
    }

    #[test]
    fn http_must_listen_on_loopback_with_a_real_port() {
        // 「配置 0.0.0.0 直接拒绝启动」（设计规格 §5.1）
        assert_eq!(
            err("[api]\nhttp_listen = \"0.0.0.0:7788\"\n").field,
            "api.http_listen"
        );
        assert_eq!(
            err("[api]\nhttp_listen = \"192.168.1.2:7788\"\n").field,
            "api.http_listen"
        );
        assert_eq!(
            err("[api]\nhttp_listen = \"127.0.0.1:0\"\n").field,
            "api.http_listen"
        );
        assert_eq!(
            err("[api]\nhttp_listen = \"localhost:7788\"\n").field,
            "api.http_listen"
        );
        parse("[api]\nhttp_listen = \"[::1]:7788\"\n").unwrap();
    }

    #[test]
    fn store_path_may_be_absolute_tilde_or_relative_but_not_empty() {
        // 相对路径放行（2026-12-17 零配置直启）：基准 = 提供它的配置文件所在目录（launch 展开）
        parse("[store]\npath = \"../var/data/history.db\"\n").unwrap();
        parse("[store]\npath = \"var/data/history.db\"\n").unwrap();
        parse("[store]\npath = \"/var/lib/resguard/history.db\"\n").unwrap();
        // 空串仍然拒绝
        assert_eq!(err("[store]\npath = \"\"\n").field, "store.path");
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
