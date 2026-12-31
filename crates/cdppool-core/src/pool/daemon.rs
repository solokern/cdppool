//! The daemon: owns one browser, sleeps until nobody needs it any more, and ends it.
//!
//! It is not part of any conversation with the browser, so it costs next to nothing and cannot slow
//! anybody down. It exists because a browser has to be somebody's child: only a parent can keep the
//! number of a process from being reused until everything is cleaned up.

#![forbid(unsafe_code)]

use super::{
    reap,
    record::{Record, millis},
    state::{Lock, Mode, State},
};
use crate::{
    Error, Result,
    browser::{self, Launched},
    sys::{self, Group, Identity},
};
use std::{
    ffi::OsString,
    io::Read,
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// How long running commands may go on after a request to stop.
const DRAIN: Duration = Duration::from_secs(5);
/// How long the browser gets to end by itself.
const GRACE: Duration = Duration::from_secs(3);
/// How soon to look again if the pool is idle, but a command still runs.
const RECHECK: Duration = Duration::from_millis(500);

/// What the daemon needs to know. Travels as four arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Options {
    pub(super) state_dir: PathBuf,
    pub(super) browser: PathBuf,
    pub(super) idle: Duration,
    pub(super) has_sandbox: bool,
}

impl IntoIterator for Options {
    type Item = OsString;
    type IntoIter = std::array::IntoIter<OsString, 4>;

    fn into_iter(self) -> Self::IntoIter {
        let sandbox = if self.has_sandbox { "sandbox" } else { "none" };
        [
            self.state_dir.into(),
            self.browser.into(),
            millis(self.idle).to_string().into(),
            sandbox.into(),
        ]
        .into_iter()
    }
}

impl Options {
    fn parse(arguments: Vec<OsString>) -> Option<Self> {
        let [state_dir, browser, idle, sandbox] = arguments.try_into().ok()?;
        Some(Self {
            state_dir: state_dir.into(),
            browser: browser.into(),
            idle: Duration::from_millis(idle.to_str()?.parse().ok()?),
            has_sandbox: sandbox != "none",
        })
    }
}

enum Event {
    /// Somebody wants the daemon to end.
    Stop,
    /// The browser has ended.
    Gone,
}

/// Runs the daemon until the pool is idle, stopped or broken. Pass on the arguments that follow
/// [`DAEMON_COMMAND`](super::DAEMON_COMMAND).
///
/// This takes over the whole process: it leaves the session, closes all descriptors above 2 and
/// handles signals. Call it first thing in `main`, and exit when it returns.
///
/// # Errors
///
/// [`Error::Browser`] if the browser does not start, or if there is a daemon already.
pub fn run_daemon(arguments: Vec<OsString>) -> Result<()> {
    sys::detach();
    let options = Options::parse(arguments)
        .ok_or_else(|| Error::invalid("this command is for the use of cdppool itself"))?;
    let state = State::open(&options.state_dir)?;
    let lock = state.lock(Lock::Daemon, Mode::Exclusive, Instant::now() + GRACE)?;
    let _alive = lock.ok_or_else(|| Error::browser("there is a daemon already"))?;
    reap::reap(&state)?;
    let (events, inbox) = mpsc::channel();
    forward_signals(events.clone())?;
    let profile = state.new_profile()?;
    // Checked again, because this process may have been started by something else.
    let result = browser::find_browser(Some(&options.browser))
        .and_then(|program| browser::launch(&program, &profile, options.has_sandbox))
        .and_then(|browser| serve(&state, &options, browser, &events, &inbox));
    // Also ends a helper that has left the group of the browser, and removes the profile.
    result.and(reap::reap(&state).map(drop))
}

/// From the first moment of the browser to its last.
fn serve(
    state: &State,
    options: &Options,
    browser: Launched,
    events: &Sender<Event>,
    inbox: &Receiver<Event>,
) -> Result<()> {
    let result = watch(&browser, events.clone())
        .and_then(|()| announce(state, options, &browser))
        .map(|()| supervise(state, options.idle, inbox));
    // From here on, new commands wait for the next browser instead of joining this one.
    state.retract();
    let _asleep = match &result {
        // Commands that already run may finish.
        Ok(End::Stopped) => state.lock(Lock::Use, Mode::Exclusive, Instant::now() + DRAIN)?,
        _ => None,
    };
    let is_gone = end(browser);
    result?;
    if is_gone {
        Ok(())
    } else {
        Err(Error::browser("the browser does not end"))
    }
}

fn announce(state: &State, options: &Options, browser: &Launched) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    state.touch()?;
    state.publish(&Record {
        daemon: Identity::own().map_err(Error::io("the daemon"))?,
        browser: browser.identity,
        port: browser.port,
        path: browser.path.clone(),
        idle: options.idle,
        has_sandbox: options.has_sandbox,
        started: now.map_or(0, |now| now.as_secs()),
        program: options.browser.clone(),
    })?;
    // Whoever started us has what they need. Nothing more goes to their terminal.
    sys::silence().map_err(Error::io("/dev/null"))
}

