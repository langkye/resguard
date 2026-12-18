//! 零配置直启（规格「开发环境零配置直启」与「运行时副本」）的集成用例：不传 `--config`、
//! 不手工建目录也能起，且启动信息说得出用了哪份配置。显式 `--config` 的用例与走项目级查找的用例互不影响。

mod support;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use resguard::client::Client;
use resguard_api::proto::{ControlPatch, Patch};
use support::{ensure_dead, spawn, RuntimeEnv, QUIET};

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

/// 每个用例各自写一份最小配置：store 落临时目录、HTTP 关、维持全关（QUIET）。
fn write_quiet_config_text(dir: &std::path::Path) -> String {
    format!(
        "[store]\npath = \"{}\"\n[api]\nhttp_enabled = false\n{}",
        support::toml_path(&dir.join("history.db")),
        QUIET
    )
}

// 只被上一条 unix 门控用例使用
#[cfg(unix)]
fn write_quiet_config(dir: &std::path::Path) -> std::path::PathBuf {
    let config = dir.join("config.toml");
    std::fs::write(&config, write_quiet_config_text(dir)).unwrap();
    config
}

// 末级运行时目录自建与 0700 权限是 unix 语义（Windows 的 RESGUARD_RUNTIME_BASE 是对象基名，无目录）
#[cfg(unix)]
#[test]
fn the_daemon_creates_the_last_level_of_the_runtime_dir_itself() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_quiet_config(dir.path());
    let run = dir.path().join("run"); // 故意不存在
    let stderr_path = dir.path().join("stderr.log");
    let mut child = spawn(
        &config,
        RuntimeEnv::for_dir(&run),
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
    let mut command = Command::new(env!("CARGO_BIN_EXE_resguard"));
    command.args(["daemon"]).current_dir(&deep);
    // 运行时隔离：unix 注入 XDG_RUNTIME_DIR（故意不存在，末级自建一并覆盖）；windows 注入独占对象基名
    #[cfg(unix)]
    command.env("XDG_RUNTIME_DIR", dir.path().join("run"));
    #[cfg(windows)]
    command.env(
        resguard::daemon::paths::RUNTIME_BASE_ENV,
        format!("resguard-test-{}-walkup", std::process::id()),
    );
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(&stderr_path).unwrap()))
        .spawn()
        .expect("拉起 resguard daemon");
    let text = wait_for_stderr(&stderr_path, "ResGuard 已启动", &mut child);
    // 命中的模板被复制成运行时副本，启动信息说用的是副本
    let copy = dir.path().join("conf/resguard.runtime.toml");
    assert!(copy.exists(), "首次启动应生成运行时副本");
    assert!(
        text.contains(copy.display().to_string().as_str()),
        "应改用运行时副本。stderr：\n{text}"
    );
    assert!(
        !text.contains("没有找到配置文件"),
        "不该落回默认值。stderr：\n{text}"
    );
    ensure_dead(&mut child);
}

