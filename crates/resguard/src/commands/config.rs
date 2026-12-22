//! `resguard config [--edit]`（README「命令」与「配置」两节）：打印当前生效的配置文件路径与来源级别；
//! `--edit` 用编辑器打开守护进程实际读写的那个文件，编辑器退出后就地校验。
//!
//! 路径与来源级别以运行中的守护进程报告为准（`GET /api/info`）：带 `--config` 起的守护进程、
//! 或从别的工作目录操作时，本机按目录猜会猜错文件。守护进程不在、或版本过旧没有这个接口时，
//! 按同一套查找顺序在本机只读解析（`config_file::locate`，不产生任何文件）。判定与文案是纯函数，
//! `show_answer`/`edit_answer` 只做连接与起编辑器这类 IO，测试在下面。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use resguard_api::info::InstanceInfo;
use resguard_core::config::{self, ConfigError};

use crate::client::{Client, ClientError};
use crate::daemon::config_file::{self, Env, Located, Source, Unusable};

/// 一处都没有配置文件时的提示：哪里可以放一份。
const WHERE_TO_PUT: &str = "可把配置文件放在：当前目录起的 conf/resguard.toml（项目级），或 ~/.config/resguard/config.toml（用户级）";
/// 没找到配置文件时的一句。
const NOTHING_FOUND: &str = "未找到配置文件，当前使用内置默认值";

/// 命令的答案：正文 + 退出码。`show_answer`/`edit_answer` 产出它，`print_answer` 落地：
/// 成功（退出码 0）打到 stdout，失败的打到 stderr（带 resguard: 前缀），退出码随答案。
#[derive(Debug, PartialEq)]
struct Answer {
    text: String,
    code: u8,
}

impl Answer {
    fn ok(text: String) -> Self {
        Self { text, code: 0 }
    }

    fn failure(text: String) -> Self {
        Self { text, code: 1 }
    }
}

/// `resguard config [--edit]`。
pub fn config(edit: bool, xdg_runtime_dir: Option<&OsStr>, is_tty: bool) -> ExitCode {
    let mut env = Env::from_env();
    if config_file::is_root() {
        // 与守护进程同一套保守（launch::daemon）：root 不做项目级查找
        env.cwd = None;
    }
    let answer = if edit {
        let editor = editor_command(
            std::env::var_os("VISUAL").as_deref(),
            std::env::var_os("EDITOR").as_deref(),
        );
        edit_answer(xdg_runtime_dir, is_tty, &env, &editor)
    } else {
        show_answer(xdg_runtime_dir, &env)
    };
    print_answer(answer)
}

/// 答案怎么落地：成功的正文打到 stdout，退出码 0；失败的打到 stderr（resguard: 前缀），退出码随答案。
fn print_answer(answer: Answer) -> ExitCode {
    if answer.code == 0 {
        println!("{}", answer.text);
    } else {
        eprintln!("resguard: {}", answer.text);
    }
    ExitCode::from(answer.code)
}

/// `resguard config`（只读，不产生任何文件）：守护进程可达时用它的报告；否则本机只读解析。
fn show_answer(xdg_runtime_dir: Option<&OsStr>, env: &Env) -> Answer {
    match daemon_instance(xdg_runtime_dir) {
        Ok(instance) => daemon_answer(&instance),
        Err(error) => local_answer(&error, &config_file::locate(env)),
    }
}

/// 连守护进程、取实例段（③ 组）：路径、来源级别、PID 都在它上面。
fn daemon_instance(xdg_runtime_dir: Option<&OsStr>) -> Result<InstanceInfo, ClientError> {
    Client::connect(xdg_runtime_dir).and_then(|client| client.info().map(|info| info.instance))
}

