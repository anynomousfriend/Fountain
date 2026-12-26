mod agents;
mod commands;
mod launcher;
mod mcp;
mod watch;

use clap::Parser;
use commands::Cli;
use std::process::ExitCode;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json_errors = cli.json;

    if let Err(err) = commands::run(cli) {
        if json_errors {
            let payload = serde_json::json!({ "error": err.to_string() });
            eprintln!("{payload}");
        } else {
            eprintln!("error: {err}");
        }
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
