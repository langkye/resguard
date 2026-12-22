//! 配置文件在哪（README「配置」一节）：`--config` 指定的文件最优先；否则从 cwd 逐级向上找项目级配置
//! （每一级先 `conf/resguard.runtime.toml` 运行时副本、再 `conf/resguard.toml` 模板：还没有副本时
//! 复制一份再改用副本），再找用户目录与系统目录，都没有就用默认值。
//!
//! `resolve` 是守护进程的读法（项目级只有模板时会复制出副本）；`locate` 给 `resguard config`
//! 做只读解析（不产生任何文件），两者共用同一套查找顺序（`project_hit` + `candidate_paths` + `read_first`）。

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use resguard_core::config::{self, Config, ConfigError};

/// 系统级配置文件（README：`/etc/resguard/config.toml`）。
#[cfg(unix)]
pub const SYSTEM_CONFIG: &str = "/etc/resguard/config.toml";
/// 用户配置目录下的相对位置。
const USER_CONFIG: &str = "resguard/config.toml";
/// 项目级配置在每个待查目录下的两个相对位置：受管的模板与运行时副本
/// （规格「开发环境零配置直启」与「运行时副本」）。副本与模板同目录，
/// `store.path` 相对路径的基准（配置文件所在目录）不因副本而变。
const PROJECT_CONFIG: &str = "conf/resguard.toml";
const PROJECT_RUNTIME: &str = "conf/resguard.runtime.toml";
/// 运行时副本的文件名（与 `PROJECT_RUNTIME` 的文件名一致；模板与副本同目录）。
const RUNTIME_NAME: &str = "resguard.runtime.toml";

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
        #[cfg(unix)]
        {
            Self {
                // 设了但是空的，按没设处理
                xdg_config_home: std::env::var_os("XDG_CONFIG_HOME")
                    .filter(|value| !value.is_empty()),
                home: std::env::var_os("HOME"),
                system_config: PathBuf::from(SYSTEM_CONFIG),
                cwd: std::env::current_dir().ok(),
            }
        }
        #[cfg(windows)]
        {
            // 用户级查找/写回目标用 %APPDATA%；`~` 展开（store.path）用 %LOCALAPPDATA%，
            // 服务（系统实例）下 LOCALAPPDATA 缺失时退 %ProgramData%（规格 D9）。
            let home = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("ProgramData"));
            Self {
                xdg_config_home: std::env::var_os("APPDATA").filter(|value| !value.is_empty()),
                home,
                // %ProgramData% 没设时是空路径：候选构造处会跳过它，不猜路径（规格 §6）
                system_config: std::env::var_os("ProgramData")
                    .map(|dir| PathBuf::from(dir).join("resguard").join("config.toml"))
                    .unwrap_or_default(),
                cwd: std::env::current_dir().ok(),
            }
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

/// `resguard config` 的只读解析结果。
#[derive(Debug, PartialEq)]
pub enum Located {
    /// 命中一个文件。`level`：来源级别，与 `GET /api/info` 同一套文案；只有受管模板时
    /// 是「项目级」——运行时副本还没有，谈不上「项目级运行时副本」。`runtime_copy_pending`：
    /// 命中的是受管模板且副本还没有，守护进程启动时会复制出这个路径的副本。
    File {
        path: PathBuf,
        level: &'static str,
        runtime_copy_pending: Option<PathBuf>,
    },
    /// 哪里都没有配置文件：全部取默认值。
    Defaults,
}

/// 是否以系统身份运行（总览 D-19 的系统实例）。daemon 用它跳过项目级查找；`resguard config`
/// 的本机解析沿用同一套保守——系统身份的 cwd 可能落在任意目录，不报来路不明的项目配置。
/// unix=root；Windows=LocalSystem 服务账户（规格 §5）。
#[cfg(unix)]
pub fn is_root() -> bool {
    // SAFETY: geteuid 只读进程自己的有效用户号，不碰内存，哪儿都能调。
    let euid = unsafe { libc::geteuid() };
    euid == 0
}

#[cfg(windows)]
pub fn is_root() -> bool {
    super::paths::windows_only::is_system_instance()
}

