//! Opens files that somebody else may have put there.

#![forbid(unsafe_code)]

use crate::{Error, Result, shown, sys::NO_SURPRISES};
use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

/// Opens a regular file outside of any [`Workspace`](crate::Workspace), such as a configuration
/// file. `None` if there is nothing with this name. A link, a folder or a pipe is refused, and none
/// of them is ever waited for.
///
/// # Errors
///
/// [`Error::Refused`] for anything but a regular file, [`Error::Io`] if it cannot be opened.
pub fn open_regular(path: &Path) -> Result<Option<File>> {
    let refused = |what| Err(Error::refused(format!("{} is {what}", shown(path))));
    let mut options = OpenOptions::new();
    match options.read(true).custom_flags(NO_SURPRISES).open(path) {
        Ok(file) if file.metadata().map_err(Error::path(path))?.is_file() => Ok(Some(file)),
        Ok(_) => refused("not a regular file"),
        Err(error) => match fs::symlink_metadata(path) {
            // Systems disagree on the error for a link, so the name itself decides.
            Ok(meta) if meta.is_symlink() => refused("a symbolic link"),
            Err(_) if error.kind() == ErrorKind::NotFound => Ok(None),
            _ => Err(Error::path(path)(error)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn only_regular_files_are_opened() {
        let scratch = tempfile::tempdir().unwrap();
        let path = |name| scratch.path().join(name);
        fs::write(path("file"), "x").unwrap();
        symlink("file", path("link")).unwrap();
        symlink("missing", path("broken")).unwrap();
        let fifo = std::process::Command::new("mkfifo")
            .arg(path("pipe"))
            .status();
        assert!(fifo.unwrap().success());
        assert!(open_regular(&path("file")).unwrap().is_some());
        assert!(open_regular(&path("missing")).unwrap().is_none());
        for name in ["link", "broken", "pipe", "."] {
            let error = open_regular(&path(name)).unwrap_err();
            assert_eq!(error.code(), "refused", "{name}");
        }
    }
}
