//! `cdppool init`: the text that makes an agent use cdppool at the right moment.

#![forbid(unsafe_code)]

use crate::{args::Options, json, output, values::Wrong};
use std::process::ExitCode;

/// What all of them have in common: when to run which command.
const TRIGGERS: &str = include_str!("../assets/init.md");

/// The program that reads the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Host {
    Claude,
    Codex,
    Cursor,
    Antigravity,
    /// Any agent that knows the `SKILL.md` format.
    Skill,
}

impl Host {
    const ALL: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::Cursor,
        Self::Antigravity,
        Self::Skill,
    ];

    pub(crate) fn parse(name: &str) -> Result<Self, Wrong> {
        let host = Self::ALL.into_iter().find(|host| host.name() == name);
        host.ok_or_else(|| {
            let names = Self::ALL.map(Self::name).join(", ");
            format!("takes one of {names}")
        })
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
            Self::Skill => "skill",
        }
    }
}

/// Where the text belongs, and what this host needs around the common part.
struct Place {
    file: &'static str,
    /// The text is the whole file. Otherwise, it is added to one that may have more in it.
    is_file: bool,
    before: &'static str,
    after: &'static str,
}

const fn add_to(file: &'static str, after: &'static str) -> Place {
    Place {
        file,
        is_file: false,
        before: "",
        after,
    }
}

const fn place(host: Option<Host>) -> Place {
    match host {
        None | Some(Host::Antigravity) => add_to("AGENTS.md", ""),
        Some(Host::Claude) => add_to("CLAUDE.md", ""),
        Some(Host::Codex) => add_to(
            "AGENTS.md",
            "\nThe sandbox of Codex does not let a program start a browser or connect to it. Ask to \
             run `cdppool` outside of the sandbox.\n",
        ),
        Some(Host::Cursor) => Place {
            file: ".cursor/rules/cdppool.mdc",
            is_file: true,
            before: "---\ndescription: Check web pages with cdppool after a change to the user interface\nalwaysApply: true\n---\n\n",
            after: "",
        },
        Some(Host::Skill) => Place {
            file: "cdppool/SKILL.md",
            is_file: true,
            before: "---\nname: cdppool\ndescription: Takes screenshots of local web pages, finds layout and accessibility problems in them, and runs JavaScript in them, with one browser that all agents share. Use it after a change to HTML, CSS or a component, before you say that a page works, and instead of starting Playwright or Chrome for a single look.\n---\n\n",
            after: "",
        },
    }
}

/// Prints the text to stdout, and to stderr where it belongs. Writes no file.
pub(crate) fn print(options: &Options) -> ExitCode {
    let place = place(options.host);
    let content = [place.before, TRIGGERS, place.after].concat();
    if options.json {
        let action = if place.is_file { "create" } else { "append" };
        let host = options.host.map(Host::name);
        output::print(&json::init(host, place.file, action, &content));
    } else {
        output::print(&content);
        output::warn(&if place.is_file {
            format!("save this as {}", place.file)
        } else {
            format!("add this to {}", place.file)
        });
    }
    ExitCode::SUCCESS
}
