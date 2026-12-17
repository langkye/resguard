# 开发环境零配置直启 —— 实现计划（条目 9）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** IDE（RustRover Cargo run，零参数）与终端 `cargo run` 都能直启 daemon：配置自动发现、运行时目录自动注入与自建、运行产物落项目内 `var/`。

**Architecture:** 配置发现在 `config_file.rs` 加项目级候选（cwd 逐级向上，`Env.cwd` 承载，root 跳过）；运行时目录末级自建放 `paths.rs`（launch 拿锁前调用，`lock` 语义不变）；`store.path` 相对路径以「配置文件所在目录」为基准，在 `launch.rs` 展开；仓库自带 `conf/` 两份模板 + `.cargo/config.toml` 注入 + `scripts/dev.sh`。

**Tech Stack:** Rust workspace（`resguard`、`resguard-core`），cargo `[env] relative`（1.74+，本机 1.100.1 实测），SQLite 存储不变。

**规格：** [2026-12-17-dev-zero-config-design.md](../specs/2026-12-17-dev-zero-config-design.md)。分支 `macmini/dev-zero-config`（自 origin/main `644f21a`）。规格 §9 的 D1–D7 在放行时由用户定案；本计划按推荐口径写，若裁定不同，改对应任务的实现与测试再继续。

**执行规则（沿用）：** 五步 TDD（每步先跑红再实现）；每任务一提交；提交信息 `<type>: <description>`，**无署名行**；不合并 main、不强推；测试失败改实现不改测试语义（规格驱动的语义变更除外，任务里注明）；GateGuard 首次 Edit/Write 每文件拦一次——在正文呈报四要素后原样重试同一调用，**禁用** `ECC_GATEGUARD=off` 与 `ECC_DISABLED_HOOKS`；shell 是 zsh。

**已核对的环境事实：** 集成测试全部显式 `--config` 且显式设 `XDG_RUNTIME_DIR`（`tests/support/mod.rs` 的 `spawn()`）；`Store::open` 已 `create_dir_all(parent)`；`lock::acquire` 不创建目录（测试 `a_missing_lock_directory_is_reported_not_created` 锁定该语义，本计划不动它）；`is_root()` 在 `launch.rs`；本机 cargo 1.100.1 实测 `[env] relative` 锚定 `.cargo` 父目录、子目录运行同样命中、已有环境变量胜出。

## 文件结构

| 任务 | 动作 | 文件 |
|---|---|---|
| 1 | 改 | `crates/resguard/src/daemon/config_file.rs`（`Env.cwd`、`project_config`、候选链）、`crates/resguard/src/daemon/launch.rs`（root 跳过的接线） |
| 2 | 改/建 | `crates/resguard/src/daemon/launch.rs`（启动打印）、`crates/resguard/tests/zero_config.rs`（新建，含 `wait_for_stderr` 助手） |
| 3 | 改 | `crates/resguard/src/daemon/paths.rs`（`ensure_runtime_dir`）、`crates/resguard/src/daemon/launch.rs`（拿锁前调用）、`tests/zero_config.rs`（+2 集成用例） |
| 4 | 改 | `crates/resguard-core/src/config/mod.rs`（校验放宽 + 测试重写）、`crates/resguard/src/daemon/launch.rs`（`resolve_store_path`）、`tests/zero_config.rs`（+1 集成用例） |
| 5 | 建/改 | `conf/resguard.toml`、`conf/resguard.example.toml`、`.cargo/config.toml`、`.gitignore`、`var/README.md`、`scripts/dev.sh`（+x）、`tests/zero_config.rs`（+2 锚定用例） |
| 6 | 改 | `docs/DEVELOPMENT.md`、`README.md`、`docs/superpowers/specs/2026-12-14-resguard-design.md`、`docs/architecture.md`、`crates/resguard/src/cli.rs`、`docs/README.md` |
| 7 | 验 | 收尾门（无新提交，除非修复） |

---

### Task 1: 配置发现加 cwd 逐级向上的项目级候选

**Files:**
- Modify: `crates/resguard/src/daemon/config_file.rs`
- Modify: `crates/resguard/src/daemon/launch.rs`（`daemon()` 里 root 跳过）

- [ ] **Step 1: 写失败测试**（`config_file.rs` 的 `mod tests`）

`env_in` 助手加 `cwd: None` 字段（现有 5 个用例的 `Env { …, ..env }` 结构体更新语法不用动）：

```rust
    /// `home` 与系统级配置都落在临时目录里，`$XDG_CONFIG_HOME` 没设。
    fn env_in(root: &Path) -> Env {
        Env {
            xdg_config_home: None,
            home: Some(root.join("home").into_os_string()),
            system_config: root.join("etc/resguard/config.toml"),
            cwd: None,
        }
    }
```

新增三个用例（`PROJECT_CONFIG` 是同文件私有常量，测试模块经 `super::*` 可用）：

```rust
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
```

- [ ] **Step 2: 跑红**

Run: `cargo test -p resguard --lib daemon::config_file`
Expected: 编译失败（`Env` 没有 `cwd` 字段）——字段不存在即红。

- [ ] **Step 3: 最小实现**

`config_file.rs`：模块 doc（第 1 行）改为

