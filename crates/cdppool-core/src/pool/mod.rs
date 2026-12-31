//! One browser for everybody: joining, starting, looking at and stopping the pool.

#![forbid(unsafe_code)]

mod daemon;
mod reap;
mod record;
mod state;

pub use daemon::run_daemon;

use crate::{
    Error, Result, browser, browser::find_browser, cdp::Connection, json::Json, sys, text::shown,
};
use record::Record;
use state::{Lock, Mode, State};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The first argument of the process that owns the browser. See [`run_daemon`].
pub const DAEMON_COMMAND: &str = "__daemon";

/// How long a browser may take to accept a connection.
const CONNECT: Duration = Duration::from_secs(3);
/// How long the daemon gets to end by itself.
const STOP: Duration = Duration::from_secs(20);
const RETRY: Duration = Duration::from_millis(10);

/// How to reach the pool, and how to start it if it is not there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// The folder that all commands share. It needs an absolute path and is created if necessary.
    pub state_dir: PathBuf,
    /// A program that calls [`run_daemon`] with its other arguments when the first one is
    /// [`DAEMON_COMMAND`]. Usually [`std::env::current_exe`].
    pub daemon: PathBuf,
    /// The browser to start. `None` uses the one that runs, or looks for one, see
    /// [`find_browser`]. A pool that runs another browser than the given one is refused.
    pub browser: Option<PathBuf>,
    /// The browser ends when nobody has used it for this long.
    pub idle: Duration,
    /// False runs the browser without its own sandbox, which some containers require.
    pub sandbox: bool,
}

/// The claim of a running command. The daemon does not end the browser before it is dropped.
pub(crate) struct Lease {
    pub(crate) connection: Connection,
    /// The browser had to be started first.
    pub(crate) is_cold: bool,
    state: State,
    _in_use: File,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.state.touch();
    }
}

impl Lease {
    /// Joins the pool, and starts it if necessary.
    pub(crate) fn take(launch: &Launch, deadline: Instant) -> Result<Self> {
        // Checked in any case, so that the answer does not depend on what already runs.
        let given = launch.browser.as_deref();
        let wanted = given.map(|path| find_browser(Some(path))).transpose()?;
        let state = State::open(&launch.state_dir)?;
        let mut is_cold = false;
        loop {
            let in_use = state.lock(Lock::Use, Mode::Shared, deadline)?;
            let in_use = in_use.ok_or_else(|| Error::timeout("the last browser was stopping"))?;
            if let Some((record, connection)) = join(&state, deadline)? {
                if launch.sandbox && !record.has_sandbox {
                    return Err(Error::refused(
                        "the running browser has no sandbox. Add --no-sandbox to use it, or end it \
                         with `cdppool stop`",
                    ));
                }
                if let Some(wanted) = wanted.filter(|wanted| !record.runs(wanted)) {
                    return Err(Error::refused(format!(
                        "the running browser is {}, not {}. Use that one, or end it with \
                         `cdppool stop`",
                        shown(&record.program),
                        shown(&wanted)
                    )));
                }
                state.touch()?;
                return Ok(Self {
                    connection,
                    is_cold,
                    state,
                    _in_use: in_use,
                });
            }
            drop(in_use);
            start(&state, launch, deadline)?;
            is_cold = true;
        }
    }
}

/// Connects to the browser if there is one. `None` also if it does not answer.
fn join(state: &State, deadline: Instant) -> Result<Option<(Record, Connection)>> {
    let Some(record) = state.record() else {
        return Ok(None);
    };
    // A record without a daemon is from one that was killed.
    if !record.daemon.is_current() || !state.has_daemon()? {
        return Ok(None);
    }
    let deadline = deadline.min(Instant::now() + CONNECT);
    let connection = Connection::open(record.port, &record.path, deadline);
    Ok(connection.ok().map(|connection| (record, connection)))
}

