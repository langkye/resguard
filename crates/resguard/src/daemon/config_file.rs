//! 配置文件在哪（README「配置」一节）：`--config` 指定的文件最优先；否则从 cwd 逐级向上找仓库自带的
//! `conf/resguard.toml`，再找用户目录与系统目录，都没有就用默认值。

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use resguard_core::config::{self, Config, ConfigError};

/// 系统级配置文件（README：`/etc/resguard/config.toml`）。
pub const SYSTEM_CONFIG: &str = "/etc/resguard/config.toml";
/// 用户配置目录下的相对位置。
const USER_CONFIG: &str = "resguard/config.toml";
/// 项目级配置在每个待查目录下的相对位置（规格「开发环境零配置直启」）。
const PROJECT_CONFIG: &str = "conf/resguard.toml";

/// 找配置文件要看的几个环境变量。测试里指进临时目录，不碰机器上真实的 `~/.config` 与 `/etc`。
pub struct Env {
    pub xdg_config_home: Option<OsString>,
    pub home: Option<OsString>,
    pub system_config: PathBuf,
    /// 项目级查找的起点；`None` 表示不做项目级查找（root 实例与取不到 cwd 的极端情形）。
    pub cwd: Option<PathBuf>,
}

impl Env {
    pub fn from_env() -> Self {
        Self {
            // 设了但是空的，按没设处理
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()),
            home: std::env::var_os("HOME"),
            system_config: PathBuf::from(SYSTEM_CONFIG),
            cwd: std::env::current_dir().ok(),
        }
    }
}

/// 找到了配置文件，但它读不了或不合法。
#[derive(Debug, Clone, PartialEq)]
pub struct Unusable {
    pub path: PathBuf,
    pub error: ConfigError,
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "配置文件 {} 不可用：{}", self.path.display(), self.error)
    }
}

/// 配置文件的来源。
#[derive(Debug, PartialEq)]
pub enum Source {
    /// 找到的文件、它的原文与解析结果。原文留给重载去重（L3）：之后内容没变就不算一次重载。
    File {
        path: PathBuf,
        bytes: Vec<u8>,
        config: Config,
    },
    /// 哪里都没有配置文件：全部取默认值。
    Defaults,
}

/// 依次找：`--config` → cwd 逐级向上的 `conf/resguard.toml` → `$XDG_CONFIG_HOME/resguard/config.toml`
/// → `~/.config/resguard/config.toml` → `/etc/resguard/config.toml`。
///
/// 项目级取 cwd 链上最近的 `conf/resguard.toml`：仓库自带开发默认配置，IDE 与终端从任何子目录启动都能命中。
/// 排在前面的文件存在但读不了或不合法时直接报错，不往后找：悄悄换成别的配置比启动失败更糟。
pub fn resolve(explicit: Option<&Path>, env: &Env) -> Result<Source, Unusable> {
    let candidates: Vec<PathBuf> = match explicit {
        Some(path) => vec![path.to_path_buf()],
        None => project_config(env)
            .into_iter()
            .chain(user_config(env))
            .chain(std::iter::once(env.system_config.clone()))
            .collect(),
    };
    for path in candidates {
        match std::fs::read(&path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                return match config::parse(&text) {
                    Ok(config) => Ok(Source::File {
                        path,
                        bytes,
                        config,
                    }),
                    Err(error) => Err(Unusable { path, error }),
                };
            }
            // 没有这个文件：看下一个位置；全部落空则用默认值
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let error = ConfigError {
                    field: String::new(),
                    message: format!("读取配置失败：{e}"),
                };
                return Err(Unusable { path, error });
            }
        }
    }
    match explicit {
        // `--config` 指定的路径必须有：不存在是错误，不悄悄退回默认位置
        Some(path) => Err(Unusable {
            path: path.to_path_buf(),
            error: ConfigError {
                field: String::new(),
                message: "读取配置失败：没有这个文件".into(),
            },
        }),
        None => Ok(Source::Defaults),
    }
}