```rust
//! 配置文件在哪（README「配置」一节）：`--config` 指定的文件最优先；否则从 cwd 逐级向上找仓库自带的
//! `conf/resguard.toml`，再找用户目录与系统目录，都没有就用默认值。
```

常量区加：

```rust
/// 项目级配置在每个待查目录下的相对位置（规格「开发环境零配置直启」）。
const PROJECT_CONFIG: &str = "conf/resguard.toml";
```

`Env` 加字段与 `from_env` 改为：

```rust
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
```

`resolve` 的候选链改为（循环体与其余不动）：

```rust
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
```

`user_config` 之前加：

```rust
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
```

`launch.rs` 的 `daemon()` 改为（`start` 调用换 env 来源；root 跳过的理由见规格 §2.3——这行接线依赖进程 euid，无法单测，靠评审核对）：

```rust
pub fn daemon(config_path: Option<PathBuf>) -> ExitCode {
    let mut env = config_file::Env::from_env();
    if is_root() {
        // 系统实例（总览 D-19）不做项目级查找：root 的 cwd 可能落在任意目录，不加载来路不明的项目配置
        env.cwd = None;
    }
    let started = match start(config_path.as_deref(), &env) {
```

- [ ] **Step 4: 跑绿**

Run: `cargo test -p resguard --lib daemon::config_file && cargo test -p resguard --lib`
Expected: 全部 PASS（现有 5 个 config_file 用例不变绿）。

- [ ] **Step 5: 提交**

```bash
git add crates/resguard/src/daemon/config_file.rs crates/resguard/src/daemon/launch.rs
git commit -m "feat: 配置发现增加 cwd 逐级向上的项目级 conf/resguard.toml"
```

---

### Task 2: 启动时打印实际使用的配置文件

**Files:**
- Modify: `crates/resguard/src/daemon/launch.rs`（`start()` 的 `Source::File` 分支）
- Create: `crates/resguard/tests/zero_config.rs`

- [ ] **Step 1: 写失败测试**（新建 `crates/resguard/tests/zero_config.rs`）

```rust
//! 零配置直启（规格「开发环境零配置直启」）的集成用例：不传 `--config`、不手工建目录也能起，
//! 且启动信息说得出用了哪份配置。现有用例都显式传 `--config`，互不影响。

mod support;

use std::time::{Duration, Instant};

use support::QUIET;

/// 轮询 stderr 文件直到出现 `needle`；子进程退出即失败。返回整个 stderr 文本。
/// 后续任务（Task 3–5）新增的集成用例复用这个助手。
fn wait_for_stderr(
    stderr_path: &std::path::Path,
    needle: &str,
    child: &mut std::process::Child,
) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = std::fs::read_to_string(stderr_path).unwrap_or_default();
        if text.contains(needle) {
            return text;
        }
        if let Some(status) = child.try_wait().expect("查询子进程状态") {
            panic!("daemon 提前退出（{status}）。stderr：\n{text}");
        }
        assert!(
            Instant::now() < deadline,
            "10 秒内 stderr 没有出现「{needle}」。stderr：\n{text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn startup_says_which_config_file_it_uses() {
    // 显式 --config：打印的就是那个文件（现有脚手架总是显式传 --config）
    let daemon = support::Daemon::start(QUIET);
    let text = daemon.stderr_text();
    assert!(
        text.contains("使用配置文件"),
        "启动信息应说明用了哪份配置。stderr：\n{text}"
    );
    assert!(
        text.contains(daemon.config_path.display().to_string().as_str()),
        "打印的应是实际读取的文件。stderr：\n{text}"
    );
}
```

- [ ] **Step 2: 跑红**

Run: `cargo test -p resguard --test zero_config`
Expected: FAIL——断言 `text.contains("使用配置文件")` 不成立（现在只有 Defaults 才有提示行）。

- [ ] **Step 3: 最小实现**（`launch.rs` 的 `Source::File` 分支加一行）

```rust
            Source::File {
                path,
                bytes,
                config,
            } => {
                // 零配置直启时「到底用了哪份配置」要看启动信息才知道：明说
                eprintln!("resguard: 使用配置文件 {}", path.display());
                // 启动时读的这个文件：监听它所在的目录，运行时修改也写回它
                let write_to = Some(path.clone());
                (config, Some(path), Some(bytes), write_to)
            }
```

- [ ] **Step 4: 跑绿**

Run: `cargo test -p resguard --test zero_config`
Expected: 1 个用例 PASS。

- [ ] **Step 5: 提交**

```bash
git add crates/resguard/src/daemon/launch.rs crates/resguard/tests/zero_config.rs
git commit -m "feat: 启动时打印实际使用的配置文件"
```

---

### Task 3: daemon 自动创建运行时目录末级

**Files:**
- Modify: `crates/resguard/src/daemon/paths.rs`（`ensure_runtime_dir` + 单测）
- Modify: `crates/resguard/src/daemon/launch.rs`（拿锁前调用）
- Modify: `crates/resguard/tests/zero_config.rs`（+2 集成用例）

- [ ] **Step 1: 写失败测试**

单元（`paths.rs` 的 `mod tests`）：