/// 守护进程报告的答案：路径 + 来源级别，注明信息来自运行中的守护进程。
fn daemon_answer(instance: &InstanceInfo) -> Answer {
    match &instance.config_path {
        Some(path) => Answer::ok(format!(
            "配置文件: {path}（{}）\n信息来自运行中的守护进程（PID {}）",
            instance.config_source, instance.pid
        )),
        None => Answer::failure(format!(
            "运行中的守护进程没有使用配置文件（内置默认值）\n{WHERE_TO_PUT}"
        )),
    }
}

/// 本机解析的答案（守护进程那边没拿到信息，`why` 说明原因）。
fn local_answer(why: &ClientError, local: &Result<Located, Unusable>) -> Answer {
    match local {
        Ok(Located::File {
            path,
            level,
            runtime_copy_pending,
        }) => {
            let mut text = format!("配置文件: {}（{level}）", path.display());
            if let Some(copy) = runtime_copy_pending {
                text.push_str(&format!(
                    "\n还没有运行时副本，守护进程启动时会复制出 {}",
                    copy.display()
                ));
            }
            text.push_str(&format!("\n{}", why_local(why)));
            Answer::ok(text)
        }
        Ok(Located::Defaults) => Answer::failure(format!("{NOTHING_FOUND}\n{WHERE_TO_PUT}")),
        Err(unusable) => Answer::failure(unusable.to_string()),
    }
}

/// 为什么落到本机解析：一句话说清，不搬整个错误。
fn why_local(error: &ClientError) -> String {
    match error {
        ClientError::Connect(_) => "未连上守护进程，以上按本机查找顺序解析".to_owned(),
        ClientError::Api(body) if body.code == "not_found" => {
            "守护进程版本过旧（不支持运行时信息接口），无法确认它实际在用的文件，以上按本机查找顺序解析"
                .to_owned()
        }
        other => format!(
            "取不到守护进程的运行时信息（{other}），以上按本机查找顺序解析"
        ),
    }
}

/// `resguard config --edit`：编辑守护进程实际读写的那个文件。需要终端（TTY）。
fn edit_answer(
    xdg_runtime_dir: Option<&OsStr>,
    is_tty: bool,
    env: &Env,
    editor: &[OsString],
) -> Answer {
    if !is_tty {
        return Answer::failure("config --edit 需要终端（TTY），这里没有，不启动编辑器".to_owned());
    }
    let (path, daemon_live) = match edit_target(xdg_runtime_dir, env) {
        Ok(target) => target,
        Err(answer) => return answer,
    };
    run_editor(editor, &path, daemon_live)
}

/// 决定编辑哪个文件：守护进程报告的那个（`true`：它活着，保存后自动重载），或守护进程不在时
/// 本机解析的结果（`resolve`：只有模板的项目级会照启动语义先复制出运行时副本再编辑副本）。
fn edit_target(xdg_runtime_dir: Option<&OsStr>, env: &Env) -> Result<(PathBuf, bool), Answer> {
    match daemon_instance(xdg_runtime_dir) {
        Ok(instance) => match &instance.config_path {
            Some(path) => {
                let path = PathBuf::from(path);
                // 守护进程报告的文件没了：如实报告，不悄悄换成本机解析的结果
                if !path.is_file() {
                    return Err(Answer::failure(format!(
                        "守护进程报告的配置文件 {} 已不存在，无法编辑",
                        path.display()
                    )));
                }
                Ok((path, true))
            }
            None => Err(Answer::failure(format!(
                "运行中的守护进程没有使用配置文件（内置默认值）\n{WHERE_TO_PUT}"
            ))),
        },
        Err(_) => match config_file::resolve(None, env) {
            // 守护进程不在：照样可以编辑；项目级只有模板时 resolve 会照启动语义先复制出副本
            Ok(Source::File { path, .. }) => Ok((path, false)),
            Ok(Source::Defaults) => {
                Err(Answer::failure(format!("{NOTHING_FOUND}\n{WHERE_TO_PUT}")))
            }
            Err(unusable) => Err(Answer::failure(unusable.to_string())),
        },
    }
}

