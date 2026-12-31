//! One warm headless Chromium for many short commands. This is the library behind `cdppool`, a
//! command line tool for coding agents.
//!
//! Starting a browser takes about a second, and every agent that does it has another one in
//! memory. Here, the first command starts a browser, all others share it, and it ends when nobody
//! has used it for a while. Every command gets a browser context of its own, so no two of them see
//! the cookies or the storage of each other.
//!
//! - [`Workspace`] decides which pages may be opened and where screenshots may go.
//! - [`Visit`] opens one page and takes a screenshot, looks for layout problems or runs a script.
//! - [`status`] and [`stop`] look at the browser and end it.
//! - [`run_daemon`] is the process that owns the browser. Your program has to call it, see
//!   [`Launch::daemon`].
//!
//! Pages stay on this computer unless [`Workspace::page`] is told otherwise. Whatever comes from a
//! page is cleaned before it is returned: no escape sequences, no control characters.
//!
//! The crate does not panic and never prints anything. All `unsafe` code is in the private module
//! `sys`.

#[cfg(not(target_pointer_width = "64"))]
compile_error!("cdppool is only tested on computers with 64 bits");

mod audit;
mod base64;
mod browser;
mod cdp;
mod error;
mod json;
mod open;
mod page;
mod policy;
mod pool;
mod sha1;
#[allow(
    unsafe_code,
    reason = "calls to the operating system, each with its reason"
)]
mod sys;
mod text;
mod visit;
mod ws;

pub use audit::{Audit, Finding};
pub use browser::find_browser;
pub use error::{Error, Result};
pub use json::Json;
pub use open::open_regular;
pub use page::{MAX_PIXELS, View};
pub use policy::{Address, Output, WORKTREE_PARENTS, Workspace, denied_names};
pub use pool::{DAEMON_COMMAND, Launch, Running, Status, Stopped, run_daemon, status, stop};
pub use text::{line, lines, shown};
pub use visit::{Shot, Visit, Visited};