```rust
    #[test]
    fn the_last_level_of_the_runtime_dir_is_created_private_and_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        ensure_runtime_dir(&run, true).unwrap();
        assert!(run.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&run).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "运行时目录只给主人用");
        }
        // 已存在时是幂等成功
        ensure_runtime_dir(&run, true).unwrap();
    }

    #[test]
    fn only_the_last_level_is_created_missing_parents_are_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("missing/run");
        let error = ensure_runtime_dir(&run, true).unwrap_err();
        assert!(error.contains("无法创建运行时目录"), "{error}");
        assert!(
            !dir.path().join("missing").exists(),
            "不替用户新建上层目录"
        );
    }

    #[test]
    fn the_fallback_directory_is_never_created_by_us() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        ensure_runtime_dir(&run, false).unwrap();
        assert!(
            !run.exists(),
            "回退目录（生产上是 /run）由系统提供，daemon 不创建"
        );
    }
```

集成（`tests/zero_config.rs` 追加；`support::spawn(config_path, runtime_dir, stderr)` 允许 runtime_dir 不存在）。文件顶部 imports 改为（Task 2 时只有 `use support::QUIET;`）：

```rust
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use support::{ensure_dead, spawn, QUIET};
```

用例：

```rust
/// 每个用例各自写一份最小配置：store 落临时目录、HTTP 关、维持全关（QUIET）。
fn write_quiet_config_text(dir: &std::path::Path) -> String {
    format!(
        "[store]\npath = \"{}\"\n[api]\nhttp_enabled = false\n{}",
        dir.join("history.db").display(),
        QUIET
    )
}

fn write_quiet_config(dir: &std::path::Path) -> std::path::PathBuf {
    let config = dir.join("config.toml");
    std::fs::write(&config, write_quiet_config_text(dir)).unwrap();
    config
}

#[test]
fn the_daemon_creates_the_last_level_of_the_runtime_dir_itself() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_quiet_config(dir.path());
    let run = dir.path().join("run"); // 故意不存在
    let stderr_path = dir.path().join("stderr.log");
    let mut child = support::spawn(
        &config,
        &run,
        Stdio::from(std::fs::File::create(&stderr_path).unwrap()),
    );
    wait_for_stderr(&stderr_path, "ResGuard 已启动", &mut child);
    assert!(run.is_dir(), "末级运行时目录应由 daemon 创建");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&run).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "运行时目录只给主人用");
    }
    ensure_dead(&mut child);
}

#[test]
fn zero_config_startup_picks_up_the_project_config_by_walking_up() {
    let dir = tempfile::tempdir().unwrap();
    // 伪仓库：<root>/conf/resguard.toml；cwd 在更深的子目录，逐级向上要能找到
    let conf = dir.path().join("conf/resguard.toml");
    std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
    std::fs::write(&conf, write_quiet_config_text(dir.path())).unwrap();
    let deep = dir.path().join("deep/sub/dir");
    std::fs::create_dir_all(&deep).unwrap();
    let stderr_path = dir.path().join("stderr.log");
    let mut child = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .args(["daemon"])
        .current_dir(&deep)
        .env("XDG_RUNTIME_DIR", dir.path().join("run")) // 故意不存在：末级自建一并覆盖
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(&stderr_path).unwrap()))
        .spawn()
        .expect("拉起 resguard daemon");
    let text = wait_for_stderr(&stderr_path, "使用配置文件", &mut child);
    assert!(
        text.contains(conf.display().to_string().as_str()),
        "应命中项目级配置。stderr：\n{text}"
    );
    assert!(
        !text.contains("没有找到配置文件"),
        "不该落回默认值。stderr：\n{text}"
    );
    ensure_dead(&mut child);
}
```

- [ ] **Step 2: 跑红**

Run: `cargo test -p resguard --lib daemon::paths && cargo test -p resguard --test zero_config`
Expected: 单元三个编译失败（`ensure_runtime_dir` 不存在）；集成两个失败——子进程因「无法打开锁文件」提前退出，`wait_for_stderr` panic。

- [ ] **Step 3: 最小实现**

`paths.rs`（`lock_path` 之后）：

```rust
/// 拿锁之前建好运行时目录的末级（规格「开发环境零配置直启」；已裁定 daemon 自动创建末级，权限 0700）。
/// `create` 为假（`$XDG_RUNTIME_DIR` 没设，回退 `/run`）时什么都不做：/run 由系统提供。
/// 只建末级、不递归：父目录不存在就报错，不替用户造目录树；已存在的目录不动、不收紧权限。
pub fn ensure_runtime_dir(runtime_dir: &Path, create: bool) -> Result<(), String> {
    if !create || runtime_dir.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700)
    };
    #[cfg(not(unix))]
    let builder = std::fs::DirBuilder::new();
    match builder.create(runtime_dir) {
        Ok(()) => Ok(()),
        // 并发下别人刚好建了：等同已存在
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(format!(
            "无法创建运行时目录 {}：{error}（只建末级这一层，更上层请先存在；正式部署的目录由 systemd 提供）",
            runtime_dir.display()
        )),
    }
}
```

`launch.rs` 的 `start()`，取运行时目录与拿锁两行改为：

