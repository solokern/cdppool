//! The private folder that all commands share, and the locks in it.
//!
//! | File | What |
//! | --- | --- |
//! | `daemon.lock` | Held by the daemon for as long as it lives |
//! | `use.lock` | Shared by the commands that use the browser. The daemon takes it to go to sleep |
//! | `start.lock` | Held by whoever starts or stops the pool |
//! | `state.json` | Where the browser is, while it can be used |
//! | `last_used` | Its time says when the last command began or ended |
//! | `profile` | The profile of the browser. Thrown away with it |
//!
//! The locks are those of the kernel (flock), so none of them outlives its process.

#![forbid(unsafe_code)]

use super::record::Record;
use crate::{Error, Result, json::Json, sys, text::shown};
use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime},
};

const RECORD: &str = "state.json";
const LAST_USED: &str = "last_used";
const PROFILE: &str = "profile";
/// How often a lock that somebody else holds is tried again.
const RETRY: Duration = Duration::from_millis(10);

/// See the table at the top of this file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lock {
    Daemon,
    Use,
    Start,
}

impl Lock {
    const fn file(self) -> &'static str {
        match self {
            Self::Daemon => "daemon.lock",
            Self::Use => "use.lock",
            Self::Start => "start.lock",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Shared,
    Exclusive,
}

#[derive(Debug)]
pub(super) struct State {
    dir: PathBuf,
}

impl State {
    /// Opens the folder, and creates it if necessary.
    pub(super) fn open(dir: &Path) -> Result<Self> {
        if !dir.is_absolute() {
            return Err(Error::refused("the state folder needs an absolute path"));
        }
        let create = || {
            if let Some(parent) = dir.parent() {
                DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)?;
            }
            create_private(dir)
        };
        create().map_err(Error::path(dir))?;
        let state = Self::check(dir)?;
        // The profile in this folder will be deleted. So it must not be a folder that somebody
        // uses for something else, and the first lock marks it as ours.
        if !dir.join(Lock::Daemon.file()).exists() {
            let is_noise = |name: &io::Result<fs::DirEntry>| {
                name.as_ref()
                    .is_ok_and(|entry| entry.file_name() == ".DS_Store")
            };
            let mut entries = fs::read_dir(dir).map_err(Error::path(dir))?;
            // Another command may have put its lock there a moment ago.
            let is_taken =
                !entries.all(|e| is_noise(&e)) && !dir.join(Lock::Daemon.file()).exists();
            if is_taken {
                return Err(Error::refused(format!(
                    "{} has other files in it. The state needs a folder of its own",
                    shown(dir)
                )));
            }
            state.file(Lock::Daemon.file()).map_err(Error::path(dir))?;
        }
        Ok(state)
    }

    /// `None` if there is no such folder. Creates nothing.
    pub(super) fn existing(dir: &Path) -> Result<Option<Self>> {
        if dir.symlink_metadata().is_err() {
            return Ok(None);
        }
        Self::check(dir).map(Some)
    }

    /// Whoever can write to this folder can make us talk to a browser of theirs.
    fn check(dir: &Path) -> Result<Self> {
        let meta = fs::symlink_metadata(dir).map_err(Error::path(dir))?;
        if !meta.is_dir() || meta.uid() != sys::user_id() || meta.mode() & 0o077 != 0 {
            return Err(Error::refused(format!(
                "{} has to be a folder that only you can enter (chmod 700)",
                shown(dir)
            )));
        }
        Ok(Self {
            dir: dir.to_owned(),
        })
    }

    pub(super) fn profile(&self) -> PathBuf {
        self.dir.join(PROFILE)
    }

    /// An empty profile. What is left of an old one is removed.
    pub(super) fn new_profile(&self) -> Result<PathBuf> {
        self.remove_profile()?;
        let path = self.profile();
        create_private(&path).map_err(Error::path(&path))?;
        Ok(path)
    }