/// Returns once somebody, not necessarily we, has started a browser.
fn start(state: &State, launch: &Launch, deadline: Instant) -> Result<()> {
    let slow = || Error::timeout("the browser was starting");
    let starting = state.lock(Lock::Start, Mode::Exclusive, deadline)?;
    let _starting = starting.ok_or_else(slow)?;
    let mut child = None;
    let mut unreachable_since = None;
    loop {
        if join(state, deadline)?.is_some() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            // The daemon goes on. The next command finds a browser that is ready, or it ends by
            // itself because nobody uses it.
            return Err(slow());
        }
        if let Some(child) = &mut child {
            fail_if_ended(child)?;
        } else if !state.has_daemon()? {
            child = Some(spawn_daemon(launch)?);
        } else if let Some(record) = state.record() {
            // It says that there is a browser, but nobody answers.
            let since = *unreachable_since.get_or_insert_with(Instant::now);
            if since.elapsed() > CONNECT {
                end_daemon(state, &record, deadline)?;
                unreachable_since = None;
            }
        }
        thread::sleep(RETRY);
    }
}

fn spawn_daemon(launch: &Launch) -> Result<Child> {
    let browser = find_browser(launch.browser.as_deref())?;
    Command::new(&launch.daemon)
        .arg(DAEMON_COMMAND)
        .args(daemon::Options {
            state_dir: launch.state_dir.clone(),
            browser,
            idle: launch.idle,
            has_sandbox: launch.sandbox,
        })
        // It outlives this command, so it must not hold on to the secrets in its environment.
        .env_clear()
        .envs(browser::inherited_environment())
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::io("cannot start the daemon"))
}

/// Passes on the last words of a daemon that has ended.
fn fail_if_ended(child: &mut Child) -> Result<()> {
    let status = child.try_wait().map_err(Error::io("the daemon"))?;
    if status.is_none() {
        return Ok(());
    }
    let mut words = String::new();
    if let Some(stderr) = child.stderr.take() {
        let _ = stderr.take(4096).read_to_string(&mut words);
    }
    let words = words.trim().trim_start_matches("cdppool: ");
    Err(Error::browser(if words.is_empty() {
        "the daemon ended before the browser was ready"
    } else {
        words
    }))
}

/// Ends the daemon, and with it the browser. If it does not react, it is killed, and its browser
/// becomes an orphan that [`reap::reap`] takes care of.
fn end_daemon(state: &State, record: &Record, deadline: Instant) -> Result<()> {
    let is_gone =
        |deadline| Ok::<_, Error>(state.lock(Lock::Daemon, Mode::Shared, deadline)?.is_some());
    for signal in [sys::TERM, sys::KILL] {
        if !record.daemon.signal(signal) && !is_gone(Instant::now())? {
            return Err(Error::browser(
                "the daemon in state.json is another process by now. Nothing was signalled",
            ));
        }
        if is_gone(deadline.min(Instant::now() + STOP))? {
            return Ok(());
        }
    }
    Err(Error::browser("the daemon does not end"))
}

/// What [`stop`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stopped {
    /// False if there was nothing to stop.
    pub was_running: bool,
    /// Browser processes that a killed daemon had left behind.
    pub orphans: usize,
}

/// Ends the browser and the daemon, and everything that is left of earlier ones. Commands that are
/// running get a few seconds to finish.
///
/// # Errors
///
/// [`Error::Browser`] if a process survives.
pub fn stop(state_dir: &Path) -> Result<Stopped> {
    let Some(state) = State::existing(state_dir)? else {
        return Ok(Stopped {
            was_running: false,
            orphans: 0,
        });
    };
    let deadline = Instant::now() + 2 * STOP;
    let starting = state.lock(Lock::Start, Mode::Exclusive, deadline)?;
    let _starting =
        starting.ok_or_else(|| Error::timeout("another command started the browser"))?;
    let mut was_running = false;
    while state.has_daemon()? {
        // Without a record, it is about to start or to end.
        if let Some(record) = state.record() {
            end_daemon(&state, &record, deadline)?;
            was_running = true;
        } else if Instant::now() >= deadline {
            return Err(Error::timeout("the daemon was starting"));
        }
        thread::sleep(RETRY);
    }
    // Nobody can become the daemon while we clean up.
    let lock = state.lock(Lock::Daemon, Mode::Exclusive, deadline)?;
    let _lock = lock.ok_or_else(|| Error::browser("another daemon has just started"))?;
    let orphans = reap::reap(&state)?;
    Ok(Stopped {
        was_running: was_running || orphans > 0,
        orphans,
    })
}

/// What [`status`] found out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// `None` if the pool is stopped.
    pub running: Option<Running>,
    /// Browser processes. More than 0 in a stopped pool means that a daemon was killed. The next
    /// command, or [`stop`], ends them.
    pub processes: usize,
    /// Their memory in bytes. Pages that they share are not counted twice.
    pub memory: u64,
}