/// 起编辑器编辑 `path`。编辑器正常退出后就地把关；异常退出（非 0）不校验，退出码沿用编辑器的。
/// `daemon_live`：路径来自运行中的守护进程——校验通过时提示它会自动重载。
fn run_editor(editor: &[OsString], path: &Path, daemon_live: bool) -> Answer {
    let (program, args) = editor.split_first().expect("编辑器命令非空");
    match Command::new(program).args(args).arg(path).status() {
        // 起不来：报错退出，不写文件
        Err(error) => Answer::failure(format!(
            "起不来编辑器 {}：{error}（不写文件）",
            program.to_string_lossy()
        )),
        Ok(status) if !status.success() => Answer {
            text: format!("编辑器退出非 0（{}），配置未校验", editor_status(&status)),
            code: status.code().unwrap_or(1) as u8,
        },
        Ok(_) => validate_saved(path, daemon_live),
    }
}

/// 编辑器怎么退的：给人看的一句。
fn editor_status(status: &std::process::ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("退出码 {code}"),
        None => "被信号终止".to_owned(),
    }
}

/// 编辑器正常退出后的把关：读保存后的文件、按守护进程同一套解析校验。
/// 非法时文件保持用户保存后的样子，不回滚、不改写。
fn validate_saved(path: &Path, daemon_live: bool) -> Answer {
    let parsed = std::fs::read(path)
        .map_err(|error| ConfigError {
            field: String::new(),
            message: format!("读取配置失败：{error}"),
        })
        .and_then(|bytes| config::parse(&String::from_utf8_lossy(&bytes)));
    match parsed {
        Ok(_) => {
            let mut text = format!("配置合法: {}", path.display());
            if daemon_live {
                text.push_str("\n运行中的守护进程会自动重载");
            }
            Answer::ok(text)
        }
        Err(error) => Answer::failure(format!(
            "配置文件 {} 不合法：{error}（文件保持你保存后的样子）",
            path.display()
        )),
    }
}

/// 编辑器怎么起：`$VISUAL` → `$EDITOR` → `vi`。值按空白拆开，`code --wait` 这类带参数的写法也支持；
/// 设了但是空的按没设处理。
fn editor_command(visual: Option<&OsStr>, editor: Option<&OsStr>) -> Vec<OsString> {
    for value in [visual, editor].into_iter().flatten() {
        let words = value
            .to_string_lossy()
            .split_whitespace()
            .map(OsString::from)
            .collect::<Vec<_>>();
        if !words.is_empty() {
            return words;
        }
    }
    vec![OsString::from("vi")]
}

