use std::process::ExitCode;

use clap::Parser;
use resguard::cli::{Cli, Command};
use resguard::daemon::{launch, worker_main};

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Daemon { config } => launch::daemon(config),
        Command::Worker {
            role,
            block_size,
            parent,
        } => ExitCode::from(worker_main::run(role, block_size, parent) as u8),
    }
}
