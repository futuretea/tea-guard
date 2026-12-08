use clap::Parser;
use tea_guard::app::run_cli;
use tea_guard::cli::Cli;

fn main() {
    let cli = Cli::parse();
    let exit_code = run_cli(cli);
    std::process::exit(exit_code);
}
