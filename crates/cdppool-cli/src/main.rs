//! `cdppool shot localhost:3000 -o home.png`: a look at a local page in a fraction of a second.

#![forbid(unsafe_code)]

mod args;
mod commands;
mod config;
mod exit;
mod init;
mod json;
mod layer;
mod output;
mod text;
mod values;

use args::Command;
use std::{ffi::OsString, process::ExitCode};

const HELP: &str = include_str!("../assets/help.txt");
const AGENT_GUIDE: &str = include_str!("../assets/agent-guide.md");
const SCHEMA: &str = include_str!("../assets/v1.output.schema.json");
const VERSION: &str = concat!("cdppool ", env!("CARGO_PKG_VERSION"), "\n");

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let wants_json = args::wants_json(&args);
    exit::catch_bugs(wants_json);
    match run(args) {
        Ok(code) => code,
        Err(failure) => {
            output::warn(&failure.message);
            if wants_json {
                output::print(&json::failure(&failure));
            }
            ExitCode::from(failure.exit)
        }
    }
}

fn run(args: Vec<OsString>) -> exit::Result<ExitCode> {
    let text = match args::parse(args)? {
        Command::Shot(options) => return commands::shot(&options),
        Command::Audit(options) => return commands::audit(&options),
        Command::Eval(options) => return commands::eval(&options),
        Command::Status(options) => return commands::status(&options),
        Command::Stop(options) => return commands::stop(&options),
        Command::Config(options) => return commands::config(&options),
        Command::Init(options) => return Ok(init::print(&options)),
        Command::Daemon(arguments) => return commands::daemon(arguments),
        Command::Schema => SCHEMA,
        Command::AgentGuide => AGENT_GUIDE,
        Command::Help => HELP,
        Command::Version => VERSION,
    };
    output::print(text);
    Ok(ExitCode::SUCCESS)
}
