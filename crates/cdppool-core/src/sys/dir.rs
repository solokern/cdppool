//! A folder as an open handle. What is done through it happens in this folder, even if somebody
//! puts another one, or a link, in its place.

use super::check;
use std::{
    ffi::{CString, OsStr},
    fs::{File, OpenOptions},
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::{Component, Path},
};

const FOLDER: i32 = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
/// Fails if the name is taken, by a file or by a link.
const CREATE: i32 =
    libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;

/// What a name stands for. A link stands for itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Link,
    Other,
}

#[derive(Debug)]
pub(crate) struct Dir(File);

impl Dir {
    /// Opens a folder that must not be a link itself.
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        let file = options.read(true).custom_flags(FOLDER).open(path)?;
        Ok(Self(file))
    }

    /// Goes down one folder at a time, and fails at the first link.
    pub(crate) fn descend(self, path: &Path) -> io::Result<Self> {
        let step = |dir: Self, part| match part {
            Component::Normal(name) => dir.at(name, libc::O_RDONLY | FOLDER).map(Self),
            _ => Err(io::ErrorKind::InvalidInput.into()),
        };
        path.components().try_fold(self, step)
    }

    /// Creates a file that only the owner can read.
    pub(crate) fn create(&self, name: &OsStr) -> io::Result<File> {
        self.at(name, CREATE)
    }

    fn at(&self, name: &OsStr, flags: i32) -> io::Result<File> {
        let name = CString::new(name.as_bytes())?;
        // SAFETY: the name ends with a zero byte. The mode is only used for new files.
        let fd = check(unsafe { libc::openat(self.0.as_raw_fd(), name.as_ptr(), flags, 0o600) })?;
        // SAFETY: the kernel just returned this descriptor, and nobody else knows of it.
        Ok(File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    /// `None` if there is nothing with this name.
    pub(crate) fn kind(&self, name: &OsStr) -> io::Result<Option<Kind>> {
        let name = CString::new(name.as_bytes())?;
        let mut stat = MaybeUninit::<libc::stat>::zeroed();
        let (dir, flags) = (self.0.as_raw_fd(), libc::AT_SYMLINK_NOFOLLOW);
        // SAFETY: the name ends with a zero byte, and `stat` has room for one.
        match check(unsafe { libc::fstatat(dir, name.as_ptr(), stat.as_mut_ptr(), flags) }) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        // SAFETY: the call succeeded, so the kernel has filled it in.
        let mode = unsafe { stat.assume_init() }.st_mode;
        Ok(Some(match mode & libc::S_IFMT {
            libc::S_IFREG => Kind::File,
            libc::S_IFLNK => Kind::Link,
            _ => Kind::Other,
        }))
    }

    /// Moves a file onto another name, atomically. A link in its place is replaced, not followed.
    pub(crate) fn rename(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let (from, to) = (CString::new(from.as_bytes())?, CString::new(to.as_bytes())?);
        let dir = self.0.as_raw_fd();
        // SAFETY: both names end with a zero byte.
        check(unsafe { libc::renameat(dir, from.as_ptr(), dir, to.as_ptr()) })?;
        Ok(())
    }

    pub(crate) fn remove(&self, name: &OsStr) -> io::Result<()> {
        let name = CString::new(name.as_bytes())?;
        // SAFETY: the name ends with a zero byte.
        check(unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), 0) })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{MetadataExt, symlink},
    };

    #[test]
    fn links_are_not_followed() {
        let scratch = tempfile::tempdir().unwrap();
        let top = scratch.path();
        fs::create_dir_all(top.join("a/b")).unwrap();
        fs::write(top.join("a/b/file"), "x").unwrap();
        symlink(top.join("a"), top.join("link")).unwrap();
        assert!(Dir::open(&top.join("link")).is_err());
        let open = || Dir::open(top).unwrap();
        assert!(open().descend(Path::new("link/b")).is_err());
        assert!(open().descend(Path::new("a/../a")).is_err());
        assert!(open().descend(Path::new("a/b/file")).is_err());
        assert_eq!(open().kind("link".as_ref()).unwrap(), Some(Kind::Link));
        assert_eq!(open().kind("a".as_ref()).unwrap(), Some(Kind::Other));
        assert_eq!(open().kind("nope".as_ref()).unwrap(), None);
        let inner = open().descend(Path::new("a/b")).unwrap();
        assert_eq!(inner.kind("file".as_ref()).unwrap(), Some(Kind::File));
    }

    #[test]
    fn a_handle_stays_with_its_folder() {
        let scratch = tempfile::tempdir().unwrap();
        let (real, moved) = (scratch.path().join("real"), scratch.path().join("moved"));
        let decoy = scratch.path().join("decoy");
        fs::create_dir(&real).unwrap();
        fs::create_dir(&decoy).unwrap();
        let dir = Dir::open(&real).unwrap();
        fs::rename(&real, &moved).unwrap();
        symlink(&decoy, &real).unwrap();
        dir.create("new".as_ref()).unwrap();
        assert!(dir.create("new".as_ref()).is_err(), "the name is taken");
        dir.rename("new".as_ref(), "final".as_ref()).unwrap();
        assert_eq!(fs::read_dir(&decoy).unwrap().count(), 0);
        let mode = fs::metadata(moved.join("final")).unwrap().mode();
        assert_eq!(mode & 0o777, 0o600);
        dir.remove("final".as_ref()).unwrap();
        assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
    }
}
