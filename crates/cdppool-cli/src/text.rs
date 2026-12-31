//! The text form: one line that starts with the answer, then `name=value`, made for reading and
//! for `grep`.

#![forbid(unsafe_code)]

use crate::{
    commands::Report,
    config::{Config, Setting},
};
use cdppool_core::{
    Audit, Error, Json, Status, Stopped, Visited, WORKTREE_PARENTS, denied_names, lines, shown,
};
use std::{
    fmt::{Display, Write},
    path::{Path, PathBuf},
};

/// Adds to a string, which cannot fail.
macro_rules! add {
    ($out:expr, $($arg:tt)*) => {
        let _ = write!($out, $($arg)*);
    };
}

pub(crate) fn report(report: &Report) -> String {
    match report {
        Report::Shot(visited, shot) => format!(
            "{} size={}x{} bytes={}{} {}\n",
            shown(&shot.path),
            shot.width,
            shot.height,
            shot.bytes,
            if shot.truncated {
                " truncated=true"
            } else {
                ""
            },
            page(visited)
        ),
        Report::Audit(visited, found) => audit(visited, found),
        // A string is printed as it is, so that a script can use it.
        Report::Eval(_, Json::Str(text)) => format!("{}\n", lines(text)),
        Report::Eval(_, value) => format!("{value}\n"),
        Report::Status(status, state_dir) => self::status(status, state_dir),
        Report::Stop(stopped) => stop(*stopped),
        Report::Config(config, root, browser) => self::config(config, root, browser.as_ref()),
    }
}

/// What the user should know, but a script that reads the answer should not stumble over.
pub(crate) fn notes(report: &Report) -> Vec<String> {
    let mut notes = Vec::new();
    if let Report::Shot(_, shot) = report
        && shot.truncated
    {
        notes.push("the page is larger than the picture".to_owned());
    }
    if let Report::Shot(visited, _) | Report::Eval(visited, _) = report
        && let Some(first) = visited.blocked_urls.first()
    {
        let count = visited.blocked_requests;
        notes.push(format!("blocked requests: {count}, first: {first}"));
    }
    notes
}

fn page(visited: &Visited) -> String {
    let mut out = format!("url={}", visited.url);
    if let Some(status) = visited.http_status {
        add!(out, " http_status={status}");
    }
    if visited.blocked_requests > 0 {
        add!(out, " blocked_requests={}", visited.blocked_requests);
    }
    add!(out, " elapsed_ms={}", visited.elapsed.as_millis());
    if visited.cold {
        out.push_str(" cold=true");
    }
    out
}

fn audit(visited: &Visited, audit: &Audit) -> String {
    let total: u64 = audit.counts.values().sum();
    let mut out = if audit.findings.is_empty() {
        "clean".to_owned()
    } else {
        format!("issues={total}")
    };
    add!(out, " {}\n", page(visited));
    for finding in &audit.findings {
        let place = if finding.location.is_empty() {
            "page"
        } else {
            &finding.location
        };
        add!(out, "{}: {place}: {}\n", finding.check, finding.detail);
    }
    for (check, count) in &audit.counts {
        let printed = audit.findings.iter().filter(|f| f.check == *check);
        let left = count.saturating_sub(printed.count() as u64);
        if left > 0 {
            add!(out, "{check}: {left} more\n");
        }
    }
    out
}

fn status(status: &Status, state_dir: &Path) -> String {
    let mut out = String::new();
    if let Some(running) = &status.running {
        add!(
            out,
            "running daemon_pid={} browser_pid={} port={} open_pages={} idle_ttl={} idle_left={} \
             uptime={}",
            running.daemon_pid,
            running.browser_pid,
            running.port,
            running.contexts,
            clock(running.idle_limit.as_secs()),
            clock(running.idle_left.as_secs()),
            clock(running.uptime.as_secs())
        );
        if !running.sandbox {
            out.push_str(" sandbox=false");
        }
        add!(out, "\nbrowser: {}", shown(&running.browser));
    } else {
        out.push_str("stopped");
    }
    if status.processes > 0 {
        let memory = status.memory >> 20;
        add!(out, "\nprocesses: {} with {memory} MB", status.processes);
    }
    add!(out, "\nstate: {}\n", shown(state_dir));
    out
}