```rust
    // 先拿锁，再做别的（定案 M3）：同一目录已有实例时不留下任何痕迹
    let xdg_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    let runtime_dir = paths::runtime_dir(xdg_runtime_dir.as_deref());
    // 已裁定：daemon 自动创建运行时目录的末级（0700）；$XDG_RUNTIME_DIR 没设（回退 /run）时不建——/run 由系统提供
    paths::ensure_runtime_dir(
        &runtime_dir,
        xdg_runtime_dir
            .as_deref()
            .filter(|dir| !dir.is_empty())
            .is_some(),
    )
    .map_err(StartError::Io)?;
    let instance = lock::acquire(&runtime_dir).map_err(StartError::Lock)?;
```

- [ ] **Step 4: 跑绿**

Run: `cargo test -p resguard --lib && cargo test -p resguard --test zero_config`
Expected: 全部 PASS（含现有 `lock.rs` 用例——`acquire` 语义未动）。

- [ ] **Step 5: 提交**

```bash
git add crates/resguard/src/daemon/paths.rs crates/resguard/src/daemon/launch.rs crates/resguard/tests/zero_config.rs
git commit -m "feat: daemon 自动创建运行时目录末级（0700）"
```

---

### Task 4: store.path 允许相对路径（基准 = 配置文件所在目录）

规格驱动的语义变更（D4）：原校验测试 `store_path_must_be_absolute_or_start_with_a_tilde` 编码旧规则，按新规格重写为 `store_path_may_be_absolute_tilde_or_relative_but_not_empty`。

**Files:**
- Modify: `crates/resguard-core/src/config/mod.rs`（校验 + 测试重写）
- Modify: `crates/resguard/src/daemon/launch.rs`（`resolve_store_path`）
- Modify: `crates/resguard/tests/zero_config.rs`（+1 集成用例）

- [ ] **Step 1: 写失败测试**

单元（`config/mod.rs` 的 `mod tests`，**替换**原 `store_path_must_be_absolute_or_start_with_a_tilde` 整个函数）：

```rust
    #[test]
    fn store_path_may_be_absolute_tilde_or_relative_but_not_empty() {
        // 相对路径放行（2026-12-17 零配置直启）：基准 = 提供它的配置文件所在目录（launch 展开）
        parse("[store]\npath = \"../var/data/history.db\"\n").unwrap();
        parse("[store]\npath = \"var/data/history.db\"\n").unwrap();
        parse("[store]\npath = \"/var/lib/resguard/history.db\"\n").unwrap();
        // 空串仍然拒绝
        assert_eq!(err("[store]\npath = \"\"\n").field, "store.path");
    }
```

单元（`launch.rs` 新增测试模块，文件此前没有）：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_store_paths_resolve_against_the_config_files_directory() {
        assert_eq!(
            resolve_store_path("/tmp/a.db", None, None).unwrap(),
            PathBuf::from("/tmp/a.db")
        );
        assert_eq!(
            resolve_store_path(
                "~/x.db",
                None,
                Some(std::ffi::OsStr::new("/home/u"))
            )
            .unwrap(),
            PathBuf::from("/home/u/x.db")
        );
        // join 保留 `..`，由文件系统解释（不做 canonicalize：库文件可能尚不存在）
        assert_eq!(
            resolve_store_path(
                "../var/data/history.db",
                Some(Path::new("/repo/conf/resguard.toml")),
                None
            )
            .unwrap(),
            PathBuf::from("/repo/conf/../var/data/history.db")
        );
        assert!(
            resolve_store_path("x.db", None, None).is_err(),
            "相对路径而没有配置文件可作基准：报错，不猜 cwd"
        );
    }
}
```

集成（`tests/zero_config.rs` 追加）：

```rust
#[test]
fn a_relative_store_path_lands_next_to_the_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let conf_dir = dir.path().join("conf");
    std::fs::create_dir_all(&conf_dir).unwrap();
    let config = conf_dir.join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[store]\npath = \"../data/history.db\"\n[api]\nhttp_enabled = false\n{}",
            QUIET
        ),
    )
    .unwrap();
    let stderr_path = dir.path().join("stderr.log");
    let mut child = support::spawn(
        &config,
        &dir.path().join("run"), // Task 3 之后末级自建，无需手工建
        Stdio::from(std::fs::File::create(&stderr_path).unwrap()),
    );
    wait_for_stderr(&stderr_path, "ResGuard 已启动", &mut child);
    assert!(
        dir.path().join("data/history.db").exists(),
        "相对 store.path 应相对配置文件所在目录：conf/../data/history.db"
    );
    ensure_dead(&mut child);
}
```

- [ ] **Step 2: 跑红**

Run: `cargo test -p resguard-core --lib config::tests && cargo test -p resguard --lib daemon::launch && cargo test -p resguard --test zero_config`
Expected: 校验用例失败（相对路径被拒，`parse(...).unwrap()` panic）；launch 测试编译失败（`resolve_store_path` 不存在）；集成用例失败（daemon 因校验拒绝启动而提前退出）。

- [ ] **Step 3: 最小实现**

`config/mod.rs` 校验（原 214–220 行的块替换为）：

```rust
    if s.path.is_empty() {
        return Err(ConfigError {
            field: "store.path".into(),
            message: "不能为空；绝对路径、~ 开头或相对路径（相对本配置文件所在目录）都行".into(),
        });
    }
```

`launch.rs`：imports 加 `use std::ffi::OsStr;`；`start()` 里 store path 一行替换为：

```rust
    let store_path = resolve_store_path(
        &config.store.path,
        config_file.as_deref(),
        env.home.as_deref(),
    )?;
