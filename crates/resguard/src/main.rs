use std::process::ExitCode;

use clap::{Parser, Subcommand};
use resguard::daemon::worker_main::{self, WorkerRole};

#[derive(Parser)]
#[command(name = "resguard", version, about = "把 CPU 与内存利用率维持在设定水平线的轻量守护进程")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    let Command::Worker { role, block_size, parent } = cli.command;
    ExitCode::from(worker_main::run(role, block_size, parent) as u8)
}
