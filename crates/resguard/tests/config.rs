//! `resguard config [--edit]` 的集成用例：对着真的守护进程（或只会 404 的假老版守护进程）跑真命令。
//! HOME、cwd、运行时目录全部指进临时目录，不碰机器上真实的 `~/.config`、`/etc` 与正在跑的实例。
//! 假守护进程与编辑器脚本走 Unix socket 与 POSIX 权限位：unix 专属，Windows 作业不跑。
#![cfg(unix)]

mod support;

use std::io::{BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;

use resguard_api::http1;
use support::{Daemon, QUIET};

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// 回退目录上真有实例在跑时，拿它做不了「守护进程不在」的用例（tests/commands.rs 同款守卫）。
fn fallback_socket_is_free() -> bool {
    std::os::unix::net::UnixStream::connect("/run/resguard.sock").is_err()
}

/// 跑一次真的 `resguard` 命令：运行时目录、HOME、cwd 全由参数指定，`$XDG_CONFIG_HOME` 清空，
/// 不受测试进程自己的环境影响；VISUAL/EDITOR 默认清空（要测编辑器时另给）。
fn run(args: &[&str], runtime_dir: &Path, home: &Path, cwd: &Path, visual: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_resguard"));
    command
        .args(args)
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env("HOME", home)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("VISUAL")
        .env_remove("EDITOR")
        .current_dir(cwd);
    if let Some(visual) = visual {
        command.env("VISUAL", visual);
    }
    command.output().expect("启动 resguard")
}

/// 在伪终端里跑一次 `resguard`（`config --edit` 需要真的 TTY）。
/// BSD script（macOS）：`script -q /dev/null 命令 参数…`；util-linux script（CI 的 ubuntu）：
/// `script -qec "命令 参数…" /dev/null`，`-e` 沿用子进程退出码。两者都把子进程接到 pty 上。
fn run_with_pty(
    args: &[&str],
    runtime_dir: &Path,
    home: &Path,
    cwd: &Path,
    visual: &str,
) -> Output {
    let bin = env!("CARGO_BIN_EXE_resguard");
    let mut command = Command::new("script");
    if cfg!(target_os = "macos") {
        command.arg("-q").arg("/dev/null").arg(bin).args(args);
    } else {
        command
            .args(["-q", "-e", "-c", &format!("{} {}", bin, args.join(" "))])
            .arg("/dev/null");
    }
    command
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env("HOME", home)
        .env_remove("XDG_CONFIG_HOME")
        .env("VISUAL", visual)
        .current_dir(cwd)
        .output()
        .expect("script 里跑 resguard")
}

/// 假编辑器脚本：把收到的参数写进 `records`，退出码 0。测试里一律用它，不起真的 vi。
fn fake_editor(dir: &Path, records: &Path) -> PathBuf {
    let script = dir.join("editor.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" > '{}'\n",
            records.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();
    script
}

/// 只会 404 `GET /api/info` 的假老版守护进程（运行时信息接口是后来才有的）。
struct OldDaemon {
    dir: tempfile::TempDir,
}

impl OldDaemon {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(dir.path().join("resguard.sock")).unwrap();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut writer = match stream.try_clone() {
                    Ok(clone) => clone,
                    Err(_) => continue,
                };
                let mut reader = BufReader::new(stream);
                let body = r#"{"code":"not_found","message":"没有这个路径","field":""}"#;
                // 探测连接（connect_any）上没有请求：读不出请求就等下一条连接
                if http1::read_request(&mut reader).is_ok() {
                    let _ = writer.write_all(
                        format!(
                            "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                }
            }
        });
        Self { dir }
    }

    /// 客户端要连的运行时目录。
    fn runtime_dir(&self) -> &Path {
        self.dir.path()
    }
}

/// 造一个带 `conf/resguard.toml` 模板的假仓库（`text` 为 `None` 时连模板也没有）。
fn fake_repo(text: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    if let Some(text) = text {
        std::fs::create_dir_all(dir.path().join("conf")).unwrap();
        std::fs::write(dir.path().join("conf/resguard.toml"), text).unwrap();
    }
    dir
}

#[test]
fn config_reports_the_file_of_the_running_daemon_from_any_directory() {
    let daemon = Daemon::start(QUIET);
    let home = tempfile::tempdir().unwrap();
    // cwd 放一份项目级模板做「陷阱」：答案必须是守护进程报告的那个文件，不是本机按目录猜的
    let cwd = fake_repo(Some("[control]\ntarget_cpu = 11\n"));
    let out = run(&["config"], &daemon.root, home.path(), cwd.path(), None);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains(&format!(
            "配置文件: {}（--config 指定）",
            daemon.config_path.display()
        )),
        "{}",
        text
    );
    assert!(text.contains("信息来自运行中的守护进程"), "{}", text);
    // 只读：不复制副本、不碰模板
    assert!(
        !cwd.path().join("conf/resguard.runtime.toml").exists(),
        "config 不产生任何文件"
    );
}

