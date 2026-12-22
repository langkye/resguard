use std::path::Path;
use std::process::Command;

fn run(args: &[&str], runtime_dir: Option<&Path>) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_resguard"));
    command.args(args);
    if let Some(dir) = runtime_dir {
        command.env("XDG_RUNTIME_DIR", dir);
    }
    let out = command.output().expect("启动 resguard");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// 集成测试里管道输出稳定在固定宽度（与非 TTY 约定一致），断言每行不超过它。
const WRAPPED_WIDTH: usize = 100;

fn display_width(text: &str) -> usize {
    use unicode_width::UnicodeWidthStr;
    text.width()
}

#[test]
fn version_flags_print_the_version_line_and_exit_zero() {
    for flag in ["-v", "--version"] {
        let (code, stdout, stderr) = run(&[flag], None);
        assert_eq!(code, 0, "{flag}：{stderr}");
        assert_eq!(
            stdout.trim(),
            format!("resguard version: {}", env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
    }
}

/// 回退目录 `/run/resguard.sock` 上有实例在跑时，拿它做不了「连不上」的用例（TUI 测试同款守卫）。
#[cfg(unix)]
fn fallback_socket_is_free() -> bool {
    std::os::unix::net::UnixStream::connect("/run/resguard.sock").is_err()
}

/// Windows 没有这条回退 socket：CI 上也不会有系统级实例在跑，守卫恒过。
#[cfg(windows)]
fn fallback_socket_is_free() -> bool {
    true
}

#[test]
fn full_info_prints_and_exits_zero_without_a_daemon() {
    if !fallback_socket_is_free() {
        eprintln!("跳过：/run/resguard.sock 上有实例在运行");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (code, stdout, stderr) = run(&["-V"], Some(dir.path()));
    assert_eq!(code, 0, "守护进程不在也要退出 0：{stderr}");
    assert!(
        stdout.starts_with(&format!("resguard version: {}", env!("CARGO_PKG_VERSION"))),
        "{stdout}"
    );
    for fragment in [
        "版本与构建",
        "主机",
        "实例（守护进程）",
        "状态: 未运行",
        "尝试过",
    ] {
        assert!(stdout.contains(fragment), "缺「{fragment}」：\n{stdout}");
    }
}

#[test]
fn giving_both_v_and_v_is_a_usage_error() {
    let (code, stdout, stderr) = run(&["-v", "-V"], None);
    assert_eq!(code, 2, "用法错误退出码 2");
    assert!(stdout.is_empty(), "错误走 stderr：{stdout}");
    assert!(!stderr.is_empty());
}

#[test]
fn no_args_prints_help_to_stderr_and_exits_two() {
    let (code, stdout, stderr) = run(&[], None);
    assert_eq!(code, 2, "与现状一致：退出码 2");
    assert!(stdout.is_empty(), "帮助走 stderr：{stdout}");
    assert!(stderr.contains("ResGuard："), "首行是产品名介绍：{stderr}");
    assert!(
        stderr.contains("Usage: resguard <COMMAND> [OPTIONS]"),
        "{stderr}"
    );
    assert!(stderr.contains("Commands:"), "{stderr}");
}

/// 顶层帮助的形态：产品名首行、用法行、命令与内嵌参数、全局旗标，全部无英文残留。
fn top_help(flag: &str) -> String {
    let (code, stdout, stderr) = run(&[flag], None);
    assert_eq!(code, 0, "{flag} 退出 0：{stderr}");
    assert!(stderr.is_empty(), "{flag} 帮助走 stdout：{stderr}");
    stdout
}

#[test]
fn top_help_opens_with_the_product_line_and_usage() {
    for flag in ["-h", "--help"] {
        let stdout = top_help(flag);
        assert!(
            stdout.starts_with("ResGuard："),
            "{flag} 首行是产品名介绍：\n{stdout}"
        );
        let first_line = stdout.lines().next().unwrap();
        assert!(
            first_line.contains("守一线"),
            "{flag} 首行与「hold the line」同一母题：\n{stdout}"
        );
        assert!(
            stdout.contains("Usage: resguard <COMMAND> [OPTIONS]"),
            "{flag} 用法行形态：\n{stdout}"
        );
    }
}

#[test]
fn top_help_lists_every_command_with_its_arguments() {
    let stdout = top_help("-h");
    // 每个命令一行，参数缩进列在该命令之下（文案来自 clap 定义，与 cli.rs 对拍）
    for (command, about) in [
        ("daemon", "守护进程，前台运行（常驻交给 systemd）"),
        ("tui", "终端面板：趋势图、各核负载、事件，可启停与调目标"),
        ("status", "一次性查询状态，适合脚本"),
        ("http", "开关 HTTP 服务"),
        ("schedule", "开关配置文件中的运行计划（停用后恢复基础维持）"),
        ("memory", "开关内存维持或改内存目标"),
        ("cleanup", "手动清理历史数据"),
        ("config", "查看当前生效的配置文件（路径与来源级别）"),
        ("help", "打印本帮助或指定子命令的帮助（与 -h/--help 等价）"),
    ] {
        assert!(
            stdout.contains(about),
            "{command} 的 about 要出现：\n{stdout}"
        );
    }
    for arg_line in [
        "--config <PATH>",
        "--json",
        // cleanup 的长旗标以 clap 定义为准（--older-than），不因帮助改版改名
        "--older-than <DAYS>",
        "--edit",
        "on | off | target <PERCENT>",
    ] {
        assert!(
            stdout.contains(arg_line),
            "参数行「{arg_line}」缺失：\n{stdout}"
        );
    }
    // 位置参数取值行出现两次：http 与 schedule 各一行
    assert_eq!(
        stdout
            .lines()
            .filter(|line| line.trim() == "on | off")
            .count(),
        2,
        "http 与 schedule 各有一行「on | off」：\n{stdout}"
    );
}

#[test]
fn top_help_lists_the_three_global_flags_in_order() {
    let stdout = top_help("--help");
    assert!(
        stdout.contains("Options（全局，可写在子命令之前或之后）:"),
        "全局旗标分段标题：\n{stdout}"
    );
    let help_at = stdout.find("-h, --help").expect("有 -h");
    let version_at = stdout.find("-v, --version").expect("有 -v");
    let info_at = stdout.find("-V, --info").expect("有 -V");
    assert!(help_at < version_at, "顺序 -h、-v、-V：\n{stdout}");
    assert!(version_at < info_at, "顺序 -h、-v、-V：\n{stdout}");
}

#[test]
fn top_help_has_no_english_leftovers() {
    let stdout = top_help("-h");
    for leftover in ["Print help", "Print this message"] {
        assert!(
            !stdout.contains(leftover),
            "英文残留「{leftover}」：\n{stdout}"
        );
    }
    assert!(
        !stdout.contains("worker"),
        "内部子命令不在帮助里：\n{stdout}"
    );
}

#[test]
fn top_help_wraps_within_the_piped_width() {
    for flag in ["-h", "--help"] {
        let stdout = top_help(flag);
        for line in stdout.lines() {
            assert!(
                display_width(line) <= WRAPPED_WIDTH,
                "行宽超限（{} 列）：{line}",
                display_width(line)
            );
        }
    }
}

#[test]
fn subcommand_help_stays_native_on_stdout() {
    let (code, stdout, stderr) = run(&["daemon", "-h"], None);
    assert_eq!(code, 0, "子命令帮助退出 0：{stderr}");
    assert!(stderr.is_empty(), "子命令帮助走 stdout：{stderr}");
    // 用法行里的程序名带平台后缀（unix：resguard；Windows：resguard.exe）
    #[cfg(unix)]
    let usage_head = "Usage: resguard daemon";
    #[cfg(windows)]
    let usage_head = "Usage: resguard.exe daemon";
    assert!(stdout.contains(usage_head), "clap 原生用法行：\n{stdout}");
    assert!(stdout.contains("--config <PATH>"), "{stdout}");
    assert!(!stdout.contains("Print help"), "英文残留清零：\n{stdout}");
    // 嵌套子命令的帮助同样自洽，且没有 help 伪子命令
    let (code, stdout, stderr) = run(&["memory", "-h"], None);
    assert_eq!(code, 0, "memory 帮助退出 0：{stderr}");
    assert!(stderr.is_empty(), "memory 帮助走 stdout：{stderr}");
    assert!(!stdout.contains("Print this message"), "{stdout}");
    for nested in ["on", "off", "target"] {
        assert!(
            stdout.contains(nested),
            "memory 的子命令 {nested}：{stdout}"
        );
    }
}

#[test]
fn usage_errors_still_go_to_stderr_with_exit_two() {
    let (code, stdout, stderr) = run(&["http", "maybe"], None);
    assert_eq!(code, 2, "用法错误退出码 2");
    assert!(stdout.is_empty(), "错误走 stderr：{stdout}");
    assert!(!stderr.is_empty());
}

#[test]
fn global_flags_work_after_the_subcommand() {
    let (code, stdout, stderr) = run(&["status", "-v"], None);
    assert_eq!(code, 0, "status -v 全局生效：{stderr}");
    assert_eq!(
        stdout.trim(),
        format!("resguard version: {}", env!("CARGO_PKG_VERSION")),
        "{stdout}"
    );
    for args in [vec!["daemon", "--version"], vec!["status", "-v", "--json"]] {
        let (code, stdout, stderr) = run(&args, None);
        assert_eq!(code, 0, "{}：{stderr}", args.join(" "));
        assert!(
            stdout.contains("resguard version:"),
            "{}：{stdout}",
            args.join(" ")
        );
    }
    if fallback_socket_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let (code, stdout, stderr) = run(&["tui", "-V"], Some(dir.path()));
        assert_eq!(code, 0, "tui -V 全局生效：{stderr}");
        assert!(stdout.contains("版本与构建"), "{stdout}");
    }
}

#[test]
fn both_global_flags_after_the_subcommand_conflict() {
    let (code, stdout, stderr) = run(&["status", "-v", "-V"], None);
    assert_eq!(code, 2, "同给仍是用法错误");
    assert!(stdout.is_empty(), "错误走 stderr：{stdout}");
    assert!(!stderr.is_empty(), "有错误信息：{stderr}");
}

/// `resguard help` 是 `-h` 的别名：同一条渲染路径，输出逐字相同。
#[test]
fn help_command_prints_the_same_text_as_the_help_flag() {
    let (code_flag, stdout_flag, _) = run(&["-h"], None);
    assert_eq!(code_flag, 0);
    let (code_help, stdout_help, stderr_help) = run(&["help"], None);
    assert_eq!(code_help, 0, "help 是合法命令：{stderr_help}");
    assert!(stderr_help.is_empty(), "帮助走 stdout：{stderr_help}");
    assert_eq!(
        stdout_flag, stdout_help,
        "resguard help 与 resguard -h 逐字一致"
    );
}

#[test]
fn help_command_prints_subcommand_help() {
    let (code, stdout, stderr) = run(&["help", "status"], None);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("一次性查询状态，适合脚本"), "{stdout}");
    assert!(stdout.contains("--json"), "{stdout}");
    assert!(!stdout.contains("ResGuard："), "不是顶层帮助：{stdout}");
    // 多级子命令
    let (code, stdout, stderr) = run(&["help", "memory", "target"], None);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("PERCENT"), "{stdout}");
    // 未知子命令：用法错误
    let (code, stdout, stderr) = run(&["help", "nosuch"], None);
    assert_eq!(code, 2, "未知子命令退出 2");
    assert!(stdout.is_empty(), "错误走 stderr：{stdout}");
    assert!(!stderr.is_empty());
}

#[test]
fn help_lists_the_daemon_and_hides_internal_switches() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .arg("--help")
        .output()
        .expect("启动 resguard");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("daemon"), "{text}");
    assert!(!text.contains("worker"), "内部子命令不在帮助里：{text}");
    assert!(
        !text.contains("--daemon"),
        "L5：守护进程是子命令，没有 --daemon 开关：{text}"
    );
}

#[test]
fn help_lists_the_client_commands() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .arg("--help")
        .output()
        .expect("启动 resguard");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    for name in ["daemon", "status", "http", "cleanup", "tui"] {
        assert!(text.contains(name), "{name} 应该出现在帮助里：{text}");
    }
}

/// 全局旗标会随 clap 传播出现在子命令帮助里：这是「真全局」的自然结果。
#[test]
fn subcommand_help_mentions_the_global_flags() {
    let (_, tui_help, _) = run(&["tui", "--help"], None);
    assert!(
        tui_help.contains("-v, --version"),
        "全局旗标可见：{tui_help}"
    );
    assert!(tui_help.contains("-V, --info"), "全局旗标可见：{tui_help}");
    assert!(!tui_help.contains("Print help"), "{tui_help}");
}
