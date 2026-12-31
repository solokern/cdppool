//! The only module with `unsafe` code. Each file covers one thing that std has no safe API for.
//!
//! | File | What |
//! | --- | --- |
//! | `dir` | Folders as handles: `openat`, `fstatat`, `renameat`, `unlinkat` |
//! | `process` | Signals to one process or one group, `waitid`, `setsid` |
//! | `signals` | SIGTERM and friends as readable bytes: `sigaction` and a socket pair |
//! | `macos` | Start times, programs and arguments from `libproc` and `sysctl` |
//! | `linux` | The same from `/proc`, without `unsafe` |
//!
//! Everything goes through `libc`, so no struct layout or constant is written down here. What std
//! covers stays in std: `File::lock` (flock) and `Command::process_group` (setpgid).

mod dir;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod process;
mod signals;

pub(crate) use dir::{Dir, Kind};
pub(crate) use process::{Group, Identity, KILL, TERM, detach, silence, wait_for_exit};
pub(crate) use signals::termination;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;

pub(crate) use platform::{arguments, executable, memory, own_processes};

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
compile_error!("cdppool supports macOS and Linux");

use std::{
    fs::File,
    io::{self, Read},
};

/// Never follow a link in the last component, and never wait for a pipe to be written to.
pub(crate) const NO_SURPRISES: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK;

/// The effective user id of this process.
pub(crate) fn user_id() -> u32 {
    // SAFETY: takes nothing, cannot fail and has no side effects.
    unsafe { libc::geteuid() }
}

/// 128 random bits from the kernel.
pub(crate) fn random() -> io::Result<u128> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(u128::from_ne_bytes(bytes))
}

/// Turns the usual "-1 and errno" into a `Result`.
fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_numbers_differ() {
        assert_ne!(random().unwrap(), random().unwrap());
    }
}