#[test]
fn without_a_daemon_config_resolves_locally_without_creating_a_copy() {
    if !fallback_socket_is_free() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    let runtime = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let repo = fake_repo(Some("[control]\ntarget_cpu = 30\n"));
    let out = run(&["config"], runtime.path(), home.path(), repo.path(), None);
    assert!(out.status.success(), "{}", stderr(&out));
    // macOS 上 tempdir 的 /var 前缀是 /private/var 的符号链接；二进制里 current_dir() 给的是
    // 解析后的路径，测试侧对齐到同一种写法再比
    let cwd = repo.path().canonicalize().unwrap();
    let text = stdout(&out);
    assert!(
        text.contains(&format!(
            "配置文件: {}（项目级）",
            cwd.join("conf/resguard.toml").display()
        )),
        "{}",
        text
    );
    assert!(
        text.contains(&format!(
            "还没有运行时副本，守护进程启动时会复制出 {}",
            cwd.join("conf/resguard.runtime.toml").display()
        )),
        "{}",
        text
    );
    assert!(
        text.contains("未连上守护进程，以上按本机查找顺序解析"),
        "{}",
        text
    );
    assert!(
        !repo.path().join("conf/resguard.runtime.toml").exists(),
        "只读解析不产生副本"
    );
}

#[test]
fn without_a_daemon_and_without_any_config_it_says_builtin_defaults() {
    if !fallback_socket_is_free() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    let runtime = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let cwd = fake_repo(None);
    let out = run(&["config"], runtime.path(), home.path(), cwd.path(), None);
    assert_eq!(out.status.code(), Some(1));
    let text = stdout(&out);
    let error = stderr(&out);
    assert!(text.is_empty(), "失败走 stderr：{text}");
    assert!(
        error.contains("未找到配置文件，当前使用内置默认值")
            && error.contains("conf/resguard.toml")
            && error.contains("~/.config/resguard/config.toml"),
        "{}",
        error
    );
}

#[test]
fn a_broken_local_config_is_reported_without_falling_through() {
    if !fallback_socket_is_free() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    let runtime = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    // 用户级放一份合法的做「陷阱」：前面的文件坏了也不许退到它
    std::fs::create_dir_all(home.path().join(".config/resguard")).unwrap();
    std::fs::write(
        home.path().join(".config/resguard/config.toml"),
        "[control]\ntarget_cpu = 20\n",
    )
    .unwrap();
    let cwd = fake_repo(Some("[control]\ntarget_cpu = 150\n"));
    let out = run(&["config"], runtime.path(), home.path(), cwd.path(), None);
    assert_eq!(out.status.code(), Some(1));
    let error = stderr(&out);
    assert!(
        error.contains("配置文件")
            && error.contains("不可用")
            && error.contains("control.target_cpu"),
        "{}",
        error
    );
}

#[test]
fn an_old_daemon_is_noted_and_the_answer_falls_back_to_local_lookup() {
    let old = OldDaemon::start();
    let home = tempfile::tempdir().unwrap();
    let cwd = fake_repo(Some("[control]\ntarget_cpu = 30\n"));
    let out = run(
        &["config"],
        old.runtime_dir(),
        home.path(),
        cwd.path(),
        None,
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains("守护进程版本过旧（不支持运行时信息接口），无法确认它实际在用的文件"),
        "{}",
        text
    );
    assert!(text.contains("（项目级）"), "{}", text);
    assert!(
        !cwd.path().join("conf/resguard.runtime.toml").exists(),
        "不产生副本"
    );
}

#[test]
fn config_edit_refuses_without_a_tty() {
    let daemon = Daemon::start(QUIET);
    let home = tempfile::tempdir().unwrap();
    let cwd = fake_repo(None);
    let records_dir = tempfile::tempdir().unwrap();
    let marker = records_dir.path().join("records");
    let editor = fake_editor(records_dir.path(), &marker);
    let out = run(
        &["config", "--edit"],
        &daemon.root,
        home.path(),
        cwd.path(),
        Some(editor.to_string_lossy().as_ref()),
    );
    assert_eq!(out.status.code(), Some(1));
    let error = stderr(&out);
    assert!(error.contains("config --edit 需要终端（TTY）"), "{}", error);
    assert!(!marker.exists(), "不启动编辑器");
    assert!(
        std::fs::read_to_string(&daemon.config_path)
            .unwrap()
            .starts_with("[store]"),
        "配置文件原样"
    );
}

#[test]
fn config_edit_opens_the_daemons_file_under_a_tty() {
    let daemon = Daemon::start(QUIET);
    let home = tempfile::tempdir().unwrap();
    let cwd = fake_repo(None);
    let records_dir = tempfile::tempdir().unwrap();
    let marker = records_dir.path().join("records");
    let editor = fake_editor(records_dir.path(), &marker);
    let out = run_with_pty(
        &["config", "--edit"],
        &daemon.root,
        home.path(),
        cwd.path(),
        editor.to_string_lossy().as_ref(),
    );
    assert!(out.status.success(), "stderr：{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains(&format!("配置合法: {}", daemon.config_path.display()))
            && text.contains("运行中的守护进程会自动重载"),
        "{}",
        text
    );
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap().trim(),
        daemon.config_path.to_string_lossy().as_ref(),
        "编辑器拿到的是守护进程报告的那个文件"
    );
}
