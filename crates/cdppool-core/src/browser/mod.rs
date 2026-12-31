//! The browser: where it is, how it is started, and which processes belong to it.

#![forbid(unsafe_code)]

mod find;
mod launch;
mod processes;

pub use find::find_browser;
pub(crate) use launch::{Launched, inherited_environment, launch};
pub(crate) use processes::belonging_to;

use std::path::Path;

/// Programs that speak the DevTools protocol and may be started, in lowercase.
const PROGRAMS: [&str; 16] = [
    "chrome",
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "google-chrome-beta",
    "google-chrome-unstable",
    "brave",
    "brave-browser",
    "brave-browser-stable",
    "google chrome",
    "google chrome beta",
    "google chrome dev",
    "google chrome canary",
    "google chrome for testing",
    "brave browser",
];

fn lowercase_name(program: &Path) -> String {
    let name = program.file_name().unwrap_or_default();
    name.to_string_lossy().to_ascii_lowercase()
}
