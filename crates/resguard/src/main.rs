use std::io::IsTerminal;
use std::process::ExitCode;

use resguard::cli::{self, Command};
use resguard::commands;
#[cfg(windows)]
use resguard::daemon::service;
use resguard::daemon::{launch, worker_main};
use resguard::help;
use resguard::tui;

fn main() -> ExitCode {
    let xdg_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    // `config --edit` 要把终端交给编辑器：stdin 是不是终端在这里一次判好
    let is_tty = std::io::stdin().is_terminal();
    let cli = cli::parse();
    // `-h` 与 `resguard help`（不带子命令）走同一条顶层帮助渲染路径，输出逐字一致
    if cli.help || matches!(&cli.command, Some(Command::Help { command }) if command.is_empty()) {
        let width = help::output_width(std::io::stdout().is_terminal());
        print!("{}", help::render(&cli::command(), width));
        return ExitCode::SUCCESS;
    }
    // `-v` / `-V` 是全局参数，写在子命令前后都行：一出现就打印并退出，子命令不处理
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
        Some(Command::Help { command }) => print_subcommand_help(&command),
        Some(Command::Worker {
            role,
            block_size,
            parent,
        }) => ExitCode::from(worker_main::run(role, block_size, parent) as u8),
        // 不带任何参数：与过去一致——整份帮助打到 stderr，退出码 2
        None => {
            let width = help::output_width(std::io::stderr().is_terminal());
            eprint!("{}", help::render(&cli::command(), width));
            ExitCode::from(2)
        }
        // Windows 服务管理（规格 §5）
        #[cfg(windows)]
        Some(Command::Service { action }) => service::handle(action),
    }
}

/// `resguard help <cmd>...`：逐级找到子命令，打印它的 clap 原生帮助。
fn print_subcommand_help(chain: &[String]) -> ExitCode {
    let mut cmd = cli::command();
    let mut current = &mut cmd;
    for name in chain {
        match current.find_subcommand_mut(name.as_str()) {
            Some(sub) => current = sub,
            None => {
                eprintln!("无法识别的子命令：{name}");
                return ExitCode::from(2);
            }
        }
    }
    current
        .print_help()
        .expect("把子命令帮助写到 stdout 不该失败");
    ExitCode::SUCCESS
}
