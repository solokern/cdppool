//! The JSON form. Its shape is a promise: see `schemas/v1.output.schema.json`.

#![forbid(unsafe_code)]

use crate::{
    commands::Report,
    config::{Config, Setting},
    exit::Failure,
};
use cdppool_core::{
    Audit, Error, Json, Shot, Status, Stopped, Visited, WORKTREE_PARENTS, denied_names,
};
use std::path::{Path, PathBuf};

/// Goes up when a field changes its meaning or goes away. New fields do not count.
const SCHEMA_VERSION: u32 = 1;

/// Starts an answer. The other fields follow.
fn answer(kind: &str, ok: bool) -> Json {
    Json::object([
        ("schema_version", SCHEMA_VERSION.into()),
        ("kind", kind.into()),
        ("ok", ok.into()),
    ])
}

fn path(path: &Path) -> Json {
    path.to_string_lossy().into_owned().into()
}

fn strings<T: AsRef<str>>(items: impl IntoIterator<Item = T>) -> Json {
    let items = items.into_iter().map(|item| Json::from(item.as_ref()));
    items.collect::<Vec<_>>().into()
}

pub(crate) fn report(report: &Report) -> String {
    let json = match report {
        Report::Shot(visited, shot) => self::shot(visited, shot),
        Report::Audit(visited, audit) => self::audit(visited, audit),
        Report::Eval(visited, value) => {
            let mut json = page("eval", visited);
            json.set("value", value.clone());
            json
        }
        Report::Status(status, state_dir) => self::status(status, state_dir),
        Report::Stop(stopped) => stop(*stopped),
        Report::Config(config, root, browser) => self::config(config, root, browser.as_ref()),
    };
    format!("{json}\n")
}

pub(crate) fn failure(failure: &Failure) -> String {
    let mut json = answer("error", false);
    json.set("exit_code", u32::from(failure.exit));
    let error = Json::object([
        ("code", failure.code.into()),
        ("message", failure.message.as_str().into()),
    ]);
    json.set("error", error);
    format!("{json}\n")
}

pub(crate) fn init(host: Option<&str>, file: &str, action: &str, content: &str) -> String {
    let mut json = answer("init", true);
    json.set("host", host);
    json.set("file", file);
    json.set("action", action);
    json.set("content", content);
    format!("{json}\n")
}

/// What `shot`, `audit` and `eval` have in common.
fn page(kind: &str, visited: &Visited) -> Json {
    let mut json = answer(kind, true);
    json.set("url", visited.url.as_str());
    json.set("http_status", visited.http_status.map(u32::from));
    json.set("blocked_requests", visited.blocked_requests);
    json.set("blocked_urls", strings(&visited.blocked_urls));
    json.set("cold", visited.cold);
    let elapsed = u64::try_from(visited.elapsed.as_millis()).unwrap_or(u64::MAX);
    json.set("elapsed_ms", elapsed);
    json
}

fn shot(visited: &Visited, shot: &Shot) -> Json {
    let mut json = page("shot", visited);
    json.set("path", path(&shot.path));
    json.set("width", shot.width);
    json.set("height", shot.height);
    json.set("bytes", shot.bytes);
    json.set("truncated", shot.truncated);
    json
}

fn audit(visited: &Visited, audit: &Audit) -> Json {
    let mut json = page("audit", visited);
    json.set("clean", audit.findings.is_empty());
    let mut counts = Json::object([]);
    for (check, count) in &audit.counts {
        counts.set(check, *count);
    }
    json.set("counts", counts);
    let findings = audit.findings.iter().map(|finding| {
        Json::object([
            ("check", finding.check.as_str().into()),
            ("where", finding.location.as_str().into()),
            ("detail", finding.detail.as_str().into()),
        ])
    });
    json.set("findings", findings.collect::<Vec<_>>());
    json
}

fn status(status: &Status, state_dir: &Path) -> Json {
    let running = status.running.as_ref();
    let mut json = answer("status", true);
    json.set(
        "state",
        if running.is_some() {
            "running"
        } else {
            "stopped"
        },
    );
    json.set("daemon_pid", running.map(|r| r.daemon_pid));
    json.set("browser_pid", running.map(|r| r.browser_pid));
    json.set("port", running.map(|r| u32::from(r.port)));
    json.set("open_pages", running.map(|r| r.contexts as u64));
    json.set(
        "idle_ttl_seconds",
        running.map(|r| r.idle_limit.as_secs_f64()),
    );
    json.set("idle_left_seconds", running.map(|r| r.idle_left.as_secs()));
    json.set("uptime_seconds", running.map(|r| r.uptime.as_secs()));
    json.set("sandbox", running.map(|r| r.sandbox));
    json.set("browser", running.map(|r| path(&r.browser)));
    json.set("browser_processes", status.processes as u64);
    json.set("memory_bytes", status.memory);
    json.set("state_dir", path(state_dir));
    json
}

fn stop(stopped: Stopped) -> Json {
    let mut json = answer("stop", true);
    json.set("was_running", stopped.was_running);
    json.set("orphans_ended", stopped.orphans as u64);
    json
}

fn config(config: &Config, root: &Path, browser: Result<&PathBuf, &Error>) -> Json {
    fn entry<T>(setting: &Setting<T>, value: impl Into<Json>) -> Json {
        Json::object([
            ("value", value.into()),
            ("source", setting.source.name().into()),
        ])
    }
    let given = config.browser.value.as_deref().map(path);
    let settings = Json::object([
        ("width", entry(&config.width, config.width.value)),
        ("height", entry(&config.height, config.height.value)),
        ("scale", entry(&config.scale, config.scale.value)),
        (
            "timeout",
            entry(&config.timeout, config.timeout.value.as_secs_f64()),
        ),
        (
            "idle_minutes",
            entry(&config.idle, config.idle.value.as_secs_f64() / 60.0),
        ),
        (
            "max_page_height",
            entry(&config.max_page_height, config.max_page_height.value),
        ),
        (
            "allow_remote",
            entry(&config.allow_remote, config.allow_remote.value),
        ),
        ("sandbox", entry(&config.sandbox, config.sandbox.value)),
        ("browser", entry(&config.browser, given)),
        (
            "state_dir",
            entry(&config.state_dir, path(&config.state_dir.value)),
        ),
    ]);
    let mut json = answer("config", true);
    json.set("root", path(root));
    json.set("settings", settings);
    json.set("browser_found", browser.ok().map(|found| path(found)));
    json.set("always_refused", strings(denied_names()));
    json.set("worktree_parents", strings(WORKTREE_PARENTS));
    json.set("user_file", config.user_file.as_deref().map(path));
    let repo_files = config.repo_files.iter().map(|file| path(file));
    json.set("repo_files", repo_files.collect::<Vec<_>>());
    json.set("ignored", strings(&config.ignored));
    json
}