/// 不传 `--config` 启动 → 模板被复制为副本、启动信息用副本；
/// 经 socket 改目标 → 写回落在副本，受管的模板一个字节不动。
#[test]
fn the_project_template_gets_a_runtime_copy_and_write_back_lands_in_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let conf_dir = dir.path().join("conf");
    std::fs::create_dir_all(&conf_dir).unwrap();
    let template = conf_dir.join("resguard.toml");
    let template_text = write_quiet_config_text(dir.path());
    std::fs::write(&template, &template_text).unwrap();
    let deep = dir.path().join("deep/sub");
    std::fs::create_dir_all(&deep).unwrap();
    let stderr_path = dir.path().join("stderr.log");
    let mut command = Command::new(env!("CARGO_BIN_EXE_resguard"));
    command.args(["daemon"]).current_dir(&deep);
    // 运行时隔离：按平台注入（unix 目录；windows 独占对象基名）
    #[cfg(unix)]
    command.env("XDG_RUNTIME_DIR", dir.path().join("run"));
    #[cfg(windows)]
    command.env(
        resguard::daemon::paths::RUNTIME_BASE_ENV,
        format!("resguard-test-{}-copy", std::process::id()),
    );
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(&stderr_path).unwrap()))
        .spawn()
        .expect("拉起 resguard daemon");
    let text = wait_for_stderr(&stderr_path, "ResGuard 已启动", &mut child);
    let copy = conf_dir.join("resguard.runtime.toml");
    assert!(copy.exists(), "首次启动应生成运行时副本");
    assert!(
        text.contains("复制出运行时副本"),
        "启动信息应说明副本的来历：{text}"
    );
    // Windows 上守护进程打印的路径继承配置查找时的相对字面量，分隔符可能混排：
    // 两侧都归一到正斜杠形态再比对（toml_path 的同一哲学；unix 上是恒等变换）
    let printed = text.replace('\\', "/");
    let expected = copy.display().to_string().replace('\\', "/");
    assert!(
        printed.contains(expected.as_str()),
        "「使用配置文件」打印的应是副本：{text}"
    );
    // 经通道改 CPU 目标：写回落在副本，受管的模板一个字节不动
    // unix：socket 文件；windows：本 SID 的命名管道（基名 → pipe_name）
    #[cfg(unix)]
    let channel = dir.path().join("run/resguard.sock");
    #[cfg(windows)]
    let channel = support::pipe_name(&format!("resguard-test-{}-copy", std::process::id()));
    let deadline = Instant::now() + Duration::from_secs(10);
    let client = loop {
        match Client::connect_any(std::slice::from_ref(&channel)) {
            Ok(client) => break client,
            Err(_) => {
                assert!(Instant::now() < deadline, "10 秒内 socket 没就绪");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    let view = client
        .control(&ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(45.0)),
        })
        .unwrap();
    assert_eq!(view.target_cpu, 45.0);
    let copy_text = std::fs::read_to_string(&copy).unwrap();
    assert!(
        copy_text.contains("target_cpu = 45"),
        "写回落在副本：{copy_text}"
    );
    assert_eq!(
        std::fs::read_to_string(&template).unwrap(),
        template_text,
        "受管的模板一个字节都没动"
    );
    ensure_dead(&mut child);
}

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
    #[cfg(unix)]
    let runtime_env = RuntimeEnv::for_dir(&dir.path().join("run")); // Task 3 之后末级自建，无需手工建
    #[cfg(windows)]
    let runtime_env = RuntimeEnv::unique();
    let mut child = spawn(
        &config,
        runtime_env,
        Stdio::from(std::fs::File::create(&stderr_path).unwrap()),
    );
    wait_for_stderr(&stderr_path, "ResGuard 已启动", &mut child);
    assert!(
        dir.path().join("data/history.db").exists(),
        "相对 store.path 应相对配置文件所在目录：conf/../data/history.db"
    );
    ensure_dead(&mut child);
}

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
    // 模板即 README「配置」一节的默认值：7788、~ 开头路径。维持开关按平台规则分支：
    // unix 全开着合法；Windows 第一步整体拒启（规格 §7/D2），关掉后其余默认值仍与文档一致
    #[cfg(unix)]
    let config = resguard_core::config::parse(&text).unwrap();
    #[cfg(windows)]
    let refused =
        resguard_core::config::parse(&text).expect_err("Windows 上模板默认维持开着必须拒启");
    #[cfg(windows)]
    assert_eq!(refused.field, "control.enabled", "{refused}");
    // 模板里恰好只有 [control]/[memory] 两个 `enabled = true` 行；关掉后即为本平台的合法配置
    #[cfg(windows)]
    let config =
        resguard_core::config::parse(&text.replace("enabled = true", "enabled = false")).unwrap();
    assert_eq!(config.api.http_listen, "127.0.0.1:7788");
    assert_eq!(config.store.path, "~/.local/share/resguard/history.db");
    #[cfg(unix)]
    assert!(
        config.control.enabled && config.memory.enabled,
        "模板全开着"
    );
    #[cfg(windows)]
    assert!(
        !config.control.enabled && !config.memory.enabled,
        "关掉后才合法"
    );
}