```

`is_root()` 之前加：

```rust
/// `store.path` 的三种形态落成实际路径（规格 §5.1）：绝对原样；`~` 开头展开到 HOME；
/// 相对路径相对「提供这份配置的文件所在目录」——仓库自带的 conf/resguard.toml 写
/// `../var/data/history.db`，从任何 cwd 启动都落在仓库根的 var/data 下。
fn resolve_store_path(
    raw: &str,
    config_file: Option<&Path>,
    home: Option<&OsStr>,
) -> Result<PathBuf, StartError> {
    let expanded = config::expand_path(raw, home).ok_or(StartError::NoHome)?;
    if expanded.is_absolute() {
        return Ok(expanded);
    }
    let base = config_file.and_then(Path::parent).ok_or_else(|| {
        StartError::Io("store.path 是相对路径，但启动时没有配置文件可作基准".to_owned())
    })?;
    Ok(base.join(expanded))
}
```

- [ ] **Step 4: 跑绿**

Run: `cargo test -p resguard-core --lib && cargo test -p resguard --lib && cargo test -p resguard --test zero_config`
Expected: 全部 PASS。

- [ ] **Step 5: 提交**

```bash
git add crates/resguard-core/src/config/mod.rs crates/resguard/src/daemon/launch.rs crates/resguard/tests/zero_config.rs
git commit -m "feat: store.path 允许相对路径（基准=配置文件所在目录）"
```

---

### Task 5: 仓库自带开发默认配置与零配置直启脚手架

**Files:**
- Create: `conf/resguard.toml`、`conf/resguard.example.toml`、`.cargo/config.toml`、`var/README.md`、`scripts/dev.sh`（可执行位）
- Modify: `.gitignore`
- Modify: `crates/resguard/tests/zero_config.rs`（+2 锚定用例）

配置文件与脚手架本身是配置/基础设施（TDD 的配置文件例外），测试覆盖锚定断言；`.cargo/config.toml`、`.gitignore`、`scripts/dev.sh` 的行为靠 Task 7 手工冒烟验证。

- [ ] **Step 1: 写失败测试**（`tests/zero_config.rs` 追加）

```rust
/// 仓库根：crates/resguard 向上两级。
fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/resguard 向上两级是仓库根")
        .to_path_buf()
}

#[test]
fn the_shipped_dev_config_parses_and_keeps_the_quiet_defaults() {
    let text = std::fs::read_to_string(repo_root().join("conf/resguard.toml"))
        .expect("仓库应自带 conf/resguard.toml（clone 即跑）");
    let config = resguard_core::config::parse(&text).unwrap();
    assert!(!config.control.enabled, "开发默认不拉负载：control 关着");
    assert!(!config.memory.enabled, "开发默认不拉负载：memory 关着");
    assert_eq!(
        config.api.http_listen, "127.0.0.1:7789",
        "避开 agent 验证用的 7788"
    );
    assert_eq!(
        config.store.path, "../var/data/history.db",
        "相对仓库根的 var/data（规格：相对配置文件所在目录）"
    );
}

#[test]
fn the_shipped_example_template_parses_with_the_documented_defaults() {
    let text = std::fs::read_to_string(repo_root().join("conf/resguard.example.toml"))
        .expect("仓库应自带 conf/resguard.example.toml（部署模板）");
    let config = resguard_core::config::parse(&text).unwrap();
    // 模板即 README「配置」一节的默认值：全开着、7788、~ 开头路径
    assert!(config.control.enabled);
    assert!(config.memory.enabled);
    assert_eq!(config.api.http_listen, "127.0.0.1:7788");
    assert_eq!(config.store.path, "~/.local/share/resguard/history.db");
}
```

- [ ] **Step 2: 跑红**

Run: `cargo test -p resguard --test zero_config`
Expected: FAIL——两份 conf 文件不存在，`read_to_string(...).expect(...)` panic。

- [ ] **Step 3: 建文件**

`conf/resguard.toml`：

```toml
# ResGuard 开发默认配置：clone 后零配置直启用的就是这份（查找顺序见 README「配置」）。
# control 与 memory 都关着：只采样、不拉负载；要试维持行为看 conf/resguard.example.toml。
[control]
enabled = false
target_cpu = 30.0
deadband = 5.0
max_workers = 0
max_cpu_share = 0.0

[memory]
enabled = false
target_percent = 40.0
deadband_percent = 3.0
safety_floor_percent = 12.0

[store]
# 相对路径相对「本配置文件所在目录」解释：conf/../var/data/history.db = 仓库根的 var/data/history.db
path = "../var/data/history.db"
retention_days = 7
auto_cleanup = true

[api]
http_enabled = true
# 7789：避开 agent 验证流程占用的 7788
http_listen = "127.0.0.1:7789"
```

`conf/resguard.example.toml`：

```toml
# ResGuard 配置模板（全字段）。正式部署：复制到 ~/.config/resguard/config.toml
# （或系统级 /etc/resguard/config.toml），按需修改；仓库里的 conf/resguard.toml 是开发默认，别直接改它。
# 查找顺序：--config → cwd 逐级向上的 conf/resguard.toml → 用户级 → /etc/resguard/config.toml → 内置默认值。

