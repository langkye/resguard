//! 实例元信息：`GET /api/info` ③ 组的来源。启动时定格一次，进程事实在组应答时补。
//! 与控制状态无关，不进 `DaemonCore`：装配在哪、从哪来，只有 `launch` 知道。

use std::path::PathBuf;

use resguard_api::info::{BuildInfo, InstanceInfo};
use resguard_api::proto::HttpView;

/// 启动阶段定格的装配事实。生命周期与守护进程一致，构造一次。
pub struct InstanceMeta {
    /// 启动时刻（Unix 毫秒），与 `DaemonCore` 的 `started_ms` 同源同值。
    pub started_at_ms: i64,
    /// 启动时的工作目录；取不到是 `None`。
    pub cwd: Option<PathBuf>,
    pub runtime_dir: PathBuf,
    /// 运行时目录是回退 `/run`（`$XDG_RUNTIME_DIR` 没设或为空）。
    pub runtime_dir_is_fallback: bool,
    pub socket: PathBuf,
    /// 实际生效的配置文件；全默认值时为 `None`。
    pub config_path: Option<PathBuf>,
    /// 来源级别（`config_file::describe_source` 的文案）。
    pub config_source: &'static str,
    /// 数据目录（history 库所在）。
    pub data_dir: PathBuf,
}

impl InstanceMeta {
    /// 与 HTTP 视图一起拼成 `GET /api/info` 的 ③ 组。版本与构建类型取本进程的编译期常量：
    /// 端点的 ① 组也是它，两者天然一致。
    pub fn info(&self, http: &HttpView) -> InstanceInfo {
        let build = BuildInfo::current();
        InstanceInfo {
            version: build.version,
            profile: build.profile,
            pid: std::process::id(),
            started_at_ms: self.started_at_ms,
            cwd: self
                .cwd
                .as_ref()
                .map(|dir| dir.to_string_lossy().into_owned()),
            runtime_dir: self.runtime_dir.to_string_lossy().into_owned(),
            runtime_dir_is_fallback: self.runtime_dir_is_fallback,
            socket_path: self.socket.to_string_lossy().into_owned(),
            config_path: self
                .config_path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            config_source: self.config_source.to_owned(),
            http: http.clone(),
            data_dir: self.data_dir.to_string_lossy().into_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_meta_answers_the_instance_section() {
        let meta = InstanceMeta {
            started_at_ms: 1_766_000_000_000,
            cwd: Some(PathBuf::from("/repo")),
            runtime_dir: PathBuf::from("/run"),
            runtime_dir_is_fallback: true,
            socket: PathBuf::from("/run/resguard.sock"),
            config_path: None,
            config_source: "内置默认值",
            data_dir: PathBuf::from("/repo/var/data"),
        };
        let http = HttpView {
            enabled: true,
            listen: "127.0.0.1:7788".into(),
            listening: true,
            overridden: false,
        };
        let info = meta.info(&http);
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.profile, "debug", "测试跑的是 debug 构建");
        assert!(info.pid > 0);
        assert_eq!(info.started_at_ms, 1_766_000_000_000);
        assert_eq!(info.cwd.as_deref(), Some("/repo"));
        assert_eq!(info.runtime_dir, "/run");
        assert!(info.runtime_dir_is_fallback);
        assert_eq!(info.socket_path, "/run/resguard.sock");
        assert_eq!(info.config_path, None);
        assert_eq!(info.config_source, "内置默认值");
        assert_eq!(info.http, http);
        assert_eq!(info.data_dir, "/repo/var/data");
    }

    #[test]
    fn a_missing_cwd_and_config_stay_none_not_empty_strings() {
        let meta = InstanceMeta {
            started_at_ms: 0,
            cwd: None,
            runtime_dir: PathBuf::from("/run/user/1000"),
            runtime_dir_is_fallback: false,
            socket: PathBuf::from("/run/user/1000/resguard.sock"),
            config_path: Some(PathBuf::from("/repo/conf/resguard.runtime.toml")),
            config_source: "项目级运行时副本",
            data_dir: PathBuf::from("/repo/var/data"),
        };
        let info = meta.info(&HttpView::default());
        assert_eq!(info.cwd, None);
        assert_eq!(
            info.config_path.as_deref(),
            Some("/repo/conf/resguard.runtime.toml")
        );
    }
}
