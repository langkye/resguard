//! 命令行（README「命令」一节）：子命令在这里定义，`main.rs` 只负责分派。
//! 顶层帮助由 [`crate::help`] 从这里的 clap 元数据渲染；子命令自身的帮助
//! （`resguard <cmd> -h`）走 clap 原生渲染，只是内建 `--help` 的说明文字
//! 汉化（见 [`command`]）。

use std::path::PathBuf;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

use crate::daemon::worker_main::WorkerRole;

#[derive(Parser)]
#[command(
    name = "resguard",
    about = "ResGuard：任负载涨落，守一线不移",
    disable_help_flag = true,
    disable_help_subcommand = true
)]
pub struct Cli {
    /// 打印本帮助；写在子命令后则打印该子命令的帮助
    #[arg(short = 'h', long = "help")]
    pub help: bool,
    // nginx 约定：小写短打一行版本，大写打完整信息
    /// 打印版本号后退出
    #[arg(short = 'v', long = "version", global = true, conflicts_with = "info")]
    pub version: bool,
    /// 打印完整运行时信息后退出
    #[arg(short = 'V', long = "info", global = true, conflicts_with = "version")]
    pub info: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// `resguard http on|off` 的参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Switch {
    On,
    Off,
}

/// `resguard memory` 的动作：开关，或改目标。
#[derive(Clone, Copy, Debug, PartialEq, clap::Subcommand)]
pub enum MemoryAction {
    /// 开启内存维持
    On,
    /// 关闭内存维持
    Off,
    /// 改内存目标（占总内存的百分比；越界由守护进程按配置校验拒绝）
    Target {
        /// 目标百分比
        #[arg(value_name = "PERCENT")]
        percent: f32,
    },
}

#[derive(Subcommand)]
pub enum Command {
    /// 守护进程，前台运行（常驻交给 systemd）
    Daemon {
        /// 配置文件路径。不给则从 cwd 逐级向上找项目级配置：有 conf/resguard.runtime.toml（运行时副本）就用它，否则遇 conf/resguard.toml 先复制出副本再改用副本；再找 ~/.config/resguard/config.toml、/etc/resguard/config.toml，都没有就用默认值
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
    },
    /// 终端面板：趋势图、各核负载、事件，可启停与调目标
    Tui,
    /// 一次性查询状态，适合脚本
    Status {
        /// 以 JSON 输出
        #[arg(long)]
        json: bool,
    },
    /// 开关 HTTP 服务
    Http {
        #[arg(value_enum)]
        state: Switch,
    },
    /// 开关配置文件中的运行计划（停用后恢复基础维持）
    Schedule {
        #[arg(value_enum)]
        state: Switch,
    },
    /// 开关内存维持或改内存目标
    #[command(disable_help_subcommand = true)]
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },
    /// 手动清理历史数据
    Cleanup {
        /// 删除多少天之前的数据；不给则用配置里的保留期
        #[arg(long, value_name = "DAYS")]
        older_than: Option<u32>,
    },
    /// 查看当前生效的配置文件（路径与来源级别）
    Config {
        /// 用编辑器打开配置文件；保存后守护进程自动热重载，非法内容会被拒绝并保留旧值
        #[arg(long)]
        edit: bool,
    },
    /// 打印本帮助或指定子命令的帮助（与 -h/--help 等价）
    Help {
        /// 要查看帮助的子命令，可多级（如 memory target）；不给则打印顶层帮助
        #[arg(value_name = "COMMAND", trailing_var_arg = true)]
        command: Vec<String>,
    },
    /// 内部使用：守护进程把自己再拉起来一次，扮演 CPU worker 或内存 holder
    #[command(hide = true)]
    Worker {
        #[arg(long, value_enum)]
        role: WorkerRole,
        /// holder 的块尺寸（字节）
        #[arg(long)]
        block_size: Option<usize>,
        /// 父进程 pid（macOS 上子进程用它监听父进程退出）
        #[arg(long)]
        parent: Option<u32>,
    },
    /// 管理系统服务（仅 Windows 构建存在）：install / uninstall / start / stop
    #[cfg(windows)]
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
}

/// `resguard service` 的动作（规格 §5；仅 Windows 构建）。
#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, clap::Subcommand)]
pub enum ServiceAction {
    /// 装成自动启动的系统服务（以 LocalSystem 运行，即系统实例）
    Install {
        /// 配置文件路径；不给则用 %ProgramData%\resguard\config.toml
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
    },
    /// 卸载服务（标记删除；正在运行的实例停止后真正消失）
    Uninstall,
    /// 启动服务
    Start,
    /// 停止服务（最多等 10 秒）
    Stop,
    /// 内部使用：服务控制管理器调起的服务进程入口
    #[command(hide = true)]
    Run {
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
    },
}