/// 依次找：`--config` → cwd 逐级向上的项目级配置（每一级先 `conf/resguard.runtime.toml` 运行时副本、
/// 再 `conf/resguard.toml` 模板：还没有副本时复制一份再改用副本）→ `$XDG_CONFIG_HOME/resguard/config.toml`
/// → `~/.config/resguard/config.toml` → `/etc/resguard/config.toml`。
///
/// 项目级取 cwd 链上最近的一份：仓库自带开发默认配置，IDE 与终端从任何子目录启动都能命中；
/// 运行时修改只写副本，受管的模板永不被写。排在前面的文件存在但读不了或不合法时直接报错，不往后找：
/// 悄悄换成别的配置比启动失败更糟。
pub fn resolve(explicit: Option<&Path>, env: &Env) -> Result<Source, Unusable> {
    let project = match explicit {
        // `--config` 就只有它一个候选，不走项目级
        Some(_) => None,
        None => project_hit(env, true)?,
    };
    match read_first(candidate_paths(explicit, env, project))? {
        Some(source) => Ok(source),
        None => match explicit {
            // `--config` 指定的路径必须有：不存在是错误，不悄悄退回默认位置
            Some(path) => Err(Unusable {
                path: path.to_path_buf(),
                error: ConfigError {
                    field: String::new(),
                    message: "读取配置失败：没有这个文件".into(),
                },
            }),
            None => Ok(Source::Defaults),
        },
    }
}

/// `resguard config` 的只读解析：与 `resolve` 同一套查找顺序，但不产生任何副作用——
/// 项目级只有模板时只报模板的路径（`runtime_copy_pending` 说明副本由守护进程启动时复制），
/// 找不到文件、读到不合法的文件都如实报错，不往后找（与守护进程同样的保守）。
pub fn locate(env: &Env) -> Result<Located, Unusable> {
    let project = project_hit(env, false)?;
    let is_template = matches!(project, Some(ProjectHit::Template(_)));
    let runtime_copy_pending = match &project {
        Some(ProjectHit::Template(template)) => Some(template.with_file_name(RUNTIME_NAME)),
        _ => None,
    };
    match read_first(candidate_paths(None, env, project))? {
        Some(Source::File { path, .. }) => Ok(Located::File {
            level: if is_template {
                "项目级"
            } else {
                describe_source(false, Some(&path), env)
            },
            path,
            runtime_copy_pending,
        }),
        _ => Ok(Located::Defaults),
    }
}

/// 查找顺序只在这里（`resolve` 与 `locate` 共用）：`--config` 就只有它一个；
/// 否则项目级 → 用户级 → 系统级。`project`：项目级命中（`resolve` 传复制后改用副本的结果，
/// `locate` 传只读命中的模板或副本）；`None`：没有项目级候选。
fn candidate_paths(
    explicit: Option<&Path>,
    env: &Env,
    project: Option<ProjectHit>,
) -> Vec<PathBuf> {
    match explicit {
        Some(path) => vec![path.to_path_buf()],
        None => project
            .map(ProjectHit::into_path)
            .into_iter()
            .chain(user_config(env))
            .chain(system_candidates(env))
            .collect(),
    }
}

/// cwd 逐级向上（git 风格），每一级先看运行时副本、再看模板。`copy_runtime` 为真时只有模板
/// 就按守护进程启动的语义复制出同目录副本、改用副本——受管的模板永远只被读；为假时
/// 只报模板，不碰文件（`resguard config` 的只读路径）。到文件系统根为止，第一个命中的即用，
/// 不再向上。`cwd` 没有就没有项目级候选。
fn project_hit(env: &Env, copy_runtime: bool) -> Result<Option<ProjectHit>, Unusable> {
    let Some(mut dir) = env.cwd.clone() else {
        return Ok(None);
    };
    loop {
        let runtime = dir.join(PROJECT_RUNTIME);
        if runtime.is_file() {
            return Ok(Some(ProjectHit::Runtime(runtime)));
        }
        let template = dir.join(PROJECT_CONFIG);
        if template.is_file() {
            return if copy_runtime {
                make_runtime_copy(&template, &runtime).map(|copy| Some(ProjectHit::Runtime(copy)))
            } else {
                Ok(Some(ProjectHit::Template(template)))
            };
        }
        // 到根了：根的 parent 还是自己，pop 返回 false
        if !dir.pop() {
            return Ok(None);
        }
    }
}

