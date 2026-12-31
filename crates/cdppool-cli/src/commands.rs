//! What each subcommand does. The exit code is the answer: 0 and 1 are decided here, the others in
//! [`exit`](crate::exit).

#![forbid(unsafe_code)]

use crate::{
    args::Options,
    config::Config,
    exit::{Failure, Result},
    json, output, text,
};
use cdppool_core::{
    Address, Audit, Error, Json, Launch, Shot, Status, Stopped, Visit, Visited, Workspace,
    find_browser,
};
use std::{ffi::OsString, io::Read, path::PathBuf, process::ExitCode};

/// The page has problems.
const FLAGGED: u8 = 1;
/// More than any script that somebody would write for one page.
const MAX_SCRIPT: u64 = 4 << 20;

/// What there is to print.
pub(crate) enum Report {
    Shot(Visited, Shot),
    Audit(Visited, Audit),
    Eval(Visited, Json),
    Status(Status, PathBuf),
    Stop(Stopped),
    Config(Box<Config>, PathBuf, Result<PathBuf, Error>),
}

fn print(report: &Report, as_json: bool) {
    if as_json {
        output::print(&json::report(report));
    } else {
        output::print(&text::report(report));
        for note in text::notes(report) {
            output::warn(&note);
        }
    }
}

/// Everything that stays the same during a command.
struct Setup {
    workspace: Workspace,
    config: Config,
    launch: Launch,
}

impl Setup {
    fn new(options: &Options) -> Result<Self> {
        // The place of the state is known before the files of the repository are read, because they
        // have no say in it.
        let state_dir = Config::of_user(options)?.state_dir.value;
        let workspace = Workspace::open(options.root.as_deref(), &state_dir)?;
        let config = Config::load(options, Some(workspace.root()))?;
        Ok(Self {
            launch: config.launch()?,
            workspace,
            config,
        })
    }

    fn page(&self, options: &Options) -> Result<Address> {
        let allow_remote = self.config.allow_remote.value;
        Ok(self.workspace.page(&options.page, allow_remote)?)
    }

    fn visit<'a>(&'a self, address: &'a Address, options: &Options) -> Visit<'a> {
        Visit {
            launch: &self.launch,
            address,
            view: self.config.view(options),
            timeout: self.config.timeout.value,
        }
    }
}

pub(crate) fn shot(options: &Options) -> Result<ExitCode> {
    let setup = Setup::new(options)?;
    let page = setup.page(options)?;
    let output = setup.workspace.output(&options.out)?;
    let height = setup.config.max_page_height.value;
    let height = options.full_page.then_some(height);
    let (visited, shot) = setup.visit(&page, options).shot(&output, height)?;
    print(&Report::Shot(visited, shot), options.json);
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn audit(options: &Options) -> Result<ExitCode> {
    let setup = Setup::new(options)?;
    let page = setup.page(options)?;
    let (visited, audit) = setup.visit(&page, options).audit()?;
    let is_clean = audit.findings.is_empty();
    print(&Report::Audit(visited, audit), options.json);
    Ok(if is_clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(FLAGGED)
    })
}

pub(crate) fn eval(options: &Options) -> Result<ExitCode> {
    let setup = Setup::new(options)?;
    let page = setup.page(options)?;
    let script = script(&options.js)?;
    let (visited, value) = setup.visit(&page, options).eval(&script)?;
    print(&Report::Eval(visited, value), options.json);
    Ok(ExitCode::SUCCESS)
}

/// `-` reads the script from stdin, which saves long ones from the quotes of the shell.
fn script(given: &str) -> Result<String> {
    if given != "-" {
        return Ok(given.to_owned());
    }
    let mut script = String::new();
    let stdin = std::io::stdin().lock();
    let read = stdin.take(MAX_SCRIPT).read_to_string(&mut script);
    read.map_err(|e| Failure::usage(format!("--js - cannot read stdin: {e}")))?;
    Ok(script)
}

pub(crate) fn status(options: &Options) -> Result<ExitCode> {
    let state_dir = Config::of_user(options)?.state_dir.value;
    let status = cdppool_core::status(&state_dir)?;
    print(&Report::Status(status, state_dir), options.json);
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn stop(options: &Options) -> Result<ExitCode> {
    let state_dir = Config::of_user(options)?.state_dir.value;
    let stopped = cdppool_core::stop(&state_dir)?;
    print(&Report::Stop(stopped), options.json);
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn config(options: &Options) -> Result<ExitCode> {
    let Setup {
        workspace, config, ..
    } = Setup::new(options)?;
    let browser = find_browser(config.browser.value.as_deref());
    let root = workspace.root().to_owned();
    print(
        &Report::Config(Box::new(config), root, browser),
        options.json,
    );
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn daemon(arguments: Vec<OsString>) -> Result<ExitCode> {
    cdppool_core::run_daemon(arguments)?;
    Ok(ExitCode::SUCCESS)
}
