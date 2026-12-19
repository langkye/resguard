use std::io::IsTerminal;
use std::process::ExitCode;

use clap::{CommandFactory, Parser};
use resguard::cli::{Cli, Command};
use resguard::commands;
use resguard::daemon::{launch, worker_main};
use resguard::tui;

fn main() -> ExitCode {
    let xdg_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    // `config --edit` 要把终端交给编辑器：stdin 是不是终端在这里一次判好
    let is_tty = std::io::stdin().is_terminal();
    let cli = Cli::parse();
    // `-v` / `-V` 是全局参数，写在子命令前：一出现就打印并退出，后面的子命令不处理
    if cli.version {
        println!("{}", commands::info::version_line());
        return ExitCode::SUCCESS;
    }
    if cli.info {
        return commands::info(xdg_runtime_dir.as_deref());
    }
    match cli.command {
        Some(Command::Daemon { config }) => launch::daemon(config),
        Some(Command::Tui) => tui::run(xdg_runtime_dir.as_deref()),
        Some(Command::Status { json }) => commands::status(json, xdg_runtime_dir.as_deref()),
        Some(Command::Http { state }) => commands::http(state, xdg_runtime_dir.as_deref()),
        Some(Command::Schedule { state }) => commands::schedule(state, xdg_runtime_dir.as_deref()),
        Some(Command::Memory { action }) => commands::memory(action, xdg_runtime_dir.as_deref()),
        Some(Command::Cleanup { older_than }) => {
            commands::cleanup(older_than, xdg_runtime_dir.as_deref())
        }
        Some(Command::Config { edit }) => {
            commands::config(edit, xdg_runtime_dir.as_deref(), is_tty)
        }
        Some(Command::Worker {
            role,
            block_size,
            parent,
        }) => ExitCode::from(worker_main::run(role, block_size, parent) as u8),
        // 不带任何参数：与过去一致——整份帮助打到 stderr，退出码 2
        None => {
            eprint!("{}", Cli::command().render_long_help());
            ExitCode::from(2)
        }
    }
}
