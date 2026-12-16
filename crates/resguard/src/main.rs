use clap::Parser;

#[derive(Parser)]
#[command(name = "resguard", version, about = "把 CPU 与内存利用率维持在设定水平线的轻量守护进程")]
struct Cli {}

fn main() {
    Cli::parse();
}
