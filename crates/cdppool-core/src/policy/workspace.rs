//! The folder that local pages come from and that screenshots go to.

#![forbid(unsafe_code)]

use super::{
    Kind, Rules, is_secret, normal,
    request::resolve,
    url::{self, Denied},
};
use crate::{Error, Result, sys, sys::Dir, text::shown};
use std::{
    env,
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
};

/// One folder, usually the current one. Pages that are files have to be below it, and so do the
/// screenshots.
#[derive(Clone, Debug)]
pub struct Workspace {
    /// Without links.
    root: PathBuf,
    private: PathBuf,
}

/// A page that may be opened, together with the rules for what it may load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    url: String,
    rules: Rules,
}

impl Address {
    /// The URL that the browser gets.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    pub(crate) const fn rules(&self) -> &Rules {
        &self.rules
    }
}

/// A place for a screenshot, held open from the check to the end of the write.
#[derive(Debug)]
pub struct Output {
    folder: Dir,
    name: OsString,
    path: PathBuf,
}

impl Workspace {
    /// Opens a folder, by default the current one. `state_dir` is where the pool keeps its state,
    /// which no page and no screenshot may touch.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if there is no such folder, [`Error::Refused`] if it is a well-known place for
    /// secrets.
    pub fn open(root: Option<&Path>, state_dir: &Path) -> Result<Self> {
        let given = match root {
            Some(root) => root.to_owned(),
            None => env::current_dir().map_err(Error::io("the current folder"))?,
        };
        let root = given.canonicalize().map_err(Error::path(&given))?;
        if !root.is_dir() {
            return Err(Error::invalid(format!("{} is not a folder", shown(&given))));
        }
        // It may not exist yet, and then nothing is in it.
        let private = state_dir
            .canonicalize()
            .unwrap_or_else(|_| normal(state_dir));
        if is_secret(&root, Kind::Folder) || root.starts_with(&private) {
            return Err(secret(&given));
        }
        Ok(Self { root, private })
    }

    /// The folder, without links.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Checks what somebody wants to open: an `http://`, `https://` or `file://` URL, a
    /// `localhost:3000` without the scheme, or the path of an HTML or SVG file.
    ///
    /// ```
    /// let state = std::env::temp_dir().join("cdppool-doc");
    /// let workspace = cdppool_core::Workspace::open(None, &state)?;
    /// assert_eq!(workspace.page("localhost:3000", false)?.url(), "http://localhost:3000");
    /// assert_eq!(workspace.page("https://example.com", false).unwrap_err().code(), "refused");
    /// # Ok::<(), cdppool_core::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] if a rule forbids it, [`Error::Invalid`] if it is not a page.
    pub fn page(&self, input: &str, allow_remote: bool) -> Result<Address> {
        let rules = Rules {
            allow_remote,
            folder: None,
            private: self.private.clone(),
        };
        let url = url::with_scheme(input).unwrap_or_else(|| input.to_owned());
        let is_file = url::scheme(&url) == "file";
        if url.contains("://") && !is_file {
            return match url::check_web(&url, allow_remote) {
                Ok(()) => Ok(Address { url, rules }),
                Err(Denied::Remote(host)) => Err(Error::refused(format!(
                    "{host} is not on this computer. Add --allow-remote to open it"
                ))),
                Err(Denied::Never(why)) => Err(Error::refused(why)),
            };
        }
        let (path, suffix) = if is_file {
            let path = url::file_path(&url);
            let path = path.ok_or_else(|| {
                Error::invalid("a file:// URL needs three slashes and a plain absolute path")
            })?;
            (path, url::suffix(&url))
        } else {
            (self.root.join(input), "")
        };
        if is_secret(&normal(&path), Kind::File) {
            return Err(secret(&path));
        }
        if !path.exists() {
            return Err(Error::invalid(format!("there is no {}", shown(&path))));
        }
        self.contains(&path)?;
        let real = resolve(&path, true, &self.private).map_err(Error::invalid)?;
        Ok(Address {
            // The path without links, so that the browser opens what was checked.
            url: format!("{}{suffix}", url::file_url(&real)),
            rules: Rules {
                folder: real.parent().map(Path::to_owned),
                ..rules
            },
        })
    }