/// 构建顶层 [`clap::Command`]：derive 定义之上补用法行，并把子命令内建
/// `--help` 的英文说明换成中文。渲染帮助与解析共用这一份元数据。
pub fn command() -> clap::Command {
    let cmd = Cli::command();
    // override_usage 只收值部分：clap 的错误信息会自己补「Usage: 」前缀
    let usage = crate::help::usage_body(&cmd);
    let mut cmd = cmd.override_usage(usage);
    // 先补子命令的 -h 再 build：参数索引（keymap）与默认填充都在 build 期生成
    restore_subcommand_help(&mut cmd);
    cmd.build();
    cmd
}

/// 解析命令行：与 [`Cli::parse`] 等价，但带 [`command`] 的用法行与汉化。
pub fn parse() -> Cli {
    let mut cmd = command();
    let matches = cmd
        .try_get_matches_from_mut(std::env::args_os())
        .unwrap_or_else(|error| error.exit());
    Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit())
}

/// 根命令的顶层帮助是自定义渲染，需要关掉 clap 内建 `-h`；但
/// `disable_help_flag` 会向所有子命令传播，把 `resguard <cmd> -h` 也一并关掉。
/// `build()` 之后给每个子命令补回一个内建等价的 `-h`（说明文字用中文），
/// 子命令帮助保持 clap 原生渲染。
fn restore_subcommand_help(cmd: &mut clap::Command) {
    const HELP_TEXT: &str = "打印帮助";
    for sub in cmd.get_subcommands_mut() {
        let placeholder = clap::Command::new("");
        let owned = std::mem::replace(sub, placeholder);
        *sub = owned.arg(
            clap::Arg::new("help")
                .short('h')
                .long("help")
                .action(clap::ArgAction::Help)
                // 注入发生在 build() 之后，不会再走 Arg::_build 的默认填充；
                // 帮助渲染要读 num_args，显式给足
                .num_args(0)
                .help(HELP_TEXT),
        );
        restore_subcommand_help(sub);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn schedule_accepts_only_on_or_off() {
        for state in ["on", "off"] {
            assert!(Cli::try_parse_from(["resguard", "schedule", state]).is_ok());
        }
        assert!(Cli::try_parse_from(["resguard", "schedule"]).is_err());
        assert!(Cli::try_parse_from(["resguard", "schedule", "edit"]).is_err());
    }

    /// `-v` / `-V` 在子命令之前：一出现就打印退出，后面的子命令不处理。
    /// 解析层只保证「收得下」；「不处理」由 main.rs 的分派顺序保证（先看标志再看子命令）。
    #[test]
    fn version_and_info_flags_parse_before_any_subcommand() {
        let version_cases: &[&[&str]] = &[
            &["resguard", "-v"],
            &["resguard", "--version"],
            &["resguard", "-v", "status"],
            &["resguard", "--version", "status"],
        ];
        for args in version_cases {
            let cli = Cli::try_parse_from(*args)
                .unwrap_or_else(|error| panic!("-v（{args:?}）应该解析成功：{error}"));
            assert!(cli.version, "{args:?}");
            assert!(!cli.info);
        }
        let info_cases: &[&[&str]] = &[
            &["resguard", "-V"],
            &["resguard", "--info"],
            &["resguard", "-V", "status"],
            &["resguard", "--info", "daemon"],
        ];
        for args in info_cases {
            let cli = Cli::try_parse_from(*args).unwrap();
            assert!(cli.info, "{args:?}");
            assert!(!cli.version);
        }
    }

    /// 全局旗标写在子命令之后也能收下（值随 `global` 传播回顶层）。
    #[test]
    fn version_and_info_flags_parse_after_the_subcommand() {
        let cli = Cli::try_parse_from(["resguard", "status", "-v"]).unwrap();
        assert!(cli.version);
        assert!(!cli.info);
        let cli = Cli::try_parse_from(["resguard", "daemon", "--info"]).unwrap();
        assert!(cli.info);
        assert!(!cli.version);
        // 同给仍是用法错误
        assert!(Cli::try_parse_from(["resguard", "status", "-v", "-V"]).is_err());
    }

    #[test]
    fn the_version_flag_stands_alone_without_a_subcommand() {
        // 验收红线：`resguard -V` 不能因为缺子命令报错
        let cli = Cli::try_parse_from(["resguard", "-V"]).unwrap();
        assert!(cli.info);
        assert!(cli.command.is_none());
        let cli = Cli::try_parse_from(["resguard", "-v"]).unwrap();
        assert!(cli.version);
        assert!(cli.command.is_none());
    }

    /// `-v` 与 `-V` 同时给是用法错误（非零退出码走 stderr）。`Cli` 没有 Debug，
    /// 用 match 取出错误，不用 `unwrap_err`。
    #[test]
    fn giving_both_v_and_v_is_a_usage_error() {
        let error = match Cli::try_parse_from(["resguard", "-v", "-V"]) {
            Ok(_) => panic!("-v 与 -V 同时给应该被拒绝"),
            Err(error) => error,
        };
        assert!(error.use_stderr(), "用法错误打到 stderr，退出码非 0");
        let error = match Cli::try_parse_from(["resguard", "--version", "--info"]) {
            Ok(_) => panic!("--version 与 --info 同时给应该被拒绝"),
            Err(error) => error,
        };
        assert!(error.use_stderr());
    }

    #[test]
    fn memory_subcommand_parses_on_off_and_target() {
        let cli = Cli::try_parse_from(["resguard", "memory", "on"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Memory {
                action: MemoryAction::On
            })
        ));
        let cli = Cli::try_parse_from(["resguard", "memory", "off"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Memory {
                action: MemoryAction::Off
            })
        ));
        let cli = Cli::try_parse_from(["resguard", "memory", "target", "45"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Memory {
                action: MemoryAction::Target { percent }
            }) if percent == 45.0
        ));
        // 缺参数：解析失败
        assert!(Cli::try_parse_from(["resguard", "memory", "target"]).is_err());
    }

    #[test]
    fn config_parses_with_and_without_edit() {
        let cli = Cli::try_parse_from(["resguard", "config"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Config { edit: false })));
        let cli = Cli::try_parse_from(["resguard", "config", "--edit"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Config { edit: true })));
        // 不接别的参数（不做 --set 一类）
        assert!(Cli::try_parse_from(["resguard", "config", "x"]).is_err());
    }

    /// `resguard help` 不带子命令 = 顶层帮助；带子命令 = 指定子命令的帮助。
    #[test]
    fn help_subcommand_parses_with_and_without_a_target() {
        let cli = Cli::try_parse_from(["resguard", "help"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Help { command }) if command.is_empty()));
        let cli = Cli::try_parse_from(["resguard", "help", "status"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Help { command }) if command == ["status"]));
        // 多级目标整体收下，由 main.rs 逐级解析
        let cli = Cli::try_parse_from(["resguard", "help", "memory", "target"]).unwrap();
        assert!(
            matches!(cli.command, Some(Command::Help { command }) if command == ["memory", "target"])
        );
    }

    /// 构建后的元数据：隐藏子命令不出现，其余子命令都在。
    #[test]
    fn built_command_keeps_worker_hidden_and_others_visible() {
        let cmd = command();
        let names: Vec<&str> = cmd
            .get_subcommands()
            .filter(|sub| !sub.is_hide_set())
            .map(|sub| sub.get_name())
            .collect();
        assert!(!names.contains(&"worker"), "{names:?}");
        for expected in [
            "daemon", "tui", "status", "http", "schedule", "memory", "cleanup", "config", "help",
        ] {
            assert!(names.contains(&expected), "{expected} 不在 {names:?}");
        }
    }

    // 服务子命令只在 Windows 构建中存在（解析测试在 Windows CI 作业首跑）
    #[cfg(windows)]
    #[test]
    fn service_subcommand_parses_every_action() {
        let cli =
            Cli::try_parse_from(["resguard", "service", "install", "--config", "x.toml"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Service {
                action: ServiceAction::Install { config: Some(_) }
            })
        ));
        let cli = Cli::try_parse_from(["resguard", "service", "install"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Service {
                action: ServiceAction::Install { config: None }
            })
        ));
        for (name, expected) in [
            ("uninstall", ServiceAction::Uninstall),
            ("start", ServiceAction::Start),
            ("stop", ServiceAction::Stop),
        ] {
            let cli = Cli::try_parse_from(["resguard", "service", name]).unwrap();
            let Some(Command::Service { action }) = cli.command else {
                panic!("{name} 应解析成 service 子命令");
            };
            assert_eq!(action, expected, "{name} 应解析成对应动作");
        }
        let cli =
            Cli::try_parse_from(["resguard", "service", "run", "--config", "x.toml"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Service {
                action: ServiceAction::Run { config: Some(_) }
            })
        ));
    }
}