fn forward_signals(events: Sender<Event>) -> Result<()> {
    let mut signals = sys::termination().map_err(Error::io("cannot handle signals"))?;
    let forward = move || {
        while signals.read_exact(&mut [0]).is_ok() && events.send(Event::Stop).is_ok() {}
    };
    let thread = thread::Builder::new().spawn(forward);
    thread
        .map(|_| ())
        .map_err(Error::io("cannot start a thread"))
}

/// Reports the end of the browser, and does not collect it.
fn watch(browser: &Launched, events: Sender<Event>) -> Result<()> {
    let pid = browser.child.id();
    let wait = move || {
        let _ = sys::wait_for_exit(pid);
        let _ = events.send(Event::Gone);
    };
    let thread = thread::Builder::new().spawn(wait);
    thread
        .map(|_| ())
        .map_err(Error::io("cannot start a thread"))
}

/// Why the daemon is done.
#[derive(Debug)]
enum End {
    Stopped,
    /// The browser has ended, so there is nothing to wait for.
    Gone,
    /// Nobody used it. Holds the lock that keeps new commands out until everything is cleaned up.
    Idle(#[allow(dead_code, reason = "held until it is dropped")] std::fs::File),
}

/// Sleeps until it is time to end the browser.
fn supervise(state: &State, idle: Duration, inbox: &Receiver<Event>) -> End {
    let mut pause = idle;
    loop {
        match inbox.recv_timeout(pause) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Event::Gone) => return End::Gone,
            Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return End::Stopped,
        }
        let left = || idle.saturating_sub(state.idle_time());
        if left().is_zero() {
            match state.lock(Lock::Use, Mode::Exclusive, Instant::now()) {
                // A command may have come and gone since the first look.
                Ok(Some(lock)) if left().is_zero() => return End::Idle(lock),
                _ => pause = RECHECK,
            }
        } else {
            pause = left().max(Duration::from_millis(20));
        }
    }
}

/// Ends the browser with all its helpers. True if nothing is left.
///
/// The browser is collected last. Until then nobody else can get its number, or that of its group,
/// even if it has ended long ago.
fn end(mut browser: Launched) -> bool {
    let group = Group::led_by(browser.identity);
    group.signal(sys::TERM);
    let is_gone = group.wait_until_empty(GRACE) || group.kill(GRACE);
    if is_gone {
        let _ = browser.child.wait();
    }
    is_gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::process::CommandExt, process::Command};

    fn launched(script: &str) -> Launched {
        let mut command = Command::new("sh");
        let child = command
            .args(["-c", script])
            .process_group(0)
            .spawn()
            .unwrap();
        Launched {
            identity: Identity::of_child(&child).unwrap(),
            child,
            port: 1,
            path: "/".into(),
        }
    }

    #[test]
    fn helpers_do_not_outlive_the_browser() {
        // The browser ends at once and leaves a helper that ignores SIGTERM.
        let browser = launched("(trap '' TERM; sleep 30) & exit 0");
        let (events, inbox) = mpsc::channel();
        watch(&browser, events).unwrap();
        assert!(matches!(inbox.recv(), Ok(Event::Gone)));
        let (identity, group) = (browser.identity, Group::led_by(browser.identity));
        assert!(identity.is_current(), "nobody has collected it yet");
        assert!(group.has_members());
        assert!(end(browser));
        assert!(!identity.is_current());
    }

    #[test]
    fn an_idle_pool_goes_to_sleep_but_not_under_a_command() {
        let scratch = tempfile::tempdir().unwrap();
        let state = State::open(&scratch.path().join("pool")).unwrap();
        let (events, inbox) = mpsc::channel();
        let idle = Duration::from_millis(60);
        state.touch().unwrap();
        let command = state.lock(Lock::Use, Mode::Shared, Instant::now()).unwrap();
        let start = Instant::now();
        thread::scope(|scope| {
            scope.spawn(move || {
                thread::sleep(idle * 4);
                drop(command);
            });
            assert!(matches!(supervise(&state, idle, &inbox), End::Idle(_)));
        });
        assert!(start.elapsed() >= idle * 4, "the command was still running");
        assert!(start.elapsed() < Duration::from_secs(5));
        events.send(Event::Stop).unwrap();
        assert!(matches!(supervise(&state, idle, &inbox), End::Stopped));
        events.send(Event::Gone).unwrap();
        assert!(matches!(supervise(&state, idle, &inbox), End::Gone));
    }

    #[test]
    fn options_survive_the_command_line() {
        let options = Options {
            state_dir: "/a b/c".into(),
            browser: "/d".into(),
            idle: Duration::from_millis(1500),
            has_sandbox: false,
        };
        let arguments: Vec<_> = options.clone().into_iter().collect();
        assert_eq!(Options::parse(arguments.clone()), Some(options));
        assert_eq!(Options::parse(arguments[..3].to_vec()), None);
        assert_eq!(Options::parse(vec!["x".into(); 4]), None);
    }
}