/// `4m10s`.
fn clock(seconds: u64) -> String {
    match (seconds / 60, seconds % 60) {
        (0, seconds) => format!("{seconds}s"),
        (minutes, 0) => format!("{minutes}m"),
        (minutes, seconds) => format!("{minutes}m{seconds}s"),
    }
}

fn stop(stopped: Stopped) -> String {
    let word = if stopped.was_running {
        "stopped"
    } else {
        "stopped already"
    };
    match stopped.orphans {
        0 => format!("{word}\n"),
        n => format!("{word} orphans_ended={n}\n"),
    }
}

fn config(config: &Config, root: &Path, browser: Result<&PathBuf, &Error>) -> String {
    fn line<T>(out: &mut String, name: &str, setting: &Setting<T>, value: impl Display) {
        add!(out, "{name:<16} {value:<8} {}\n", setting.source.name());
    }
    let mut out = String::new();
    let add = &mut out;
    line(add, "width", &config.width, config.width.value);
    line(add, "height", &config.height, config.height.value);
    line(add, "scale", &config.scale, config.scale.value);
    line(
        add,
        "timeout",
        &config.timeout,
        config.timeout.value.as_secs_f64(),
    );
    line(
        add,
        "idle_minutes",
        &config.idle,
        config.idle.value.as_secs_f64() / 60.0,
    );
    line(
        add,
        "max_page_height",
        &config.max_page_height,
        config.max_page_height.value,
    );
    line(
        add,
        "allow_remote",
        &config.allow_remote,
        config.allow_remote.value,
    );
    line(add, "sandbox", &config.sandbox, config.sandbox.value);
    let given = config.browser.value.as_deref();
    line(
        add,
        "browser",
        &config.browser,
        given.map_or("auto".to_owned(), shown),
    );
    line(
        add,
        "state_dir",
        &config.state_dir,
        shown(&config.state_dir.value),
    );
    match browser {
        Ok(found) => {
            add!(out, "\nbrowser found: {}\n", shown(found));
        }
        Err(error) => {
            add!(out, "\nbrowser found: none, {error}\n");
        }
    }
    add!(out, "root: {}\n", shown(root));
    for file in config.user_file.iter().chain(&config.repo_files) {
        add!(out, "file: {}\n", shown(file));
    }
    for ignored in &config.ignored {
        add!(out, "ignored: {ignored}\n");
    }
    let worktrees = WORKTREE_PARENTS.map(|name| format!("{name}/<name>/"));
    add!(out, "always refused: {}\n", denied_names().join(" "));
    add!(out, "except below: {}\n", worktrees.join(" "));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn times_are_short() {
        assert_eq!(clock(0), "0s");
        assert_eq!(clock(300), "5m");
        assert_eq!(clock(251), "4m11s");
    }

    #[test]
    fn findings_that_are_left_out_are_counted() {
        let visited = Visited {
            url: "http://localhost/".into(),
            http_status: Some(200),
            blocked_requests: 0,
            blocked_urls: Vec::new(),
            cold: false,
            elapsed: Duration::from_millis(210),
        };
        let clean = audit(&visited, &Audit::default());
        assert_eq!(
            clean,
            "clean url=http://localhost/ http_status=200 elapsed_ms=210\n"
        );
        let finding = |check: &str, location: &str| cdppool_core::Finding {
            check: check.into(),
            location: location.into(),
            detail: "d".into(),
        };
        let found = Audit {
            findings: vec![finding("overlap", "p"), finding("exception", "")],
            counts: [("overlap".into(), 30), ("exception".into(), 1)].into(),
        };
        let text = audit(&visited, &found);
        let lines: Vec<_> = text.lines().skip(1).collect();
        assert!(text.starts_with("issues=31 "));
        assert_eq!(
            lines,
            ["overlap: p: d", "exception: page: d", "overlap: 29 more"]
        );
    }
}
