//! 命令行（README「命令」一节）：子命令在这里定义，`main.rs` 只负责分派。

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::daemon::worker_main::WorkerRole;

#[derive(Parser)]
#[command(
    name = "resguard",
    version,
    about = "把 CPU 与内存利用率维持在设定水平线的轻量守护进程"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

/// `resguard http on|off` 的参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Switch {
    On,
    Off,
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
    /// 开关内存控制
    Memory {
        #[arg(value_enum)]
        state: Switch,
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
    fn memory_subcommand_parses_on_and_off() {
        let cli = Cli::try_parse_from(["resguard", "memory", "on"]).unwrap();
        assert!(matches!(cli.command, Command::Memory { state: Switch::On }));
        let cli = Cli::try_parse_from(["resguard", "memory", "off"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Memory { state: Switch::Off }
        ));
    }
}
