//! The one error type of this crate.

#![forbid(unsafe_code)]

use std::{fmt, io, path::Path};

/// Why there is no answer. Messages are ready to be shown: one line, without control characters.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// A safety rule said no. Asking again gives the same answer.
    Refused(String),
    /// The request makes no sense, such as a page that is not HTML.
    Invalid(String),
    /// There is no usable browser, or the connection to it broke.
    Browser(String),
    /// The page did not load, or its script failed.
    Page(String),
    /// The time limit of the caller has passed.
    Timeout(String),
    /// The operating system said no.
    Io {
        /// What could not be done.
        what: String,
        /// The error the operating system gave.
        source: io::Error,
    },
}

/// A `Result` with this crate's [`Error`], unless another one is named.
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// A short name that does not change between versions.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Refused(_) => "refused",
            Self::Invalid(_) => "invalid",
            Self::Browser(_) => "browser",
            Self::Page(_) => "page",
            Self::Timeout(_) => "timeout",
            Self::Io { .. } => "io",
        }
    }

    pub(crate) fn refused(why: impl AsRef<str>) -> Self {
        Self::Refused(crate::text::line(why.as_ref()))
    }

    pub(crate) fn invalid(why: impl AsRef<str>) -> Self {
        Self::Invalid(crate::text::line(why.as_ref()))
    }

    pub(crate) fn browser(why: impl AsRef<str>) -> Self {
        Self::Browser(crate::text::line(why.as_ref()))
    }

    /// Scripts choose the text of their errors, so this is where it is cleaned.
    pub(crate) fn page(why: impl AsRef<str>) -> Self {
        Self::Page(crate::text::line(why.as_ref()))
    }

    pub(crate) fn timeout(while_doing: impl fmt::Display) -> Self {
        Self::Timeout(format!("the time limit passed while {while_doing}"))
    }

    /// Wraps an I/O error: `.map_err(Error::io("cannot start the browser"))`.
    pub(crate) fn io(what: impl Into<String>) -> impl FnOnce(io::Error) -> Self {
        let what = what.into();
        move |source| Self::Io { what, source }
    }

    /// The same, for a file or folder.
    pub(crate) fn path(path: &Path) -> impl FnOnce(io::Error) -> Self {
        Self::io(crate::text::shown(path))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(why) => write!(f, "refused: {why}"),
            Self::Invalid(why) | Self::Browser(why) | Self::Page(why) | Self::Timeout(why) => {
                f.write_str(why)
            }
            Self::Io { what, source } => write!(f, "{what}: {source}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
