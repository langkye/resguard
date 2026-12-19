//! 运行时信息（`GET /api/info`）的 DTO：① 版本与构建、③ 实例（守护进程）两段的形状在这里，
//! ② 主机段的形状在 `resguard-core::collector::info`（守护进程与命令行共用一次采集）。
//! 只暴露只读元数据：不含配置内容、环境变量或任何凭证（任务边界；面板仍只监听回环地址）。

use serde::{Deserialize, Serialize};

use resguard_core::collector::info::HostInfo;

/// ① 版本与构建：应答这一段信息的进程自己的构建事实（守护进程经端点给出；`resguard -V` 打印自己的）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildInfo {
    pub version: String,
    /// `debug` / `release`。
    pub profile: String,
    /// `std::env::consts::ARCH`，如 `aarch64`。
    pub arch: String,
    /// `std::env::consts::OS`，如 `macos`。
    pub os: String,
}

impl BuildInfo {
    /// 本进程的构建信息：全部是编译期常量，不会失败。
    pub fn current() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            profile: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
            .to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            os: std::env::consts::OS.to_owned(),
        }
    }
}

/// ③ 实例（守护进程）。启动时定格的装配事实加上调用时的进程事实。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InstanceInfo {
    pub version: String,
    pub profile: String,
    pub pid: u32,
    /// 守护进程的启动时刻（Unix 毫秒）。
    pub started_at_ms: i64,
    /// 工作目录；取不到（cwd 已被删除等）是 `None`。
    pub cwd: Option<String>,
    /// 运行时目录：`$XDG_RUNTIME_DIR` 的解析结果；走回退 `/run` 时 `runtime_dir_is_fallback` 为真。
    pub runtime_dir: String,
    pub runtime_dir_is_fallback: bool,
    pub socket_path: String,
    /// 实际生效的配置文件；全默认值时为 `None`。
    pub config_path: Option<String>,
    /// 配置来源级别，文案与 README「配置文件查找顺序」一致（如「项目级运行时副本」）。
    pub config_source: String,
    /// HTTP 面板的开关与监听状态。
    pub http: super::proto::HttpView,
    /// 数据目录（history 库所在）。
    pub data_dir: String,
}

/// `GET /api/info` 的应答：①②③ 三组。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RuntimeInfo {
    pub build: BuildInfo,
    pub host: HostInfo,
    pub instance: InstanceInfo,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_build_reports_this_process() {
        let build = BuildInfo::current();
        assert_eq!(build.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(build.profile, "debug", "测试跑的是 debug 构建");
        assert!(!build.arch.is_empty());
        assert!(!build.os.is_empty());
    }

    #[test]
    fn a_runtime_info_round_trips_through_json() {
        let info = RuntimeInfo {
            build: BuildInfo::current(),
            host: resguard_core::collector::info::HostInfo {
                hostname: Some("host".into()),
                arch: "aarch64".into(),
                cpu_logical: 4,
                ..Default::default()
            },
            instance: InstanceInfo {
                pid: 42,
                started_at_ms: 1_000,
                ..Default::default()
            },
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["build"]["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(json["host"]["cpu_logical"], 4);
        assert_eq!(json["instance"]["pid"], 42);
        let back: RuntimeInfo = serde_json::from_value(json).unwrap();
        assert_eq!(back.host.hostname.as_deref(), Some("host"));
    }
}