// 测试用假守护进程走 Unix socket 与 /bin/sh 脚本：unix 专属，Windows 作业不跑
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::thread;

    use resguard_api::http1;
    use resguard_api::info::RuntimeInfo;
    use resguard_api::proto::ErrorBody;

    const VALID: &str = "[control]\ntarget_cpu = 30\n";

    /// 回退目录上真有实例在跑时，拿它做不了「守护进程不在」的用例（tests/cli.rs 同款守卫）。
    fn fallback_socket_is_free() -> bool {
        UnixStream::connect("/run/resguard.sock").is_err()
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn words(parts: &[&str]) -> Vec<OsString> {
        parts.iter().map(|part| OsString::from(*part)).collect()
    }

    /// 测试环境：home 与系统级都指进 `root`，`cwd` 可选。不碰机器上真实的 `~/.config` 与 `/etc`。
    fn env_in(root: &Path, cwd: Option<PathBuf>) -> Env {
        Env {
            xdg_config_home: None,
            home: Some(root.join("home").into_os_string()),
            system_config: root.join("etc/resguard/config.toml"),
            cwd,
        }
    }

    /// 一份「守护进程可达」的实例段：报告 `config_path` 指向的文件。
    fn instance_with_config(path: &str) -> InstanceInfo {
        InstanceInfo {
            pid: 4242,
            config_path: Some(path.to_owned()),
            config_source: "--config 指定".to_owned(),
            ..Default::default()
        }
    }

    /// 只应答 `GET /api/info` 的假守护进程：`instance` 是应答里的实例段；`old` 为真回 404
    /// （旧版守护进程没有这个接口）。socket 与它所在目录随 `FakeDaemon` 一起清掉。
    struct FakeDaemon {
        dir: tempfile::TempDir,
    }

    impl FakeDaemon {
        fn start(instance: InstanceInfo, old: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let listener = UnixListener::bind(dir.path().join("resguard.sock")).unwrap();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut writer = match stream.try_clone() {
                        Ok(clone) => clone,
                        Err(_) => continue,
                    };
                    let mut reader = BufReader::new(stream);
                    let body = if old {
                        r#"{"code":"not_found","message":"没有这个路径","field":""}"#.to_owned()
                    } else {
                        serde_json::to_string(&RuntimeInfo {
                            instance: instance.clone(),
                            ..Default::default()
                        })
                        .unwrap()
                    };
                    let status = if old { "404 Not Found" } else { "200 OK" };
                    let respond = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    // 探测连接（connect_any）上没有请求：读不出请求就等下一条连接
                    if http1::read_request(&mut reader).is_ok() {
                        let _ = writer.write_all(respond.as_bytes());
                    }
                }
            });
            Self { dir }
        }

        /// 客户端要连的运行时目录。
        fn path(&self) -> &Path {
            self.dir.path()
        }
    }

    /// 假编辑器脚本：把收到的参数写进 `records`，按 `then` 处理文件（可空），退出码 `code`。
    /// 测试里一律用它，不起真的 vi。
    fn fake_editor(dir: &Path, records: &Path, then: &str, code: u8) -> Vec<OsString> {
        let script = dir.join(format!("editor-{code}"));
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$1\" > '{}'\n{then}\nexit {code}\n",
                records.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
        vec![script.into_os_string()]
    }

    /// 编辑器拿到过的文件参数（没起过编辑器时这个文件不存在）。
    fn opened(records: &Path) -> Option<String> {
        std::fs::read_to_string(records)
            .ok()
            .map(|text| text.trim_end().to_owned())
    }

    #[test]
    fn the_editor_comes_from_visual_then_editor_then_vi() {
        assert_eq!(
            editor_command(Some(OsStr::new("code --wait")), None),
            words(&["code", "--wait"]),
            "值按空白拆开，带参数的写法也支持"
        );
        assert_eq!(
            editor_command(Some(OsStr::new("vi")), Some(OsStr::new("nano"))),
            words(&["vi"]),
            "$VISUAL 优先"
        );
        assert_eq!(
            editor_command(None, Some(OsStr::new("nano"))),
            words(&["nano"])
        );
        // 设了但是空的（或纯空白）按没设处理
        assert_eq!(
            editor_command(Some(OsStr::new("")), Some(OsStr::new("nano"))),
            words(&["nano"])
        );
        assert_eq!(
            editor_command(Some(OsStr::new("  ")), Some(OsStr::new("nano"))),
            words(&["nano"])
        );
        // 都没有：vi
        assert_eq!(editor_command(None, None), words(&["vi"]));
    }

    #[test]
    fn a_live_daemons_answer_names_path_level_and_pid() {
        let answer = daemon_answer(&instance_with_config("/repo/conf/resguard.runtime.toml"));
        assert_eq!(answer.code, 0);
        assert_eq!(
            answer.text,
            "配置文件: /repo/conf/resguard.runtime.toml（--config 指定）\n信息来自运行中的守护进程（PID 4242）"
        );
    }

    #[test]
    fn a_live_daemon_on_builtin_defaults_has_no_file_to_show() {
        let mut instance = instance_with_config("/x");
        instance.config_path = None;
        instance.config_source = "内置默认值".to_owned();
        let answer = daemon_answer(&instance);
        assert_eq!(answer.code, 1);
        assert!(
            answer.text.contains("运行中的守护进程没有使用配置文件"),
            "{}",
            answer.text
        );
        assert!(answer.text.contains(WHERE_TO_PUT), "{}", answer.text);
    }

    #[test]
    fn the_local_answer_carries_the_level_the_pending_copy_note_and_the_reason() {
        let located = Ok(Located::File {
            path: PathBuf::from("/repo/conf/resguard.toml"),
            level: "项目级",
            runtime_copy_pending: Some(PathBuf::from("/repo/conf/resguard.runtime.toml")),
        });
        let cases = [
            (
                ClientError::Connect("连不上守护进程（尝试过 /x）。守护进程没在运行？".to_owned()),
                "未连上守护进程，以上按本机查找顺序解析",
            ),
            (
                ClientError::Api(ErrorBody {
                    code: "not_found".to_owned(),
                    message: "没有这个路径".to_owned(),
                    field: String::new(),
                }),
                "守护进程版本过旧（不支持运行时信息接口），无法确认它实际在用的文件，以上按本机查找顺序解析",
            ),
            (
                ClientError::Protocol("HTTP 500：炸了".to_owned()),
                "取不到守护进程的运行时信息（HTTP 500：炸了），以上按本机查找顺序解析",
            ),
        ];
        for (why, expected) in cases {
            let answer = local_answer(&why, &located);
            assert_eq!(answer.code, 0, "{}", why);
            assert!(
                answer
                    .text
                    .contains("配置文件: /repo/conf/resguard.toml（项目级）"),
                "{}",
                answer.text
            );
            assert!(
                answer.text.contains(
                    "还没有运行时副本，守护进程启动时会复制出 /repo/conf/resguard.runtime.toml"
                ),
                "{}",
                answer.text
            );
            assert!(answer.text.contains(expected), "{}", answer.text);
        }
    }

    #[test]
    fn the_local_answer_for_defaults_and_broken_files_fails_with_the_reason() {
        let connect = ClientError::Connect("连不上".to_owned());
        let answer = local_answer(&connect, &Ok(Located::Defaults));
        assert_eq!(answer.code, 1);
        assert!(
            answer.text.contains(NOTHING_FOUND) && answer.text.contains(WHERE_TO_PUT),
            "{}",
            answer.text
        );
        let broken = Err(Unusable {
            path: PathBuf::from("/repo/conf/resguard.toml"),
            error: ConfigError {
                field: "control.target_cpu".to_owned(),
                message: "必须在 1–99 之间".to_owned(),
            },
        });
        let answer = local_answer(&connect, &broken);
        assert_eq!(answer.code, 1);
        assert_eq!(
            answer.text,
            "配置文件 /repo/conf/resguard.toml 不可用：control.target_cpu: 必须在 1–99 之间"
        );
    }

    #[test]
    fn show_answers_from_a_live_daemon() {
        let daemon = FakeDaemon::start(instance_with_config("/repo/conf/actual.toml"), false);
        let env = env_in(Path::new("/nonexistent"), None);
        let answer = show_answer(Some(daemon.path().as_os_str()), &env);
        assert_eq!(answer.code, 0, "{}", answer.text);
        assert_eq!(
            answer.text,
            "配置文件: /repo/conf/actual.toml（--config 指定）\n信息来自运行中的守护进程（PID 4242）"
        );
    }

    #[test]
    fn show_notes_an_old_daemon_and_falls_back_to_local_lookup() {
        let daemon = FakeDaemon::start(InstanceInfo::default(), true);
        let root = tempfile::tempdir().unwrap();
        let template = root.path().join("workspace/conf/resguard.toml");
        write(&template, VALID);
        let env = env_in(root.path(), Some(root.path().join("workspace/src")));
        let answer = show_answer(Some(daemon.path().as_os_str()), &env);
        assert_eq!(answer.code, 0, "{}", answer.text);
        assert!(
            answer
                .text
                .contains("守护进程版本过旧（不支持运行时信息接口），无法确认它实际在用的文件"),
            "{}",
            answer.text
        );
        assert!(
            answer
                .text
                .contains(&format!("配置文件: {}（项目级）", template.display())),
            "{}",
            answer.text
        );
    }

    #[test]
    fn without_a_tty_edit_refuses_and_spawns_nothing() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("mine.toml");
        write(&file, VALID);
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, "", 0);
        let xdg = root.path().join("runtime");
        let answer = edit_answer(
            Some(xdg.as_os_str()),
            false,
            &env_in(root.path(), None),
            &editor,
        );
        assert_eq!(answer.code, 1);
        assert!(
            answer.text.contains("config --edit 需要终端（TTY）"),
            "{}",
            answer.text
        );
        assert_eq!(opened(&records), None, "没起编辑器");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), VALID, "文件原样");
    }

    #[test]
    fn a_live_daemons_file_opens_and_a_valid_save_hints_autoreload() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("conf/actual.toml");
        write(&file, VALID);
        let daemon = FakeDaemon::start(instance_with_config(&file.to_string_lossy()), false);
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, "", 0);
        let answer = edit_answer(
            Some(daemon.path().as_os_str()),
            true,
            &env_in(root.path(), None),
            &editor,
        );
        assert_eq!(answer.code, 0, "{}", answer.text);
        assert_eq!(
            answer.text,
            format!("配置合法: {}\n运行中的守护进程会自动重载", file.display())
        );
        // 编辑器拿到的是守护进程报告的那个文件
        assert_eq!(
            opened(&records).as_deref(),
            Some(file.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn an_invalid_save_reports_the_error_and_keeps_the_file() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("conf/actual.toml");
        write(&file, VALID);
        let daemon = FakeDaemon::start(instance_with_config(&file.to_string_lossy()), false);
        let records = root.path().join("records");
        let editor = fake_editor(
            root.path(),
            &records,
            r#"printf '[control]\ntarget_cpu = 150\n' > "$1""#,
            0,
        );
        let answer = edit_answer(
            Some(daemon.path().as_os_str()),
            true,
            &env_in(root.path(), None),
            &editor,
        );
        assert_eq!(answer.code, 1);
        assert!(
            answer
                .text
                .contains(&format!("配置文件 {} 不合法", file.display())),
            "{}",
            answer.text
        );
        assert!(
            answer.text.contains("control.target_cpu"),
            "{}",
            answer.text
        );
        assert!(
            answer.text.contains("文件保持你保存后的样子"),
            "{}",
            answer.text
        );
        // 文件保持编辑器保存后的样子，不回滚、不改写
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "[control]\ntarget_cpu = 150\n"
        );
    }

    #[test]
    fn an_aborting_editor_propagates_its_code_without_validating() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("conf/actual.toml");
        write(&file, VALID);
        let daemon = FakeDaemon::start(instance_with_config(&file.to_string_lossy()), false);
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, r#"printf '不是配置' > "$1""#, 3);
        let answer = edit_answer(
            Some(daemon.path().as_os_str()),
            true,
            &env_in(root.path(), None),
            &editor,
        );
        assert_eq!(answer.code, 3, "退出码沿用编辑器的");
        assert!(
            answer.text.contains("编辑器退出非 0（退出码 3）")
                && answer.text.contains("配置未校验"),
            "{}",
            answer.text
        );
        // 原样报告，不校验、不改写
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "不是配置");
    }

    #[test]
    fn an_editor_killed_by_a_signal_counts_as_a_failure() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("conf/actual.toml");
        write(&file, VALID);
        let daemon = FakeDaemon::start(instance_with_config(&file.to_string_lossy()), false);
        let records = root.path().join("records");
        // 编辑器把自己信号终止：没有退出码可沿用，按失败报
        let editor = fake_editor(root.path(), &records, "kill -TERM $$", 0);
        let answer = edit_answer(
            Some(daemon.path().as_os_str()),
            true,
            &env_in(root.path(), None),
            &editor,
        );
        assert_eq!(answer.code, 1, "没有退出码可沿用，按失败");
        assert!(
            answer.text.contains("编辑器退出非 0（被信号终止）"),
            "{}",
            answer.text
        );
    }

    #[test]
    fn an_editor_that_deletes_the_file_gets_a_read_error() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("conf/actual.toml");
        write(&file, VALID);
        let daemon = FakeDaemon::start(instance_with_config(&file.to_string_lossy()), false);
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, r#"rm "$1""#, 0);
        let answer = edit_answer(
            Some(daemon.path().as_os_str()),
            true,
            &env_in(root.path(), None),
            &editor,
        );
        assert_eq!(answer.code, 1);
        assert!(answer.text.contains("读取配置失败"), "{}", answer.text);
    }

    #[test]
    fn an_editor_that_cannot_start_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("conf/actual.toml");
        write(&file, VALID);
        let daemon = FakeDaemon::start(instance_with_config(&file.to_string_lossy()), false);
        let records = root.path().join("records");
        let editor = words(&["/definitely/not/a/real/editor"]);
        let answer = edit_answer(
            Some(daemon.path().as_os_str()),
            true,
            &env_in(root.path(), None),
            &editor,
        );
        assert_eq!(answer.code, 1);
        assert!(
            answer
                .text
                .contains("起不来编辑器 /definitely/not/a/real/editor"),
            "{}",
            answer.text
        );
        assert!(answer.text.contains("不写文件"), "{}", answer.text);
        assert_eq!(opened(&records), None, "没起过编辑器");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), VALID, "文件原样");
    }

    #[test]
    fn a_missing_daemon_file_is_reported_not_swapped_for_a_local_one() {
        let root = tempfile::tempdir().unwrap();
        // 本机这边有一份项目级模板做「陷阱」：报告的文件没了，也不能悄悄换成它
        let template = root.path().join("workspace/conf/resguard.toml");
        write(&template, VALID);
        let daemon = FakeDaemon::start(instance_with_config("/gone/conf.toml"), false);
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, "", 0);
        let answer = edit_answer(
            Some(daemon.path().as_os_str()),
            true,
            &env_in(root.path(), Some(root.path().join("workspace/src"))),
            &editor,
        );
        assert_eq!(answer.code, 1);
        assert!(
            answer
                .text
                .contains("守护进程报告的配置文件 /gone/conf.toml 已不存在"),
            "{}",
            answer.text
        );
        assert_eq!(opened(&records), None, "没起编辑器");
        assert!(
            !root
                .path()
                .join("workspace/conf/resguard.runtime.toml")
                .exists(),
            "不复制副本"
        );
        assert_eq!(
            std::fs::read_to_string(&template).unwrap(),
            VALID,
            "模板原样"
        );
    }

    #[test]
    fn a_daemon_on_builtin_defaults_has_nothing_to_edit() {
        let root = tempfile::tempdir().unwrap();
        let mut instance = instance_with_config("/x");
        instance.config_path = None;
        instance.config_source = "内置默认值".to_owned();
        let daemon = FakeDaemon::start(instance, false);
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, "", 0);
        let answer = edit_answer(
            Some(daemon.path().as_os_str()),
            true,
            &env_in(root.path(), None),
            &editor,
        );
        assert_eq!(answer.code, 1);
        assert!(
            answer
                .text
                .contains("运行中的守护进程没有使用配置文件（内置默认值）")
                && answer.text.contains(WHERE_TO_PUT),
            "{}",
            answer.text
        );
        assert_eq!(opened(&records), None, "没起编辑器");
    }

    #[test]
    fn without_a_daemon_a_user_level_config_is_edited() {
        if !fallback_socket_is_free() {
            eprintln!("跳过：/run/resguard.sock 上有实例在运行");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let env = env_in(root.path(), Some(root.path().join("elsewhere")));
        let user = root.path().join("home/.config/resguard/config.toml");
        write(&user, VALID);
        let xdg = root.path().join("runtime");
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, "", 0);
        let answer = edit_answer(Some(xdg.as_os_str()), true, &env, &editor);
        assert_eq!(answer.code, 0, "{}", answer.text);
        // 打开的是用户级那份；守护进程不在，不说「会自动重载」
        assert_eq!(
            opened(&records).as_deref(),
            Some(user.to_string_lossy().as_ref())
        );
        assert_eq!(answer.text, format!("配置合法: {}", user.display()));
        assert!(!answer.text.contains("自动重载"), "{}", answer.text);
    }

    #[test]
    fn without_a_daemon_a_template_only_project_copies_then_edits_the_copy() {
        if !fallback_socket_is_free() {
            eprintln!("跳过：/run/resguard.sock 上有实例在运行");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let template = root.path().join("workspace/conf/resguard.toml");
        write(&template, "[control]\ntarget_cpu = 30\n");
        let copy = root.path().join("workspace/conf/resguard.runtime.toml");
        let env = env_in(root.path(), Some(root.path().join("workspace/src")));
        let xdg = root.path().join("runtime");
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, "", 0);
        let answer = edit_answer(Some(xdg.as_os_str()), true, &env, &editor);
        assert_eq!(answer.code, 0, "{}", answer.text);
        // 先按守护进程同样的方式复制出副本，编辑器打开的是副本，模板不变
        assert!(copy.is_file(), "副本已复制出来");
        assert_eq!(
            opened(&records).as_deref(),
            Some(copy.to_string_lossy().as_ref())
        );
        assert_eq!(
            std::fs::read_to_string(&template).unwrap(),
            "[control]\ntarget_cpu = 30\n",
            "受管模板永不被写"
        );
        assert_eq!(answer.text, format!("配置合法: {}", copy.display()));
    }

    #[test]
    fn without_a_daemon_and_without_any_file_nothing_is_created() {
        if !fallback_socket_is_free() {
            eprintln!("跳过：/run/resguard.sock 上有实例在运行");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("cwd");
        std::fs::create_dir(&cwd).unwrap();
        let env = env_in(root.path(), Some(cwd.clone()));
        let xdg = root.path().join("runtime");
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, "", 0);
        let answer = edit_answer(Some(xdg.as_os_str()), true, &env, &editor);
        assert_eq!(answer.code, 1);
        assert!(
            answer.text.contains(NOTHING_FOUND) && answer.text.contains(WHERE_TO_PUT),
            "{}",
            answer.text
        );
        assert!(
            std::fs::read_dir(&cwd).unwrap().next().is_none(),
            "不新建任何文件"
        );
        assert_eq!(opened(&records), None, "没起编辑器");
    }

    #[test]
    fn without_a_daemon_a_broken_config_refuses_to_edit() {
        if !fallback_socket_is_free() {
            eprintln!("跳过：/run/resguard.sock 上有实例在运行");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let template = root.path().join("workspace/conf/resguard.toml");
        write(&template, "[control]\ntarget_cpu = 150\n");
        let user = root.path().join("home/.config/resguard/config.toml");
        write(&user, VALID);
        let env = env_in(root.path(), Some(root.path().join("workspace/src")));
        let xdg = root.path().join("runtime");
        let records = root.path().join("records");
        let editor = fake_editor(root.path(), &records, "", 0);
        let answer = edit_answer(Some(xdg.as_os_str()), true, &env, &editor);
        assert_eq!(answer.code, 1);
        // 报路径与具体错误，不往后找（与守护进程同样的保守），不起编辑器
        assert!(
            answer.text.contains("配置文件")
                && answer.text.contains("不可用")
                && answer.text.contains("control.target_cpu"),
            "{}",
            answer.text
        );
        assert_eq!(opened(&records), None, "没起编辑器");
        assert!(
            !root
                .path()
                .join("workspace/conf/resguard.runtime.toml")
                .exists(),
            "不合法的模板不产生副本"
        );
        assert_eq!(
            std::fs::read_to_string(&user).unwrap(),
            VALID,
            "没有退回用户级那份去编辑"
        );
    }
}
