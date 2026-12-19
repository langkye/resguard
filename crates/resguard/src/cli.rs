//! 命令行（README「命令」一节）：子命令在这里定义，`main.rs` 只负责分派。

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::daemon::worker_main::WorkerRole;

#[derive(Parser)]
#[command(
    name = "resguard",
    about = "把 CPU 与内存利用率维持在设定水平线的轻量守护进程"
)]
pub struct Cli {
    /// 打印版本号后退出（nginx 约定：小写短、大写全）
    #[arg(short = 'v', long = "version", conflicts_with = "info")]
    pub version: bool,
    /// 打印完整运行时信息后退出（版本、主机、守护进程实例）
    #[arg(short = 'V', long = "info", conflicts_with = "version")]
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
    Tui {
        /// 打印完整运行时信息后退出，不进入面板（与 `resguard -V` 相同）
        #[arg(short = 'V', long = "info")]
        info: bool,
    },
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
    fn the_tui_subcommand_takes_the_info_flag() {
        let cli = Cli::try_parse_from(["resguard", "tui", "--info"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Tui { info: true })));
        let cli = Cli::try_parse_from(["resguard", "tui", "-V"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Tui { info: true })));
        // 不带参数仍是普通面板
        let cli = Cli::try_parse_from(["resguard", "tui"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Tui { info: false })));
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
}