/// 项目级命中的两种形态。
#[derive(Clone, Debug)]
enum ProjectHit {
    /// 命中运行时副本：已在的，或按守护进程启动语义刚复制出来的。
    Runtime(PathBuf),
    /// 只命中受管模板，副本还没有（只有 `locate` 的只读路径会返回它）。
    Template(PathBuf),
}

impl ProjectHit {
    /// 命中的文件；模板时就是模板的路径。
    fn into_path(self) -> PathBuf {
        match self {
            ProjectHit::Runtime(path) | ProjectHit::Template(path) => path,
        }
    }
}

/// 依次读候选，第一个存在的赢。读不了或不合法直接报错，不往后找；一个都不存在返回 `None`。
fn read_first(candidates: Vec<PathBuf>) -> Result<Option<Source>, Unusable> {
    for path in candidates {
        match std::fs::read(&path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                return match config::parse(&text) {
                    Ok(config) => Ok(Some(Source::File {
                        path,
                        bytes,
                        config,
                    })),
                    Err(error) => Err(Unusable { path, error }),
                };
            }
            // 没有这个文件：看下一个位置
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(Unusable {
                    path,
                    error: ConfigError {
                        field: String::new(),
                        message: format!("读取配置失败：{e}"),
                    },
                });
            }
        }
    }
    Ok(None)
}

/// 把模板复制成同目录的运行时副本。模板先过一遍解析与校验：不合法的模板直接报错，
/// 不留下坏副本。副本是模板的字节级复制（注释与排版原样），经 config_write 的原子写落盘；
/// 建不出来（目录只读一类）就拒启——与「配置存在但不合法拒启」同一种保守。
fn make_runtime_copy(template: &Path, copy: &Path) -> Result<PathBuf, Unusable> {
    let bytes = std::fs::read(template).map_err(|error| Unusable {
        path: template.to_path_buf(),
        error: ConfigError {
            field: String::new(),
            message: format!("读取配置失败：{error}"),
        },
    })?;
    if let Err(error) = config::parse(&String::from_utf8_lossy(&bytes)) {
        return Err(Unusable {
            path: template.to_path_buf(),
            error,
        });
    }
    super::config_write::write_atomically(copy, &bytes).map_err(|error| Unusable {
        path: copy.to_path_buf(),
        error: ConfigError {
            field: String::new(),
            message: format!(
                "无法创建运行时副本 {}：{error}（目录只读？用 --config 指一份可写的配置，或把检出设为可写）",
                copy.display()
            ),
        },
    })?;
    eprintln!(
        "resguard: 已从 {} 复制出运行时副本 {}（运行时修改只写副本；想用仓库默认值就删掉它）",
        template.display(),
        copy.display()
    );
    Ok(copy.to_path_buf())
}

/// 系统级候选。unix：固定路径，总是候选。
/// Windows：`%ProgramData%` 没设时 system_config 是空的相对路径——跳过它，比猜路径诚实（规格 §6）。
#[cfg(unix)]
fn system_candidates(env: &Env) -> Option<PathBuf> {
    Some(env.system_config.clone())
}

#[cfg(windows)]
fn system_candidates(env: &Env) -> Option<PathBuf> {
    env.system_config
        .is_absolute()
        .then(|| env.system_config.clone())
}

/// 用户配置的位置：`$XDG_CONFIG_HOME/resguard/config.toml`；没设就是 `~/.config/resguard/config.toml`。
/// 两个环境变量都没有时没有用户级的位置，只剩系统级的那一个。
///
/// Windows：`%APPDATA%/resguard/config.toml`（规格 §6）；`%APPDATA%` 没设就没有用户级的位置。
fn user_config(env: &Env) -> Option<PathBuf> {
    // 设了但是空的，按没设处理。判断放在这里而不只放在 `Env::from_env`：手工构造的 `Env` 也要守这条
    let dir = match env.xdg_config_home.as_deref().filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        // unix：`$XDG_CONFIG_HOME` 没设退 `~/.config`
        #[cfg(unix)]
        None => env
            .home
            .as_ref()
            .map(|home| PathBuf::from(home).join(".config"))?,
        // Windows：没有用户级的位置
        #[cfg(windows)]
        None => return None,
    };
    Some(dir.join(USER_CONFIG))
}

