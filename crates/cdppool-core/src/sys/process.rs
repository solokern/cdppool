//! Processes and groups that cannot be mistaken for others.
//!
//! The kernel reuses process ids. So a signal is only sent to an id whose start time is still the
//! one that was noted when the process was known to be ours.

use super::{check, platform};
use libc::c_int;
use std::{
    fs::File,
    io,
    mem::MaybeUninit,
    os::fd::AsRawFd,
    process::Child,
    thread,
    time::{Duration, Instant},
};

pub(crate) const TERM: c_int = libc::SIGTERM;
pub(crate) const KILL: c_int = libc::SIGKILL;

/// One process: its id, and when it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) pid: i32,
    /// Mach time on macOS, clock ticks since boot on Linux.
    pub(crate) start: u64,
}

impl Identity {
    /// The process that has this id right now. Also finds one that has ended but was not collected
    /// by its parent, because that still occupies the id.
    ///
    /// `None` for ids that `kill` would read as "my own group" or "every process".
    pub(crate) fn of(pid: i32) -> Option<Self> {
        let start = platform::start_time(pid).filter(|_| pid > 1)?;
        Some(Self { pid, start })
    }

    pub(crate) fn of_child(child: &Child) -> io::Result<Self> {
        let pid = i32::try_from(child.id()).ok();
        pid.and_then(Self::of)
            .ok_or_else(|| io::Error::other("the start time of a process is not known"))
    }

    pub(crate) fn own() -> io::Result<Self> {
        let pid = i32::try_from(std::process::id()).ok();
        pid.and_then(Self::of)
            .ok_or_else(|| io::Error::other("the start time of this process is not known"))
    }

    /// False once the id belongs to nobody, or to somebody else.
    pub(crate) fn is_current(self) -> bool {
        Self::of(self.pid) == Some(self)
    }

    /// Signals the process if it is still the same one. True if the signal was sent.
    pub(crate) fn signal(self, signal: c_int) -> bool {
        // SAFETY: `kill` takes plain integers and has no memory effects. `of` never returns an id
        // below 2, so this is exactly one process.
        self.is_current() && unsafe { libc::kill(self.pid, signal) } == 0
    }
}

/// The process group that a child leads.
///
/// Only valid while that child has not been collected: until then its number, which is also that
/// of the group, cannot belong to anybody else.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Group(Identity);

impl Group {
    /// The group of a child that was started with `process_group(0)`.
    pub(crate) const fn led_by(leader: Identity) -> Self {
        Self(leader)
    }

    /// Signals every member. True if there was one that could be signalled.
    pub(crate) fn signal(self, signal: c_int) -> bool {
        // SAFETY: as in `Identity::signal`. The negated id names exactly one group.
        self.0.is_current() && unsafe { libc::kill(-self.0.pid, signal) } == 0
    }

    /// True while a member still runs. Members that have ended but were not collected, such as the
    /// leader, do not count.
    pub(crate) fn has_members(self) -> bool {
        // Signal 0 only asks. macOS refuses it when nobody but zombies would get it, Linux does not.
        self.signal(0) && platform::is_alive_group(self.0.pid)
    }

    /// Waits for the group to become empty. False if that takes longer than `limit`.
    pub(crate) fn wait_until_empty(self, limit: Duration) -> bool {
        let start = Instant::now();
        while self.has_members() {
            if start.elapsed() >= limit {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// Ends every member at once. False if one is left after `limit`.
    pub(crate) fn kill(self, limit: Duration) -> bool {
        let start = Instant::now();
        loop {
            self.signal(KILL);
            // Again if necessary, because a process that is just being forked can miss a signal.
            if self.wait_until_empty(Duration::from_millis(100)) {
                return true;
            }
            if start.elapsed() >= limit {
                return false;
            }
        }
    }
}

/// Blocks until a child ends, and leaves it uncollected so that its number stays taken.
pub(crate) fn wait_for_exit(child: u32) -> io::Result<()> {
    loop {
        let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
        let options = libc::WEXITED | libc::WNOWAIT;
        // SAFETY: `info` has room for one `siginfo_t`. The other arguments are plain integers.
        match check(unsafe { libc::waitid(libc::P_PID, child, info.as_mut_ptr(), options) }) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            other => return other.map(|_| ()),
        }
    }
}

/// Leaves the session of the caller, and closes what it may have leaked into this process, so that
/// nobody waits for a pipe that a background process still holds.
///
/// Call this first: every descriptor above 2 is closed, whoever owns it.
pub(crate) fn detach() {
    // SAFETY: takes nothing. It fails if this process already leads a session, which is fine.
    let _ = unsafe { libc::setsid() };
    for descriptor in 3..1024 {
        // SAFETY: nothing in this process has opened a descriptor yet, as the caller promises.
        let _ = unsafe { libc::close(descriptor) };
    }
}

/// Points stdout and stderr to `/dev/null`, so that this process outlives the pipes it began with.
pub(crate) fn silence() -> io::Result<()> {
    let null = File::options().write(true).open("/dev/null")?;
    for descriptor in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: takes two descriptors, and the first one is open.
        check(unsafe { libc::dup2(null.as_raw_fd(), descriptor) })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::process::CommandExt, process::Command};

    fn sleeper() -> Child {
        let mut command = Command::new("sleep");
        command.arg("30").process_group(0).spawn().unwrap()
    }

    #[test]
    fn dangerous_targets_do_not_exist() {
        for pid in [i32::MIN, -1, 0, 1] {
            assert_eq!(Identity::of(pid), None, "{pid}");
        }
        assert!(Identity::own().unwrap().is_current());
    }

    #[test]
    fn a_reused_id_is_never_signalled() {
        let mut child = sleeper();
        let real = Identity::of_child(&child).unwrap();
        for start in [real.start - 1, real.start + 1, 0] {
            let other = Identity { start, ..real };
            assert!(!other.is_current());
            assert!(!other.signal(KILL));
            assert!(!Group::led_by(other).signal(KILL));
        }
        assert!(child.try_wait().unwrap().is_none(), "it survived");

        assert!(real.signal(KILL));
        wait_for_exit(child.id()).unwrap();
        // It has ended, but its number is still taken.
        assert!(real.is_current());
        child.wait().unwrap();
        assert!(!real.is_current());
        assert!(!real.signal(0));
    }

    #[test]
    fn a_group_outlives_its_leader() {
        // The leader ends at once and leaves a helper behind.
        let mut child = Command::new("sh")
            .args(["-c", "sleep 30 & exit 0"])
            .process_group(0)
            .spawn()
            .unwrap();
        let group = Group::led_by(Identity::of_child(&child).unwrap());
        wait_for_exit(child.id()).unwrap();
        assert!(group.has_members());
        assert!(!group.wait_until_empty(Duration::from_millis(30)));
        assert!(group.signal(KILL));
        assert!(group.wait_until_empty(Duration::from_secs(5)));
        child.wait().unwrap();
        assert!(!group.signal(KILL), "its number may be somebody else's now");
    }

    #[test]
    fn processes_are_described() {
        let mut child = Command::new("sleep").arg("31").spawn().unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        // The child runs this test program until its `exec`.
        let start = Instant::now();
        while platform::arguments(pid).is_none_or(|a| a.last().is_none_or(|last| last != "31")) {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(platform::arguments(pid).unwrap().len(), 2);
        assert!(platform::executable(pid).unwrap().is_absolute());
        assert!(platform::own_processes().unwrap().contains(&pid));
        assert!(platform::memory(pid) > 0);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!platform::own_processes().unwrap().contains(&pid));
        assert_eq!(platform::arguments(pid), None);
    }
}
