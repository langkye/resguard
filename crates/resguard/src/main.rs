use std::process::ExitCode;

use clap::Parser;
use resguard::cli::{Cli, Command};
use resguard::commands;
use resguard::daemon::{launch, worker_main};
use resguard::tui;

fn main() -> ExitCode {
    let xdg_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    match Cli::parse().command {
        Command::Daemon { config } => launch::daemon(config),
        Command::Tui => tui::run(xdg_runtime_dir.as_deref()),
        Command::Status { json } => commands::status(json, xdg_runtime_dir.as_deref()),
        Command::Http { state } => commands::http(state, xdg_runtime_dir.as_deref()),
        Command::Schedule { state } => commands::schedule(state, xdg_runtime_dir.as_deref()),
        Command::Memory { action } => commands::memory(action, xdg_runtime_dir.as_deref()),
        Command::Cleanup { older_than } => {
            commands::cleanup(older_than, xdg_runtime_dir.as_deref())
        }
        Command::Worker {
            role,
            block_size,
            parent,
        } => ExitCode::from(worker_main::run(role, block_size, parent) as u8),
    }
}