/// cwd 逐级向上找最近的 `conf/resguard.toml`（git 风格）。`cwd` 没有就没有项目级候选。
/// 到文件系统根为止，没有 `.git` 之类的提前边界；第一个命中的即用，不再向上。
fn project_config(env: &Env) -> Option<PathBuf> {
    let mut dir = env.cwd.clone()?;
    loop {
        let candidate = dir.join(PROJECT_CONFIG);
        if candidate.is_file() {
            return Some(candidate);
        }
        // 到根了：根的 parent 还是自己，pop 返回 false
        if !dir.pop() {
            return None;
        }
    }
}

/// 用户配置的位置：`$XDG_CONFIG_HOME/resguard/config.toml`；没设就是 `~/.config/resguard/config.toml`。
/// 两个环境变量都没有时没有用户级的位置，只剩系统级的那一个。
fn user_config(env: &Env) -> Option<PathBuf> {
    // 设了但是空的，按没设处理。判断放在这里而不只放在 `Env::from_env`：手工构造的 `Env` 也要守这条
    let dir = match env.xdg_config_home.as_deref().filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => env
            .home
            .as_ref()
            .map(|home| PathBuf::from(home).join(".config"))?,
    };
    Some(dir.join(USER_CONFIG))
}

/// 运行时修改写回到哪个文件（总览 §4）。启动时读到了配置文件的，写回的就是那个文件，不用到这里来；
/// 这里定的是启动时哪里都没有配置文件时、第一次写回新建在哪：
///
/// - 系统实例（以 root 运行，总览 D-19）：系统级位置。
/// - 用户实例：自己配置目录里的位置，不去动 `/etc`。既没有 `$XDG_CONFIG_HOME` 也没有 `HOME` 时没有地方可写，
///   返回 `None`：运行时修改只在内存里生效（Task 24 的 `WriteError::Nowhere`）。
pub fn write_target(env: &Env, system: bool) -> Option<PathBuf> {
    if system {
        return Some(PathBuf::from(SYSTEM_CONFIG));
    }
    user_config(env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use resguard_core::config;

    const VALID: &str = "[control]\ntarget_cpu = 30\n";

    /// `home` 与系统级配置都落在临时目录里，`$XDG_CONFIG_HOME` 没设。
    fn env_in(root: &Path) -> Env {
        Env {
            xdg_config_home: None,
            home: Some(root.join("home").into_os_string()),
            system_config: root.join("etc/resguard/config.toml"),
            cwd: None,
        }
    }

    /// 用户目录里的那份：`~/.config/resguard/config.toml`。
    fn home_config(env: &Env) -> PathBuf {
        PathBuf::from(env.home.as_deref().unwrap())
            .join(".config")
            .join(USER_CONFIG)
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn path_of(source: &Result<Source, Unusable>) -> PathBuf {
        match source {
            Ok(Source::File { path, .. }) => path.clone(),
            other => panic!("应找到一个配置文件，实际 {other:?}"),
        }
    }

    #[test]
    fn an_explicit_path_wins_and_has_to_exist() {
        let dir = tempfile::tempdir().unwrap();
        let env = env_in(dir.path());
        let explicit = dir.path().join("mine.toml");
        write(&explicit, VALID);
        assert_eq!(
            resolve(Some(&explicit), &env),
            Ok(Source::File {
                path: explicit.clone(),
                bytes: VALID.as_bytes().to_vec(),
                config: config::parse(VALID).unwrap()
            })
        );
        // 指定的路径不存在：报错，不悄悄退回默认位置
        let missing = dir.path().join("nope.toml");
        let error = resolve(Some(&missing), &env).unwrap_err();
        assert_eq!(error.path, missing);
        assert!(
            error.error.message.contains("没有这个文件"),
            "{}",
            error.error.message
        );
    }

    #[test]
    fn xdg_config_home_beats_home_and_home_beats_the_system_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = env_in(dir.path());
        let home = home_config(&env);
        let xdg = dir.path().join("xdg");
        write(&env.system_config, "[control]\ntarget_cpu = 10\n");
        // 只有系统级文件：用它
        assert_eq!(path_of(&resolve(None, &env)), env.system_config);
        write(&home, "[control]\ntarget_cpu = 20\n");
        assert_eq!(path_of(&resolve(None, &env)), home);
        write(&xdg.join(USER_CONFIG), "[control]\ntarget_cpu = 40\n");
        env.xdg_config_home = Some(xdg.clone().into_os_string());
        assert_eq!(path_of(&resolve(None, &env)), xdg.join(USER_CONFIG));
        // `$XDG_CONFIG_HOME` 设了但是空的：按没设处理
        env.xdg_config_home = Some(Default::default());
        assert_eq!(path_of(&resolve(None, &env)), home);
    }

    #[test]
    fn defaults_apply_only_when_no_candidate_exists() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(resolve(None, &env_in(dir.path())), Ok(Source::Defaults));
    }

    #[test]
    fn the_walk_up_finds_the_nearest_project_config() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        // 仓库根与中间目录各放一份：最近的一份赢
        let outer = workspace.join(PROJECT_CONFIG);
        let inner = workspace.join("crates/x").join(PROJECT_CONFIG);
        write(&outer, "[control]\ntarget_cpu = 10\n");
        write(&inner, "[control]\ntarget_cpu = 20\n");

        // cwd 在 crates/x/src：先命中 crates/x 的那份
        let env = Env {
            cwd: Some(workspace.join("crates/x/src")),
            ..env_in(dir.path())
        };
        assert_eq!(path_of(&resolve(None, &env)), inner);

        // 中间那份拿走之后，向上找到仓库根那份
        std::fs::remove_file(&inner).unwrap();
        let env = Env {
            cwd: Some(workspace.join("crates/x/src")),
            ..env_in(dir.path())
        };
        assert_eq!(path_of(&resolve(None, &env)), outer);

        // cwd 在仓库外的另一个子树：什么都不命中，落到默认值
        let env = Env {
            cwd: Some(dir.path().join("elsewhere")),
            ..env_in(dir.path())
        };
        assert_eq!(resolve(None, &env), Ok(Source::Defaults));
    }

    #[test]
    fn without_a_cwd_the_project_lookup_is_skipped_entirely() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = env_in(dir.path());
        write(
            &dir.path().join("workspace").join(PROJECT_CONFIG),
            "[control]\ntarget_cpu = 30\n",
        );
        write(&home_config(&env), "[control]\ntarget_cpu = 20\n");
        env.cwd = None;
        // 没有项目级候选：直接用用户级文件，不会碰别的目录里的 conf
        assert_eq!(path_of(&resolve(None, &env)), home_config(&env));
    }

    #[test]
    fn a_broken_project_config_stops_the_search_instead_of_falling_through() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = env_in(dir.path());
        let project = dir.path().join("workspace").join(PROJECT_CONFIG);
        write(&project, "[control]\ntarget_cpu = 150\n");
        write(&home_config(&env), "[control]\ntarget_cpu = 20\n");
        env.cwd = Some(dir.path().join("workspace/src"));
        let error = resolve(None, &env).unwrap_err();
        assert_eq!(
            (error.path, error.error.field),
            (project, "control.target_cpu".to_owned())
        );
    }

    #[test]
    fn a_broken_file_stops_the_search_instead_of_falling_through() {
        let dir = tempfile::tempdir().unwrap();
        let env = env_in(dir.path());
        write(&env.system_config, VALID);
        let home = home_config(&env);
        write(&home, "[control]\ntarget_cpu = 150\n");
        // 用户目录里的文件不合法：报它的错，不去用系统级那份
        let error = resolve(None, &env).unwrap_err();
        assert_eq!(
            (error.path, error.error.field),
            (home, "control.target_cpu".to_owned())
        );
    }

    #[test]
    fn a_system_instance_writes_to_the_system_file_and_a_user_instance_to_their_own_directory() {
        let dir = tempfile::tempdir().unwrap();
        let env = env_in(dir.path());
        // 用户实例：写 ~/.config/resguard/config.toml，不去动系统级的那份
        assert_eq!(write_target(&env, false), Some(home_config(&env)));
        // 系统实例（以 root 运行）：写系统级的那份
        assert_eq!(write_target(&env, true), Some(PathBuf::from(SYSTEM_CONFIG)));
        let env = Env {
            xdg_config_home: Some(dir.path().join("xdg").into_os_string()),
            ..env
        };
        assert_eq!(
            write_target(&env, false),
            Some(dir.path().join("xdg").join(USER_CONFIG))
        );
        // 既没有 $XDG_CONFIG_HOME 也没有 HOME：没有地方可写
        let env = Env {
            xdg_config_home: None,
            home: None,
            ..env
        };
        assert_eq!(write_target(&env, false), None);
    }
}
