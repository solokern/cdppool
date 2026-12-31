//! The command line.

#![forbid(unsafe_code)]

use crate::{
    exit::{Failure, Result},
    init::Host,
    values::{self, Wrong},
};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    time::Duration,
};

/// What to do.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    Shot(Options),
    Audit(Options),
    Eval(Options),
    Status(Options),
    Stop(Options),
    Config(Options),
    Init(Options),
    /// The process that owns the browser. Started by the others, not by people.
    Daemon(Vec<OsString>),
    Schema,
    AgentGuide,
    Help,
    Version,
}

/// Everything that was given. `None` leaves the decision to the configuration files.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Options {
    /// The URL or file, if the command needs one.
    pub(crate) page: String,
    pub(crate) out: PathBuf,
    pub(crate) js: String,
    pub(crate) json: bool,
    pub(crate) full_page: bool,
    pub(crate) dark: bool,
    pub(crate) wait: Option<Duration>,
    pub(crate) host: Option<Host>,
    pub(crate) root: Option<PathBuf>,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) scale: Option<f64>,
    pub(crate) timeout: Option<Duration>,
    pub(crate) idle: Option<Duration>,
    pub(crate) allow_remote: Option<bool>,
    pub(crate) sandbox: Option<bool>,
    pub(crate) browser: Option<PathBuf>,
    pub(crate) state_dir: Option<PathBuf>,
}

/// Whether errors should be JSON too, decided before the rest is understood.
pub(crate) fn wants_json(args: &[OsString]) -> bool {
    let mut options = args.iter().take_while(|arg| *arg != "--");
    options.any(|arg| arg == "--json")
}

const SHOT: &[&[&str]] = &[&["-o", "--output", "--full-page"], PAGE, SETTINGS];
const AUDIT: &[&[&str]] = &[PAGE, SETTINGS];
const EVAL: &[&[&str]] = &[&["--js"], PAGE, SETTINGS];
const CONFIG: &[&[&str]] = &[&["--show"], SETTINGS];
const PAGE: &[&str] = &["--wait-ms", "--dark"];
/// Flags for what a configuration file can set as well.
const SETTINGS: &[&str] = &[
    "--root",
    "--width",
    "--height",
    "--scale",
    "--timeout",
    "--allow-remote",
    "--no-allow-remote",
    "--idle-minutes",
    "--browser",
    "--no-sandbox",
];
const EVERYWHERE: &[&str] = &["--json", "--state-dir"];

pub(crate) fn parse(args: Vec<OsString>) -> Result<Command> {
    let mut args = args.into_iter();
    let Some(first) = args.next() else {
        return Ok(Command::Help);
    };
    let args = Args(args.peekable());
    match first.to_str() {
        Some("shot") => args.read("shot", SHOT, Command::Shot),
        Some("audit") => args.read("audit", AUDIT, Command::Audit),
        Some("eval") => args.read("eval", EVAL, Command::Eval),
        Some("status") => args.read("status", &[], Command::Status),
        Some("stop") => args.read("stop", &[], Command::Stop),
        Some("config") => args.read("config", CONFIG, Command::Config),
        Some("init") => args.read("init", &[&["--host"]], Command::Init),
        Some("agent-guide") => args.nothing(Command::AgentGuide),
        Some("--schema") => args.nothing(Command::Schema),
        Some("help" | "-h" | "--help") => args.nothing(Command::Help),
        Some("-V" | "--version") => args.nothing(Command::Version),
        Some(cdppool_core::DAEMON_COMMAND) => Ok(Command::Daemon(args.0.collect())),
        _ => {
            let commands = "shot, audit, eval, status, stop, config, init or agent-guide";
            let name = first.display();
            Err(Failure::usage(format!(
                "unknown command {name:?}. Use {commands}, or see cdppool --help"
            )))
        }
    }
}

impl Options {
    /// Takes a flag that stands alone.
    fn switch(&mut self, flag: &str) -> bool {
        match flag {
            "--json" => self.json = true,
            "--full-page" => self.full_page = true,
            "--dark" => self.dark = true,
            "--allow-remote" => self.allow_remote = Some(true),
            "--no-allow-remote" => self.allow_remote = Some(false),
            "--no-sandbox" => self.sandbox = Some(false),
            // `config` does nothing else, but the flag says so.
            "--show" => {}
            _ => return false,
        }
        true
    }

    fn set(&mut self, flag: &str, value: &OsStr) -> Result<(), Wrong> {
        match flag {
            "-o" | "--output" => self.out = value.into(),
            "--js" => utf8(value)?.clone_into(&mut self.js),
            "--wait-ms" => self.wait = Some(values::wait(whole(value)?)?),
            "--host" => self.host = Some(Host::parse(utf8(value)?)?),
            "--root" => self.root = Some(value.into()),
            "--width" => self.width = Some(values::edge(whole(value)?)?),
            "--height" => self.height = Some(values::edge(whole(value)?)?),
            "--scale" => self.scale = Some(values::scale(number(value)?)?),
            "--timeout" => self.timeout = Some(values::timeout(number(value)?)?),
            "--idle-minutes" => self.idle = Some(values::idle(number(value)?)?),
            "--browser" => self.browser = Some(value.into()),
            "--state-dir" => self.state_dir = Some(value.into()),
            _ => return Err("is not known".to_owned()),
        }
        Ok(())
    }