    pub(super) fn remove_profile(&self) -> Result<()> {
        let path = self.profile();
        let mut tries = 5;
        loop {
            // This removes links, and does not follow them.
            match fs::remove_dir_all(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                // A helper that is about to end may still write one last file.
                Err(_) if tries > 0 => tries -= 1,
                other => return other.map_err(Error::path(&path)),
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn file(&self, name: &str) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(sys::NO_SURPRISES)
            .open(self.dir.join(name))?;
        verified(file)
    }

    /// Takes a lock, or returns `None` if somebody else still has it at the deadline.
    pub(super) fn lock(&self, lock: Lock, mode: Mode, deadline: Instant) -> Result<Option<File>> {
        let error = || Error::path(&self.dir);
        let file = self.file(lock.file()).map_err(error())?;
        loop {
            let result = match mode {
                Mode::Shared => file.try_lock_shared(),
                Mode::Exclusive => file.try_lock(),
            };
            match result {
                Ok(()) => return Ok(Some(file)),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(RETRY),
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(TryLockError::Error(e)) => return Err(error()(e)),
            }
        }
    }

    /// True while a daemon lives, also while it starts or stops.
    pub(super) fn has_daemon(&self) -> Result<bool> {
        let lock = self.lock(Lock::Daemon, Mode::Shared, Instant::now())?;
        Ok(lock.is_none())
    }

    /// Notes that the pool is in use now.
    pub(super) fn touch(&self) -> Result<()> {
        let touched = self
            .file(LAST_USED)
            .and_then(|file| file.set_modified(SystemTime::now()));
        touched.map_err(Error::path(&self.dir))
    }

    /// How long nobody has used the pool.
    pub(super) fn idle_time(&self) -> Duration {
        let modified = self.file(LAST_USED).and_then(|f| f.metadata()?.modified());
        // If the clock was set back, or cannot be read, the pool counts as just used.
        modified.map_or(Duration::ZERO, |time| time.elapsed().unwrap_or_default())
    }

    /// Lets everybody know where the browser is.
    pub(super) fn publish(&self, record: &Record) -> Result<()> {
        let temporary = format!("{RECORD}.new");
        let write = || {
            let mut file = self.file(&temporary)?;
            file.set_len(0)?;
            file.write_all(record.to_json().to_string().as_bytes())?;
            fs::rename(self.dir.join(&temporary), self.dir.join(RECORD))
        };
        write().map_err(Error::path(&self.dir))
    }

    pub(super) fn retract(&self) {
        let _ = fs::remove_file(self.dir.join(RECORD));
    }

    /// Where the browser is, if somebody has published that. Never creates the file, or a daemon
    /// that is just retracting it would leave an empty one.
    pub(super) fn record(&self) -> Option<Record> {
        let mut options = OpenOptions::new();
        let options = options.read(true).custom_flags(sys::NO_SURPRISES);
        let file = verified(options.open(self.dir.join(RECORD)).ok()?).ok()?;
        let mut text = String::new();
        file.take(16 << 10).read_to_string(&mut text).ok()?;
        Record::from_json(&Json::parse(&text)?)
    }
}

/// A file that somebody else owns or can write to cannot be trusted.
fn verified(file: File) -> io::Result<File> {
    let meta = file.metadata()?;
    let is_safe = meta.is_file()
        && meta.uid() == sys::user_id()
        && meta.nlink() == 1
        && meta.mode() & 0o077 == 0;
    if is_safe {
        Ok(file)
    } else {
        Err(io::Error::other(
            "a file in it does not belong to you alone",
        ))
    }
}

/// Creates a folder that only the owner can enter. One that exists is left as it is.
fn create_private(path: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn lab() -> (tempfile::TempDir, State) {
        let scratch = tempfile::tempdir().unwrap();
        let state = State::open(&scratch.path().join("a/pool")).unwrap();
        (scratch, state)
    }

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_record_is_published_and_retracted() {
        let (_scratch, state) = lab();
        assert_eq!(state.record(), None);
        let record = Record::sample();
        state.publish(&record).unwrap();
        assert_eq!(state.record(), Some(record));
        let path = state.dir.join(RECORD);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        fs::write(&path, "{}").unwrap();
        assert_eq!(state.record(), None);
        state.retract();
        assert_eq!(state.record(), None);
        assert!(!path.exists(), "reading must not create it");
        symlink("/etc/hosts", &path).unwrap();
        assert_eq!(state.record(), None);
    }

    #[test]
    fn readers_and_writers_race_without_harm() {
        let (_scratch, state) = lab();
        thread::scope(|scope| {
            let writer = scope.spawn(|| {
                for _ in 0..300 {
                    state.publish(&Record::sample()).unwrap();
                    state.retract();
                }
            });
            while !writer.is_finished() {
                assert!(state.record().is_none_or(|r| r == Record::sample()));
            }
        });
        assert!(!state.dir.join(RECORD).exists());
    }

    #[test]
    fn commands_keep_the_daemon_awake() {
        let (_scratch, state) = lab();
        let take = |lock, mode| state.lock(lock, mode, Instant::now()).unwrap();
        // Other tests start programs. Until such a program runs, it has a copy of our locks.
        let patiently = |lock, mode| {
            let deadline = Instant::now() + Duration::from_secs(5);
            state.lock(lock, mode, deadline).unwrap()
        };
        let one = take(Lock::Use, Mode::Shared).unwrap();
        let two = take(Lock::Use, Mode::Shared).unwrap();
        assert!(take(Lock::Use, Mode::Exclusive).is_none());
        drop((one, two));
        assert!(patiently(Lock::Use, Mode::Exclusive).is_some());
        assert!(!state.has_daemon().unwrap());
        let _daemon = take(Lock::Daemon, Mode::Exclusive).unwrap();
        assert!(state.has_daemon().unwrap());
        state.touch().unwrap();
        assert!(state.idle_time() < Duration::from_secs(5));
    }

    #[test]
    fn what_others_could_change_is_refused() {
        let (scratch, state) = lab();
        let code = |dir: &Path| State::open(dir).unwrap_err().code();
        fs::write(state.dir.join(LAST_USED), "").unwrap();
        chmod(&state.dir.join(LAST_USED), 0o644);
        assert!(state.touch().is_err());
        symlink("/etc/hosts", state.dir.join("use.lock")).unwrap();
        assert!(state.lock(Lock::Use, Mode::Shared, Instant::now()).is_err());
        symlink(&state.dir, scratch.path().join("link")).unwrap();
        assert_eq!(code(&scratch.path().join("link")), "refused");
        chmod(&state.dir, 0o750);
        assert_eq!(code(&state.dir), "refused");
        assert_eq!(code(Path::new("relative")), "refused");
    }

    #[test]
    fn a_folder_with_other_things_in_it_is_left_alone() {
        let scratch = tempfile::tempdir().unwrap();
        chmod(scratch.path(), 0o700);
        assert!(
            State::existing(&scratch.path().join("no"))
                .unwrap()
                .is_none()
        );
        fs::write(scratch.path().join(".DS_Store"), "").unwrap();
        fs::create_dir(scratch.path().join(PROFILE)).unwrap();
        let error = State::open(scratch.path()).unwrap_err();
        assert_eq!(error.code(), "refused");
        assert!(scratch.path().join(PROFILE).exists());
        fs::remove_dir(scratch.path().join(PROFILE)).unwrap();
        let state = State::open(scratch.path()).unwrap();
        state.new_profile().unwrap();
        assert!(State::open(scratch.path()).is_ok(), "now it is ours");
        state.remove_profile().unwrap();
        state.remove_profile().unwrap();
    }
}