[control]
# 是否启用 CPU 维持（false 时只采样，不拉负载）
enabled = true
# 整机 CPU 利用率目标（%）
target_cpu = 30.0
# 死区半宽（%）：target ± deadband 内不动作
deadband = 5.0
# worker 数上限；0 = 跟随可见核数
max_workers = 0
# 可选 cgroup 硬上限（%）；Phase 2 起生效，当前忽略
max_cpu_share = 0.0

[memory]
# 是否启用内存维持（false 时只采样，不拉负载）
enabled = true
# 内存占用目标（% of total）
target_percent = 40.0
# 死区半宽（%）
deadband_percent = 3.0
# MemAvailable 低于此值（%）时 holder 立即全释放
safety_floor_percent = 12.0

[store]
# 历史库（SQLite）路径：绝对路径、~ 开头，或相对「本配置文件所在目录」的相对路径
path = "~/.local/share/resguard/history.db"
# 历史保留天数（超期自动清理）
retention_days = 7
# 是否随保留期自动清理
auto_cleanup = true

[api]
# 是否开 HTTP 面板（仅回环，浏览器访问）
http_enabled = true
# HTTP 监听地址：只允许回环地址（127.0.0.1 或 [::1]），端口不能为 0
http_listen = "127.0.0.1:7788"
```

`.cargo/config.toml`：

```toml
# 零配置直启（规格「开发环境零配置直启」）：cargo 在 build 脚本、rustc、cargo run 的环境里
# 把 XDG_RUNTIME_DIR 注入为「本 .cargo 所在目录（仓库根）+ var/run」的绝对路径。
# IDE（RustRover 的 Cargo run）与终端 cargo run 都走 cargo，同样生效；relative 需要 cargo 1.74+。
# 默认 force = false：shell 里已 export 的 XDG_RUNTIME_DIR 优先——开发 shell 里不要 export 它。
[env]
XDG_RUNTIME_DIR = { value = "var/run", relative = true }
```

`var/README.md`：

```markdown
# var/ —— 开发期运行产物

零配置直启（`cargo run -p resguard -- daemon`）把运行产物放在这里，全部不入版本控制：

- `var/run/`：socket 与单实例锁（daemon 自动创建末级，权限 0700）
- `var/data/`：历史库（`conf/resguard.toml` 的 `[store] path` 指向这里）
- `var/logs/`：开发期日志（`scripts/dev.sh` 的 tee 落点；产品本身不写文件日志）

正式部署不用这个目录：socket 在 systemd 给的运行时目录，库路径在配置里指到数据盘。
```

`scripts/dev.sh`（写完 `chmod +x scripts/dev.sh`，git 要记录 100755）：

```sh
#!/bin/sh
# 开发期前台起 daemon，把输出落一份到 var/logs/daemon.log，方便翻看。
# 产品不写文件日志（已裁定）：这只在开发期用；IDE 里跑 daemon 直接看 Run 窗口。
set -e
cd "$(dirname "$0")/.."
mkdir -p var/logs
cargo run -p resguard -- daemon 2>&1 | tee var/logs/daemon.log
```

`.gitignore` 末尾追加：

```

