//! A home folder, a site and a pool for one test alone, so that the browser of the user is never
//! touched. At the end, the pool is stopped, and the test fails if a process is left.
#![allow(
    dead_code,
    unreachable_pub,
    unused_imports,
    clippy::unwrap_used,
    clippy::panic,
    clippy::print_stderr,
    reason = "tests, and each binary uses its own part"
)]

mod server;
pub use server::Server;

use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

/// Browsers that may run at the same time. More would make the tests slower, not faster.
static FREE: Mutex<usize> = Mutex::new(2);
static CHANGED: Condvar = Condvar::new();

pub struct Lab {
    folder: tempfile::TempDir,
    /// `$HOME`.
    pub home: PathBuf,
    /// The current folder of all commands.
    pub site: PathBuf,
    has_browser: bool,
}

impl Lab {
    /// For tests that need no browser.
    pub fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let top = folder.path().canonicalize().unwrap();
        let (home, site) = (top.join("home"), top.join("site"));
        fs::create_dir(&home).unwrap();
        fs::create_dir(&site).unwrap();
        let lab = Self {
            folder,
            home,
            site,
            has_browser: false,
        };
        if std::env::var_os("CDPPOOL_TEST_NO_SANDBOX").is_some() {
            lab.user_config("sandbox = false");
        }
        lab
    }

    /// For tests with a browser. `None` if there is none on this computer. In CI,
    /// `CDPPOOL_REQUIRE_BROWSER` turns that into a failure, so that nothing is skipped in silence.
    /// A workflow cannot leave out a variable for one entry of a matrix, so an empty one is none.
    pub fn with_browser() -> Option<Self> {
        let mut lab = Self::new();
        if lab.line("config --show --json").expect(0).json()["browser_found"].is_null() {
            let is_required = std::env::var_os("CDPPOOL_REQUIRE_BROWSER");
            let is_required = is_required.is_some_and(|value| !value.is_empty());
            assert!(!is_required, "there is no browser");
            eprintln!("skipped: there is no browser");
            return None;
        }
        let free = FREE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let free = CHANGED.wait_while(free, |free| *free == 0);
        *free.unwrap_or_else(std::sync::PoisonError::into_inner) -= 1;
        lab.has_browser = true;
        Some(lab)
    }

    pub fn state_dir(&self) -> PathBuf {
        self.home.join(if cfg!(target_os = "macos") {
            "Library/Caches/cdppool"
        } else {
            ".cache/cdppool"
        })
    }

    /// Writes a file of the site, or somewhere else with `../`.
    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.site.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    pub fn user_config(&self, text: &str) -> PathBuf {
        let folder = self.home.join(".config/cdppool");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.toml");
        fs::write(&path, text).unwrap();
        path
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cdppool"));
        command.args(args).current_dir(&self.site);
        command.env("HOME", &self.home);
        command
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_CACHE_HOME");
        command
    }

    pub fn run(&self, args: &[&str]) -> Run {
        let output = self.command(args).stdin(Stdio::null()).output();
        Run::new(output.unwrap(), args)
    }

    /// Runs a line without quotes in it.
    pub fn line(&self, line: &str) -> Run {
        self.run(&line.split_whitespace().collect::<Vec<_>>())
    }

    pub fn spawn(&self, args: &[&str]) -> Child {
        let mut command = self.command(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command.spawn().unwrap()
    }

    /// The value of a script in a page.
    pub fn eval(&self, page: &str, js: &str) -> Value {
        let run = self.run(&["eval", page, "--js", js, "--json"]);
        run.expect(0).json()["value"].take()
    }

    pub fn status(&self) -> Value {
        self.line("status --json").expect(0).json()
    }

    /// The ids of all processes that have the profile of this pool in their arguments. Asks the
    /// system, not cdppool.
    pub fn processes(&self) -> Vec<u32> {
        let profile = self.state_dir().join("profile").display().to_string();
        let mut found = Vec::new();
        for (pid, line) in process_list() {
            if line.contains(&profile) {
                found.push(pid);
            }
        }
        found
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        if !self.has_browser {
            return;
        }
        let stop = self.line("stop --json");
        let left = self.processes();
        *FREE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
        CHANGED.notify_one();
        if !std::thread::panicking() {
            assert_eq!(stop.code, 0, "{stop:?}");
            assert!(left.is_empty(), "left behind: {left:?}");
        }
    }
}

#[cfg(target_os = "linux")]
fn process_list() -> Vec<(u32, String)> {
    let entries = fs::read_dir("/proc").unwrap().flatten();
    let of = |entry: fs::DirEntry| {
        let pid = entry.file_name().to_str()?.parse().ok()?;
        let line = fs::read(entry.path().join("cmdline")).ok()?;
        Some((pid, String::from_utf8_lossy(&line).replace('\0', " ")))
    };
    entries.filter_map(of).collect()
}

#[cfg(not(target_os = "linux"))]
fn process_list() -> Vec<(u32, String)> {
    let mut ps = Command::new("/bin/ps");
    let output = ps.args(["-axww", "-o", "pid=,command="]).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let of = |line: &str| {
        let (pid, line) = line.trim_start().split_once(' ')?;
        Some((pid.parse().ok()?, line.to_owned()))
    };
    text.lines().filter_map(of).collect()
}

/// Kills a process without any chance to clean up.
pub fn kill(pid: &Value) {
    signal(pid, "KILL");
}

pub fn signal(pid: &Value, name: &str) {
    let pid = pid.to_string();
    let kill = Command::new("kill").args(["-s", name, &pid]).status();
    assert!(kill.unwrap().success());
}

pub fn wait_until(what: &str, mut is_done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_done() {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Width and height of a PNG that is complete.
pub fn png_size(path: impl AsRef<Path>) -> (u32, u32) {
    let png = fs::read(path).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n") && png.ends_with(b"IEND\xaeB`\x82"));
    let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    (number(16), number(20))
}

/// What a command has said.
#[derive(Debug)]
pub struct Run {
    args: String,
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Run {
    pub fn new(output: Output, args: &[&str]) -> Self {
        Self {
            args: args.join(" "),
            code: output.status.code().unwrap_or(-1),
            out: String::from_utf8(output.stdout).unwrap(),
            err: String::from_utf8(output.stderr).unwrap(),
        }
    }

    pub fn of(child: Child) -> Self {
        Self::new(child.wait_with_output().unwrap(), &["(spawned)"])
    }

    #[track_caller]
    pub fn expect(self, code: i32) -> Self {
        assert_eq!(self.code, code, "{self:?}");
        self
    }

    #[track_caller]
    pub fn json(&self) -> Value {
        assert_eq!(self.out.lines().count(), 1, "{self:?}");
        serde_json::from_str(&self.out).unwrap()
    }
}