/// A pool that is ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    /// The process that owns the browser.
    pub daemon_pid: u32,
    /// The main process of the browser.
    pub browser_pid: u32,
    /// The DevTools port on the loopback interface.
    pub port: u16,
    /// Pages that commands have open right now.
    pub contexts: usize,
    /// The browser ends when nobody has used it for this long.
    pub idle_limit: Duration,
    /// What is left of that.
    pub idle_left: Duration,
    /// Since the browser was started.
    pub uptime: Duration,
    /// False if the browser was started without its sandbox.
    pub sandbox: bool,
    /// The program that runs.
    pub browser: PathBuf,
}

/// Looks at the pool. Starts nothing, creates nothing, and does not keep it awake.
///
/// # Errors
///
/// [`Error::Refused`] if others can write to the state folder.
pub fn status(state_dir: &Path) -> Result<Status> {
    let Some(state) = State::existing(state_dir)? else {
        return Ok(Status {
            running: None,
            processes: 0,
            memory: 0,
        });
    };
    let processes = browser::belonging_to(&state.profile()).map_err(Error::io("processes"))?;
    let deadline = Instant::now() + CONNECT;
    let running = match join(&state, deadline)? {
        Some((record, mut connection)) => {
            let none = Json::object([]);
            let contexts = connection.call("Target.getBrowserContexts", none, deadline)?;
            Some(describe(
                &state,
                record,
                contexts.list("browserContextIds").len(),
            ))
        }
        None => None,
    };
    Ok(Status {
        running,
        processes: processes.len(),
        memory: processes.iter().map(|p| sys::memory(p.pid)).sum(),
    })
}

fn describe(state: &State, record: Record, contexts: usize) -> Running {
    let idle = if contexts > 0 {
        Duration::ZERO
    } else {
        state.idle_time()
    };
    let started = UNIX_EPOCH + Duration::from_secs(record.started);
    Running {
        daemon_pid: record.daemon.pid.unsigned_abs(),
        browser_pid: record.browser.pid.unsigned_abs(),
        port: record.port,
        contexts,
        idle_limit: record.idle,
        idle_left: record.idle.saturating_sub(idle),
        uptime: SystemTime::now()
            .duration_since(started)
            .unwrap_or_default(),
        sandbox: record.has_sandbox,
        browser: record.program,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::Identity;

    #[test]
    fn a_reused_daemon_id_is_not_signalled() {
        let scratch = tempfile::tempdir().unwrap();
        let state = State::open(&scratch.path().join("pool")).unwrap();
        let mut bystander = Command::new("sleep").arg("30").spawn().unwrap();
        let real = Identity::of_child(&bystander).unwrap();
        let mut record = Record::sample();
        record.daemon = Identity {
            start: real.start - 1,
            ..real
        };
        state.publish(&record).unwrap();
        // Some daemon is alive, but not the one in the record.
        let held = state
            .lock(Lock::Daemon, Mode::Exclusive, Instant::now())
            .unwrap();
        assert!(join(&state, Instant::now() + CONNECT).unwrap().is_none());
        let start = Instant::now();
        let error = end_daemon(&state, &record, start + STOP).unwrap_err();
        assert!(error.to_string().contains("Nothing was signalled"));
        assert!(start.elapsed() < Duration::from_secs(2));
        drop(held);
        // Other tests start programs. Until such a program runs, it has a copy of the lock.
        while state.has_daemon().unwrap() {
            thread::sleep(RETRY);
        }
        end_daemon(&state, &record, start + STOP).unwrap();
        assert!(bystander.try_wait().unwrap().is_none(), "it survived");
        bystander.kill().unwrap();
        bystander.wait().unwrap();
    }

    #[test]
    fn nothing_is_created_by_looking() {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path().join("pool");
        assert_eq!(status(&dir).unwrap().running, None);
        assert!(!stop(&dir).unwrap().was_running);
        assert!(!dir.exists());
    }

    #[test]
    fn a_daemon_that_fails_is_quoted() {
        let mut child = Command::new("sh")
            .args(["-c", "echo 'cdppool: no luck' >&2; exit 2"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let error = loop {
            match fail_if_ended(&mut child) {
                Ok(()) => thread::sleep(RETRY),
                Err(error) => break error,
            }
        };
        assert_eq!(
            (error.code(), error.to_string().as_str()),
            ("browser", "no luck")
        );
    }
}