# 开发期运行产物（零配置直启；目录里只有这份说明文件入版本控制）
/var/*
!/var/README.md
```

- [ ] **Step 4: 跑绿 + 忽略规则核对**

Run: `cargo test -p resguard --test zero_config && git check-ignore -v var/run var/data var/logs var/README.md; git status --short`
Expected: 用例全 PASS；`git check-ignore` 对 `var/run`、`var/data`、`var/logs` 命中 `/var/*`，对 `var/README.md` **不**命中（无输出）；`git status` 只出现本任务的新文件。

- [ ] **Step 5: 提交**

```bash
git add conf/ .cargo/config.toml .gitignore var/README.md scripts/dev.sh crates/resguard/tests/zero_config.rs
git commit -m "feat: 仓库自带开发默认配置与零配置直启脚手架"
```

---

### Task 6: 文档同步

**Files:**
- Modify: `docs/DEVELOPMENT.md`、`README.md`、`docs/superpowers/specs/2026-12-14-resguard-design.md`、`docs/architecture.md`、`crates/resguard/src/cli.rs`、`docs/README.md`

- [ ] **Step 1: `docs/DEVELOPMENT.md`**——「## 运行守护进程」整节（现 34–53 行）替换为：

````markdown
## 运行守护进程（零配置直启）

clone 后零配置直启：`cargo run -p resguard -- daemon` 在仓库根、crate 子目录都能直接启动——

- 配置逐级向上找到仓库自带的 `conf/resguard.toml`（开发默认：维持全关只采样，HTTP 面板 `127.0.0.1:7789`）。查找顺序：`--config PATH` → cwd 逐级向上 `conf/resguard.toml`（最近者优先）→ `$XDG_CONFIG_HOME/resguard/config.toml`（未设则 `~/.config/resguard/config.toml`）→ `/etc/resguard/config.toml` → 内置默认值。启动时 stderr 打印实际使用的配置文件。
- 运行时目录由 `.cargo/config.toml` 注入 `XDG_RUNTIME_DIR`（仓库根 `var/run`；relative 需要 cargo 1.74+，IDE 的 Cargo run 走 cargo 同样生效），daemon 自动创建末级（0700）。
- 历史库落仓库根 `var/data`（`conf/resguard.toml` 的相对路径按「配置文件所在目录」解释）；库文件父目录缺失时 daemon 自动创建，创建失败按降级策略继续跑。

**IDE（RustRover）**：Cargo 运行配置的 Command 填 `run -p resguard -- daemon`，其余留默认。默认工作目录无论落在仓库根还是 crate 子目录，配置查找都能命中。

**终端**：

```bash
cargo run -p resguard -- daemon   # 前台跑，输出直接看终端
scripts/dev.sh                     # 同上，另把输出落一份到 var/logs/daemon.log
```

注意事项：

- 开发 shell 里不要 `export XDG_RUNTIME_DIR`：shell 里已有的值优先于 `.cargo/config.toml` 的注入（`force = false`），daemon 与 client 会落到不同 socket。开发期 client 命令也用 `cargo run -p resguard -- status` 这类形式跑。
- 检出目录嵌套过深时 `var/run/resguard.sock` 可能超过 unix socket 路径长度上限（macOS 约 104 字节）绑不上：把检出挪浅。
- 常驻交给 systemd（单元文件 `packaging/resguard.service`，安装步骤见 README「快速开始」）：部署不受本节影响——cwd=/ 命不中 conf，运行时目录由系统提供。

启动后：

- Unix socket 在 `$XDG_RUNTIME_DIR/resguard.sock`，权限 `0600`；同目录的 `resguard.lock` 用 flock 保证单实例。
- 配置文件存在但不合法会拒绝启动（退出码 1，报出文件与出错字段）；运行中修改文件（或发 `SIGHUP`）触发热重载，非法改动被拒绝并保留旧值。
- 事件（启动、HTTP 监听、控制动作、重载……）按 `2026-12-16 15:45:44 [info] ResGuard 已启动` 这样的格式打到 stderr（`本地时间 [级别] 内容`），同时写进库，可经 `/api/events` 查看。
- `SIGTERM` / `SIGINT` 干净退出（退出码 0），退出时删掉 socket 文件；库与配置保留。`SIGHUP` 只重载。
````

FAQ 两处：`macOS 上没设 XDG_RUNTIME_DIR` 条目（现 119 行）替换为：

```markdown
- **运行时目录建不出来**：`resguard: 无法启动：无法创建运行时目录 …（只建末级这一层，更上层请先存在；正式部署的目录由 systemd 提供）`，退出码 1。父目录不存在时先补上父目录；`$XDG_RUNTIME_DIR` 没设（回退 `/run`）时 daemon 不创建，请按部署方式提供。
```

`改了配置不生效` 条目里「确认改的是守护进程实际用的那个文件（`--config` 优先，其次是用户目录、系统目录）」改为「确认改的是守护进程实际用的那个文件（启动信息会打印路径）」。

- [ ] **Step 2: `README.md`**——「## 配置」节第 79 行（`` `~/.config/resguard/config.toml`（或 `/etc/resguard/config.toml`，`--config` 覆盖）： ``）替换为：

```markdown
查找顺序：`--config PATH` → cwd 逐级向上找 `conf/resguard.toml`（仓库自带的开发默认配置，clone 即跑；`conf/resguard.example.toml` 是全字段中文注释模板，正式部署复制一份再改）→ `~/.config/resguard/config.toml`（或 `/etc/resguard/config.toml`，`--config` 覆盖）→ 内置默认值。`[store] path` 的相对路径相对「提供它的配置文件所在目录」解释。用户级配置的默认值：
```

- [ ] **Step 3: 总览规格**（`docs/superpowers/specs/2026-12-14-resguard-design.md`）

§5.1 第 104 行（单实例保护条目）句末追加：

```markdown
`$XDG_RUNTIME_DIR` 已设置时，daemon 自动创建运行时目录的末级（权限 0700，失败拒绝启动）；回退 `/run` 永不创建（2026-12-17 增量）。
```

§6 第 132 行整句替换为：

```markdown
配置文件查找（2026-12-17 增量）：`--config` → cwd 逐级向上找 `conf/resguard.toml`（仓库自带开发默认；root 实例跳过项目级查找）→ 用户级 `~/.config/resguard/config.toml`（或 `$XDG_CONFIG_HOME`）→ `/etc/resguard/config.toml` → 内置默认值；启动时 stderr 打印所用文件。完整示例见 README，`conf/resguard.example.toml` 为全字段注释模板。热重载通过 `SIGHUP` 或文件监听，非法配置保留旧值。
```

§6 第 134 行（写回段）句末追加：

```markdown
写回目标 = 启动时读到的那个文件（含项目级 `conf/resguard.toml`；开发期受版本控制的这份会被运行时修改写脏，属预期）。
```

- [ ] **Step 4: `docs/architecture.md`**——§5 单实例保护条目（192 行）之后插入：

```markdown
- **零配置直启与目录自建**（2026-12-17 增量）：配置按 `--config` → cwd 逐级向上的 `conf/resguard.toml`（root 实例跳过）→ 用户级 → 系统级 → 默认值发现，启动时 stderr 打印所用文件；`$XDG_RUNTIME_DIR` 已设置时 daemon 自动创建运行时目录末级（0700，失败拒绝启动；回退 `/run` 永不创建）。
```

- [ ] **Step 5: `crates/resguard/src/cli.rs`**——daemon 子命令的 doc comment（31 行）替换为：

```rust
        /// 配置文件路径。不给则从 cwd 逐级向上找 conf/resguard.toml，再找 ~/.config/resguard/config.toml、/etc/resguard/config.toml，都没有就用默认值
```

- [ ] **Step 6: `docs/README.md`**——导航表「内存开关与两视图实现计划」行（15 行）之后加两行：

```markdown
| [开发环境零配置直启规格增量](superpowers/specs/2026-12-17-dev-zero-config-design.md) | 配置发现加 cwd 逐级向上的项目级 `conf/resguard.toml`、相对 `store.path` 语义、运行时目录末级自建、仓库自带 `conf/` 两份模板、`scripts/dev.sh` | 文档先行，待复核放行（2026-12-17） |
| [开发环境零配置直启实现计划](superpowers/plans/2026-12-17-dev-zero-config.md) | 6 个任务：配置发现 → 启动打印 → 运行时目录 → 相对路径 → 仓库文件 → 文档同步，五步 TDD 每任务一提交 | 待复核放行（2026-12-17） |
```

「建议阅读顺序」加第 9 步，并把收尾句扩为「审阅本轮新增范围时，直接从第 8 步开始；审阅零配置直启时，直接从第 9 步开始」：

```markdown
9. [开发环境零配置直启规格增量](superpowers/specs/2026-12-17-dev-zero-config-design.md) 与 [实现计划](superpowers/plans/2026-12-17-dev-zero-config.md) —— 本轮新增范围（条目 9，2026-12-17 文档先行，待放行）。
```

- [ ] **Step 7: 文档检查**

Run: `python3 -I "$HOME/Library/Application Support/orca/chat-scratch/b4f6db964ad3a9006d2cc36ee2befd26/resguard-doc-work/scripts/check_links.py" docs && git diff --check && rg -n "/U[s]ers/|langkye/\.claude" docs/superpowers/specs/2026-12-17-dev-zero-config-design.md docs/superpowers/plans/2026-12-17-dev-zero-config.md docs/DEVELOPMENT.md README.md docs/architecture.md docs/README.md docs/superpowers/specs/2026-12-14-resguard-design.md`
Expected: 链接检查 0 坏链；diff 无空白错误；敏感扫描无命中。

- [ ] **Step 8: 提交**

```bash
git add docs/DEVELOPMENT.md README.md docs/superpowers/specs/2026-12-14-resguard-design.md docs/architecture.md crates/resguard/src/cli.rs docs/README.md
git commit -m "docs: 零配置直启同步（README/DEVELOPMENT/总览/架构/导航）"
```

（规格 `2026-12-17-dev-zero-config-design.md` 与本计划两份新文档在本轮文档先行轮已单独提交，不在本任务的 add 列表里。）

---

### Task 7: 收尾门

- [ ] `cargo fmt --check`（不干净就 `cargo fmt` 后把改动并入对应文件重跑测试）
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`（0 警告）
- [ ] `cargo test --workspace`（全绿；Task 1–5 的提交各自绿过，这里防交叉影响）
- [ ] `cargo llvm-cov --workspace --fail-under-lines 80`（行覆盖 ≥80%，此前 ~96%）
- [ ] `cargo zigbuild --workspace --tests --target aarch64-unknown-linux-musl && cargo zigbuild --workspace --tests --target x86_64-unknown-linux-musl`（两个 musl 目标连测试交叉编译）
- [ ] `cargo metadata --format-version 1 --locked >/dev/null && echo lock-ok`（本批无依赖变更，例行确认锁文件同步）
- [ ] 手工冒烟（不产新提交）：后台跑 `cargo run -p resguard -- daemon`，核对 stderr 出现 `resguard: 使用配置文件 …/conf/resguard.toml`、`var/run/resguard.sock` 出现、`curl --silent http://127.0.0.1:7789/api/status` 返回 JSON；再从 `crates/resguard` 子目录跑一次同样核对；SIGTERM 停掉后 `git status --short` 干净（产物全被忽略）
- [ ] `node --test "web/test/*.test.mjs"` 与 `bash scripts/build-static.test.sh` 本批不涉及（web 与 dist 未动），不跑

全部通过后推送：`git push -u origin macmini/dev-zero-config`，停轮报告（含各任务提交哈希、冒烟结果、裁定落实情况），等用户复核放行合并 main。

## 自检清单（写计划时已核）

- 规格 §2 ↔ Task 1/2；§3 ↔ Task 5；§4 ↔ Task 3/5（.cargo）/Task 6（文档）；§5 ↔ Task 4；§6 ↔ Task 5；§7 ↔ Task 6；§8 ↔ 各任务测试与 Task 7。
- 类型一致：`Env.cwd: Option<PathBuf>`；`ensure_runtime_dir(&Path, bool) -> Result<(), String>`；`resolve_store_path(&str, Option<&Path>, Option<&OsStr>) -> Result<PathBuf, StartError>`；测试与实现引用同名。
- `lock.rs` 的 `a_missing_lock_directory_is_reported_not_created` 不动（创建在 launch 层）；`support::spawn` 不动。
- `Env` 字段新增只影响 `env_in` 助手一处（其余用例都是结构体更新语法）。