    /// Fails for a path that leaves the folder or leads to a secret, also through links.
    fn contains(&self, path: &Path) -> Result<PathBuf> {
        let real = path.canonicalize().map_err(Error::path(path))?;
        if !real.starts_with(&self.root) {
            return Err(Error::refused(format!(
                "{} is outside of {}. Name a folder that contains it with --root",
                shown(path),
                shown(&self.root)
            )));
        }
        if is_secret(&real, Kind::File) || real.starts_with(&self.private) {
            return Err(secret(path));
        }
        Ok(real)
    }

    /// Checks where a screenshot should go. It has to be called `.png`, so that a slip of the
    /// keyboard does not overwrite source code.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] for links, for places outside of the folder and for well-known places for
    /// secrets, [`Error::Invalid`] for other names, [`Error::Io`] if the folder is missing.
    pub fn output(&self, path: &Path) -> Result<Output> {
        let path = self.root.join(path);
        let is_png = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("png"));
        let (Some(name), Some(parent), true) = (path.file_name(), path.parent(), is_png) else {
            return Err(Error::invalid(
                "the screenshot needs a name that ends in .png",
            ));
        };
        if is_secret(&normal(&path), Kind::File) {
            return Err(secret(&path));
        }
        let folder = parent.canonicalize().map_err(Error::path(parent))?;
        // The name of a file cannot make a folder secret, but the folder can.
        let real = folder.join(name);
        let below = folder.strip_prefix(&self.root).map_err(|_| {
            Error::refused(format!(
                "{} is outside of {}. Name a folder that contains it with --root",
                shown(&path),
                shown(&self.root)
            ))
        })?;
        if is_secret(&real, Kind::File) || real.starts_with(&self.private) {
            return Err(secret(&path));
        }
        // There are no links left in these paths. If one shows up now, somebody has just put it
        // there, and the walk fails.
        let folder = Dir::open(&self.root).and_then(|root| root.descend(below));
        let output = Output {
            folder: folder.map_err(Error::path(parent))?,
            name: name.to_owned(),
            path: real,
        };
        output.check()?;
        Ok(output)
    }
}

fn secret(path: &Path) -> Error {
    Error::refused(format!("{} is a well-known place for secrets", shown(path)))
}

impl Output {
    /// The path, without links.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Only a new file or a regular one.
    fn check(&self) -> Result<()> {
        let kind = self
            .folder
            .kind(&self.name)
            .map_err(Error::path(&self.path))?;
        let what = match kind {
            None | Some(sys::Kind::File) => return Ok(()),
            Some(sys::Kind::Link) => "a symbolic link",
            Some(sys::Kind::Other) => "not a regular file",
        };
        Err(Error::refused(format!("{} is {what}", shown(&self.path))))
    }

    /// Writes next to the target and renames, so that nobody ever sees half a picture. Only the
    /// owner can read it, because a screenshot can show anything.
    pub(crate) fn write(&self, png: &[u8]) -> Result<()> {
        let nonce = sys::random().map_err(Error::path(&self.path))?;
        self.write_via(&format!(".cdppool-{nonce:032x}.tmp"), png)
    }

    fn write_via(&self, temporary: &str, png: &[u8]) -> Result<()> {
        let temporary = temporary.as_ref();
        // If this fails, the name belongs to somebody else and has to stay.
        let file = self.folder.create(temporary);
        let mut file = file.map_err(Error::path(&self.path))?;
        let mut finish = || {
            file.write_all(png).map_err(Error::path(&self.path))?;
            // Renaming would replace a link instead of following it, but it should stay all the same.
            self.check()?;
            let renamed = self.folder.rename(temporary, &self.name);
            renamed.map_err(Error::path(&self.path))
        };
        finish().inspect_err(|_| {
            // The first error is the one that matters.
            let _ = self.folder.remove(temporary);
        })
    }
}

#[cfg(test)]
mod tests;
