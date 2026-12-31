//! What may be opened, loaded and written.
//!
//! | File | What |
//! | --- | --- |
//! | `denylist` | Names that hold secrets. Refused whatever anybody configures |
//! | `url` | Which addresses are on this computer, and paths in `file://` addresses |
//! | `workspace` | The folder that pages come from and screenshots go to |
//! | `request` | What a page may load once it is open |

#![forbid(unsafe_code)]

mod denylist;
mod request;
mod url;
mod workspace;

pub(crate) use denylist::{Kind, is_secret};
pub use denylist::{WORKTREE_PARENTS, denied_names};
pub(crate) use request::{Purpose, Rules};
pub use workspace::{Address, Output, Workspace};

use std::path::{Component, Path, PathBuf};

/// Resolves `.` and `..` by their names alone. What the file system makes of them is checked too.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}