/// 运行时修改写回到哪个文件（总览 §4）。启动时读到了配置文件的，写回的就是那个文件，不用到这里来；
/// 这里定的是启动时哪里都没有配置文件时、第一次写回新建在哪：
///
/// - 系统实例（unix=root，Windows=LocalSystem，总览 D-19）：系统级位置（Windows 上
///   `%ProgramData%` 没设时没有地方可写，返回 `None`）。
/// - 用户实例：自己配置目录里的位置，不去动系统级的那份。unix 既没有 `$XDG_CONFIG_HOME` 也没有 `HOME`
///   （Windows 没有 `%APPDATA%`）时没有地方可写，返回 `None`：运行时修改只在内存里生效
///   （Task 24 的 `WriteError::Nowhere`）。
pub fn write_target(env: &Env, system: bool) -> Option<PathBuf> {
    if system {
        #[cfg(unix)]
        return Some(PathBuf::from(SYSTEM_CONFIG));
        #[cfg(windows)]
        return env
            .system_config
            .is_absolute()
            .then(|| env.system_config.clone());
    }
    user_config(env)
}

/// 配置来源级别的文案（`GET /api/info` 的 ③ 组），与 README「配置文件查找顺序」同一套说法。
/// `explicit`：启动命令给了 `--config`；`found`：实际读到的文件，全默认值时是 `None`。
/// 到这里的时候文件已经读完：这里只按「启动时怎么走到它」定级别。
pub fn describe_source(explicit: bool, found: Option<&Path>, env: &Env) -> &'static str {
    if explicit {
        return "--config 指定";
    }
    let Some(path) = found else {
        return "内置默认值";
    };
    if path.file_name().and_then(|name| name.to_str()) == Some("resguard.runtime.toml") {
        return "项目级运行时副本";
    }
    if path == env.system_config {
        return "系统级";
    }
    if user_config(env).as_deref() == Some(path) {
        return "用户级";
    }
    "配置文件"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::fixture::q;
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

    #[test]
    fn describe_source_names_the_level_the_same_way_as_the_readme() {
        let dir = tempfile::tempdir().unwrap();
        let env = env_in(dir.path());
        // 显式 --config 最优先，指向哪里都算它
        assert_eq!(
            describe_source(true, Some(Path::new("/anywhere/x.toml")), &env),
            "--config 指定"
        );
        // 没有文件：内置默认值
        assert_eq!(describe_source(false, None, &env), "内置默认值");
        // 项目级的运行时副本按文件名认
        assert_eq!(
            describe_source(
                false,
                Some(&dir.path().join("repo/conf/resguard.runtime.toml")),
                &env
            ),
            "项目级运行时副本"
        );
        // 系统级与用户级按既定位置认。用户级的位置两边都从 env 的用户级字段取
        // （unix 是 $XDG_CONFIG_HOME / HOME 回退，Windows 只认 %APPDATA% 同一字段），
        // 不在用例里手拼 `~/.config` 形状——那不是所有平台的既定位置
        assert_eq!(
            describe_source(false, Some(&env.system_config), &env),
            "系统级"
        );
        let appdata = dir.path().join("appdata");
        let mut env_user = env_in(dir.path());
        env_user.xdg_config_home = Some(appdata.clone().into_os_string());
        assert_eq!(
            describe_source(false, Some(&appdata.join(USER_CONFIG)), &env_user),
            "用户级"
        );
        // 别的路径（--config 之外理论上走不到）：如实说「配置文件」，不编造级别
        assert_eq!(
            describe_source(false, Some(Path::new("/tmp/loose.toml")), &env),
            "配置文件"
        );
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
        let valid = q(VALID);
        write(&explicit, &valid);
        assert_eq!(
            resolve(Some(&explicit), &env),
            Ok(Source::File {
                path: explicit.clone(),
                bytes: valid.as_bytes().to_vec(),
                config: config::parse(&valid).unwrap()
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

    // Windows 没有 `~/.config` 回退（用户级只认 %APPDATA%）：回退语义相关用例只跑 unix
    #[cfg(unix)]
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
        // 仓库根与中间目录各放一份模板：最近的一份赢；命中的那份先复制出同目录的运行时副本再改用副本
        let outer = workspace.join(PROJECT_CONFIG);
        let inner = workspace.join("crates/x").join(PROJECT_CONFIG);
        write(&outer, &q("[control]\ntarget_cpu = 10\n"));
        write(&inner, &q("[control]\ntarget_cpu = 20\n"));

        // cwd 在 crates/x/src：先命中 crates/x 的那份，用的是它的副本
        let env = Env {
            cwd: Some(workspace.join("crates/x/src")),
            ..env_in(dir.path())
        };
        assert_eq!(path_of(&resolve(None, &env)), runtime_copy(&inner));

        // 中间那份（连同它的副本）都拿走之后，向上找到仓库根那份并复制出它的副本
        std::fs::remove_file(&inner).unwrap();
        std::fs::remove_file(runtime_copy(&inner)).unwrap();
        let env = Env {
            cwd: Some(workspace.join("crates/x/src")),
            ..env_in(dir.path())
        };
        assert_eq!(path_of(&resolve(None, &env)), runtime_copy(&outer));

        // cwd 在仓库外的另一个子树：什么都不命中，落到默认值
        let env = Env {
            cwd: Some(dir.path().join("elsewhere")),
            ..env_in(dir.path())
        };
        assert_eq!(resolve(None, &env), Ok(Source::Defaults));
    }

    #[cfg(unix)]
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
        write(&project, &q("[control]\ntarget_cpu = 150\n"));
        write(&home_config(&env), "[control]\ntarget_cpu = 20\n");
        env.cwd = Some(dir.path().join("workspace/src"));
        let error = resolve(None, &env).unwrap_err();
        assert_eq!(
            (error.path, error.error.field),
            (project, "control.target_cpu".to_owned())
        );
    }

    #[cfg(unix)]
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

    #[cfg(unix)]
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

    /// 副本与模板同目录、文件名固定。测试写字面量（常量随实现引入）。
    fn runtime_copy(template: &Path) -> PathBuf {
        template.parent().unwrap().join("resguard.runtime.toml")
    }

    fn env_with_cwd(root: &Path, cwd: PathBuf) -> Env {
        Env {
            cwd: Some(cwd),
            ..env_in(root)
        }
    }

    #[test]
    fn the_project_template_is_copied_and_the_copy_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let template = dir.path().join(PROJECT_CONFIG);
        let valid = q(VALID);
        write(&template, &valid);
        let env = env_with_cwd(dir.path(), dir.path().join("src"));
        let copy = runtime_copy(&template);
        assert_eq!(path_of(&resolve(None, &env)), copy, "应改用刚生成的副本");
        assert_eq!(
            std::fs::read_to_string(&copy).unwrap(),
            valid,
            "副本是模板的字节级复制"
        );
        assert_eq!(
            std::fs::read_to_string(&template).unwrap(),
            valid,
            "模板原样保留"
        );
    }

    #[test]
    fn an_existing_runtime_copy_wins_over_the_template() {
        let dir = tempfile::tempdir().unwrap();
        let template = dir.path().join(PROJECT_CONFIG);
        write(&template, &q("[control]\ntarget_cpu = 30\n"));
        let copy = runtime_copy(&template);
        write(&copy, &q("[control]\ntarget_cpu = 45\n"));
        let env = env_with_cwd(dir.path(), dir.path().join("src"));
        assert_eq!(path_of(&resolve(None, &env)), copy);
        assert_eq!(
            std::fs::read_to_string(&template).unwrap(),
            q("[control]\ntarget_cpu = 30\n"),
            "模板不被碰"
        );
    }

    #[test]
    fn an_invalid_template_is_refused_and_leaves_no_copy() {
        // 实现前后这条都成立（今天就不合法即拒）；守的是「不留下坏副本」这个新约束
        let dir = tempfile::tempdir().unwrap();
        let template = dir.path().join(PROJECT_CONFIG);
        write(&template, &q("[control]\ntarget_cpu = 150\n"));
        let env = env_with_cwd(dir.path(), dir.path().join("src"));
        let error = resolve(None, &env).unwrap_err();
        assert_eq!(error.path, template);
        assert_eq!(error.error.field, "control.target_cpu");
        assert!(!runtime_copy(&template).exists(), "不合法的模板不产生副本");
    }

    // Windows 目录没有 POSIX mode 位，「只读目录挡住创建」语义不同，本用例限 unix
    #[cfg(unix)]
    #[test]
    fn a_copy_that_cannot_be_created_stops_startup() {
        let dir = tempfile::tempdir().unwrap();
        let conf_dir = dir.path().join("conf");
        let template = conf_dir.join("resguard.toml");
        write(&template, VALID);
        let env = env_with_cwd(dir.path(), dir.path().join("src"));
        // conf 目录只读：副本建不出来。测完恢复权限，tempdir 才能清掉自己
        use std::os::unix::fs::PermissionsExt;
        let readonly = {
            let mut perms = std::fs::metadata(&conf_dir).unwrap().permissions();
            perms.set_mode(0o555);
            perms
        };
        std::fs::set_permissions(&conf_dir, readonly).unwrap();
        let error = resolve(None, &env).unwrap_err();
        assert_eq!(error.path, runtime_copy(&template), "报的是副本的路径");
        assert!(
            error.error.message.contains("运行时副本"),
            "{}",
            error.error.message
        );
        let writable = {
            let mut perms = std::fs::metadata(&conf_dir).unwrap().permissions();
            perms.set_mode(0o755);
            perms
        };
        std::fs::set_permissions(&conf_dir, writable).unwrap();
    }

    #[test]
    fn a_copy_is_not_borrowed_from_another_level() {
        // 外层已有副本（内容 90）、内层只有模板（内容 20）：命中内层模板，副本建在内层，不跨级借用
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let outer_template = workspace.join(PROJECT_CONFIG);
        write(&outer_template, "[control]\ntarget_cpu = 10\n");
        write(
            &runtime_copy(&outer_template),
            "[control]\ntarget_cpu = 90\n",
        );
        let inner_template = workspace.join("crates/x").join(PROJECT_CONFIG);
        write(&inner_template, &q("[control]\ntarget_cpu = 20\n"));
        let env = env_with_cwd(dir.path(), workspace.join("crates/x/src"));
        let inner_copy = runtime_copy(&inner_template);
        assert_eq!(path_of(&resolve(None, &env)), inner_copy);
        assert_eq!(
            std::fs::read_to_string(&inner_copy).unwrap(),
            q("[control]\ntarget_cpu = 20\n"),
            "副本从同目录模板派生"
        );
    }

    /// 目录里的文件名清单（比对「只读解析前后目录不变」用）。
    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn locate_names_each_source_level() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let template = workspace.join(PROJECT_CONFIG);
        write(&template, &q("[control]\ntarget_cpu = 30\n"));
        let copy = runtime_copy(&template);
        let mut env = env_with_cwd(dir.path(), workspace.join("src"));

        // 项目级已有运行时副本：就是它；级别用 /api/info 的同一套文案
        write(&copy, &q("[control]\ntarget_cpu = 45\n"));
        assert_eq!(
            locate(&env),
            Ok(Located::File {
                path: copy.clone(),
                level: "项目级运行时副本",
                runtime_copy_pending: None,
            })
        );
        // 只有受管模板：报模板（项目级），副本还没有——将来的副本路径单独给出
        std::fs::remove_file(&copy).unwrap();
        assert_eq!(
            locate(&env),
            Ok(Located::File {
                path: template.clone(),
                level: "项目级",
                runtime_copy_pending: Some(copy.clone()),
            })
        );
        std::fs::remove_file(&template).unwrap();

        // 用户级：$XDG_CONFIG_HOME 优先于 HOME
        let xdg = dir.path().join("xdg");
        write(&xdg.join(USER_CONFIG), &q("[control]\ntarget_cpu = 40\n"));
        env.xdg_config_home = Some(xdg.clone().into_os_string());
        assert_eq!(
            locate(&env),
            Ok(Located::File {
                path: xdg.join(USER_CONFIG),
                level: "用户级",
                runtime_copy_pending: None,
            })
        );
        env.xdg_config_home = None;
        // HOME 回退（unix）：Windows 用户级只认 %APPDATA% 一处，没有这段
        #[cfg(unix)]
        {
            write(&home_config(&env), &q("[control]\ntarget_cpu = 20\n"));
            assert_eq!(
                locate(&env),
                Ok(Located::File {
                    path: home_config(&env),
                    level: "用户级",
                    runtime_copy_pending: None,
                })
            );
            std::fs::remove_file(home_config(&env)).unwrap();
        }
        // 系统级
        write(&env.system_config, &q(VALID));
        assert_eq!(
            locate(&env),
            Ok(Located::File {
                path: env.system_config.clone(),
                level: "系统级",
                runtime_copy_pending: None,
            })
        );
        // 一处都没有：内置默认值
        std::fs::remove_file(&env.system_config).unwrap();
        assert_eq!(locate(&env), Ok(Located::Defaults));
    }

    #[test]
    fn locate_creates_nothing_the_template_stays_without_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let template = workspace.join(PROJECT_CONFIG);
        write(&template, &q(VALID));
        let env = env_with_cwd(dir.path(), workspace.join("src"));
        let conf = workspace.join("conf");
        let before = listing(&conf);
        assert_eq!(
            locate(&env),
            Ok(Located::File {
                path: template.clone(),
                level: "项目级",
                runtime_copy_pending: Some(runtime_copy(&template)),
            })
        );
        assert_eq!(listing(&conf), before, "只读解析不产生任何文件");
        assert_eq!(
            std::fs::read_to_string(&template).unwrap(),
            q(VALID),
            "模板原样保留"
        );
    }

    #[test]
    fn locate_stops_at_a_broken_file_instead_of_falling_through() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        write(
            &workspace.join(PROJECT_CONFIG),
            &q("[control]\ntarget_cpu = 150\n"),
        );
        let mut env = env_with_cwd(dir.path(), workspace.join("src"));
        write(&home_config(&env), &q(VALID));
        // 模板不合法：报它的错，不去用用户级那份
        let error = locate(&env).unwrap_err();
        assert_eq!(error.path, workspace.join(PROJECT_CONFIG));
        assert_eq!(error.error.field, "control.target_cpu");
        // 用户级那份坏了也一样：报它的错，不去用系统级。用户级位置从 env 的用户级字段取
        // （unix 是 $XDG_CONFIG_HOME 优先，Windows 是 %APPDATA%——同一个字段，两边都指到它）
        std::fs::remove_file(workspace.join(PROJECT_CONFIG)).unwrap();
        let xdg = dir.path().join("xdg");
        write(&xdg.join(USER_CONFIG), &q("[control]\ntarget_cpu = 150\n"));
        env.xdg_config_home = Some(xdg.clone().into_os_string());
        write(&env.system_config, &q(VALID));
        let error = locate(&env).unwrap_err();
        assert_eq!(error.path, xdg.join(USER_CONFIG));
        assert_eq!(error.error.field, "control.target_cpu");
    }

    #[test]
    fn locate_agrees_with_resolve_on_the_nearest_level() {
        // 内层只有模板、外层已有副本：两边都命中内层——resolve 复制出内层副本，locate 报内层模板
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        write(
            &workspace.join(PROJECT_CONFIG),
            &q("[control]\ntarget_cpu = 10\n"),
        );
        write(
            &runtime_copy(&workspace.join(PROJECT_CONFIG)),
            &q("[control]\ntarget_cpu = 90\n"),
        );
        let inner = workspace.join("crates/x");
        write(
            &inner.join(PROJECT_CONFIG),
            &q("[control]\ntarget_cpu = 20\n"),
        );
        let env = env_with_cwd(dir.path(), inner.join("src"));
        assert_eq!(
            locate(&env),
            Ok(Located::File {
                path: inner.join(PROJECT_CONFIG),
                level: "项目级",
                runtime_copy_pending: Some(runtime_copy(&inner.join(PROJECT_CONFIG))),
            })
        );
        // 同一布局下 resolve（守护进程的语义）命中刚复制出的内层副本：同一级、同一个目录
        assert_eq!(
            path_of(&resolve(None, &env)),
            runtime_copy(&inner.join(PROJECT_CONFIG))
        );
    }
}