    /// What the command cannot do without.
    fn missing(&self, command: &str) -> Option<&'static str> {
        let needs_page = matches!(command, "shot" | "audit" | "eval");
        if needs_page && self.page.is_empty() {
            Some("a URL or a file")
        } else if command == "shot" && self.out.as_os_str().is_empty() {
            Some("-o, the file to write")
        } else if command == "eval" && self.js.is_empty() {
            Some("--js, the script to run")
        } else {
            None
        }
    }
}

fn utf8(value: &OsStr) -> Result<&str, Wrong> {
    value.to_str().ok_or("takes plain text".to_owned())
}

fn whole(value: &OsStr) -> Result<u64, Wrong> {
    let number = utf8(value)?.parse();
    number.map_err(|_| "takes a whole number".to_owned())
}

fn number(value: &OsStr) -> Result<f64, Wrong> {
    let number = utf8(value)?.parse();
    number.map_err(|_| "takes a number".to_owned())
}

struct Args(std::iter::Peekable<std::vec::IntoIter<OsString>>);

impl Args {
    /// Reads the arguments of one command. Options and the page may come in any order. After `--`,
    /// everything is a page.
    fn read(
        mut self,
        name: &str,
        known: &[&[&str]],
        command: fn(Options) -> Command,
    ) -> Result<Command> {
        let mut options = Options::default();
        let mut pages = Vec::new();
        while let Some(arg) = self.0.next() {
            match arg.to_str() {
                Some("-h" | "--help") => return Ok(Command::Help),
                Some("-V" | "--version") => return Ok(Command::Version),
                Some("--") => pages.extend(self.0.by_ref()),
                _ if arg.as_bytes().starts_with(b"-") => {
                    let known = known.iter().copied().flatten().chain(EVERYWHERE);
                    self.option(&arg, known, &mut options, name)?;
                }
                _ => pages.push(arg),
            }
        }
        let mut pages = pages.into_iter();
        if let Some(page) = pages.next() {
            let page = page.into_string();
            options.page = page.map_err(|_| Failure::usage("the page has to be plain text"))?;
        }
        let takes_page = matches!(name, "shot" | "audit" | "eval");
        let extra = if takes_page {
            pages.next()
        } else {
            (!options.page.is_empty()).then(|| options.page.clone().into())
        };
        if let Some(extra) = extra {
            let extra = extra.display();
            return Err(Failure::usage(format!(
                "unexpected {extra:?}. Use: {}",
                form(name)
            )));
        }
        match options.missing(name) {
            Some(what) => Err(Failure::usage(format!(
                "{name} needs {what}. Use: {}",
                form(name)
            ))),
            None => Ok(command(options)),
        }
    }

    /// Takes `--flag`, `--flag value` or `--flag=value`.
    fn option<'a>(
        &mut self,
        arg: &OsStr,
        mut known: impl Iterator<Item = &'a &'a str>,
        options: &mut Options,
        command: &str,
    ) -> Result<()> {
        let mut parts = arg.as_bytes().splitn(2, |b| *b == b'=');
        let flag = parts.next().unwrap_or_default();
        let Some(flag) = known.find(|known| known.as_bytes() == flag) else {
            let arg = arg.display();
            return Err(Failure::usage(format!(
                "{command} has no option {arg:?}. See cdppool --help, or put -- before a file \
                 name that starts with a dash"
            )));
        };
        let value = parts.next().map(OsStr::from_bytes);
        if value.is_none() && options.switch(flag) {
            return Ok(());
        }
        let value = match value {
            Some(_) if Options::default().switch(flag) => {
                return Err(Failure::usage(format!("{flag} takes no value")));
            }
            Some(value) => value.to_owned(),
            None => {
                let next = self.0.next_if(|next| next != "--");
                next.ok_or_else(|| Failure::usage(format!("{flag} needs a value")))?
            }
        };
        // Mostly a variable of a script that was never set.
        if value.is_empty() {
            return Err(Failure::usage(format!("the value of {flag} is empty")));
        }
        let set = options.set(flag, &value);
        set.map_err(|wrong| Failure::usage(format!("{flag} {wrong}")))
    }

    /// For a command without options.
    fn nothing(mut self, command: Command) -> Result<Command> {
        let Some(extra) = self.0.next() else {
            return Ok(command);
        };
        match extra.to_str() {
            Some("-h" | "--help") => Ok(Command::Help),
            Some("-V" | "--version") => Ok(Command::Version),
            _ => {
                let extra = extra.display();
                Err(Failure::usage(format!("unexpected {extra:?}")))
            }
        }
    }
}

fn form(command: &str) -> &'static str {
    match command {
        "shot" => "cdppool shot <url or file> -o <out.png>",
        "audit" => "cdppool audit <url or file>",
        "eval" => "cdppool eval <url or file> --js <script>",
        "status" => "cdppool status",
        "stop" => "cdppool stop",
        "init" => "cdppool init --host <name>",
        _ => "cdppool config --show",
    }
}

#[cfg(test)]
mod tests;
