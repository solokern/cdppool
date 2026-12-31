//! What can go wrong, and the exit code for it. Codes 0 and 1 are answers, not errors.

#![forbid(unsafe_code)]

use crate::{json, output};
use cdppool_core::Error;

/// An error on its way to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    /// 2, 3 or 124.
    pub(crate) exit: u8,
    /// The name used in JSON.
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

pub(crate) type Result<T, E = Failure> = std::result::Result<T, E>;

/// There is no answer: a wrong command line, no browser, a page that does not load.
const FAILED: u8 = 2;
/// A safety rule or a configuration file stands in the way.
const REFUSED: u8 = 3;
/// The same as that of `timeout`.
const TIMEOUT: u8 = 124;

impl Failure {
    pub(crate) fn usage(message: impl Into<String>) -> Self {
        Self {
            exit: FAILED,
            code: "usage",
            message: message.into(),
        }
    }

    pub(crate) fn config(message: impl Into<String>) -> Self {
        Self {
            exit: REFUSED,
            code: "config",
            message: message.into(),
        }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        let exit = match &error {
            Error::Refused(_) => REFUSED,
            Error::Timeout(_) => TIMEOUT,
            _ => FAILED,
        };
        Self {
            exit,
            code: error.code(),
            message: error.to_string(),
        }
    }
}

/// A bug must not look like an answer, so a panic gets the exit code for "no answer".
pub(crate) fn catch_bugs(wants_json: bool) {
    std::panic::set_hook(Box::new(move |_| {
        let failure = Failure {
            exit: FAILED,
            code: "internal",
            message: concat!(
                "internal error, please report it: ",
                env!("CARGO_PKG_REPOSITORY"),
                "/issues"
            )
            .to_owned(),
        };
        output::warn(&failure.message);
        if wants_json {
            output::print(&json::failure(&failure));
        }
        #[expect(
            clippy::exit,
            reason = "the next step would be an abort with a crash report"
        )]
        std::process::exit(failure.exit.into());
    }));
}
