//! Turns the signals that end a process into readable bytes, the classic self-pipe.
//!
//! The pipe is created once and never closed, so a handler that runs late cannot write into some
//! other file. The handler may only do what is allowed inside of one: an atomic load, `write`, and
//! saving `errno`.

use libc::c_int;
use std::{
    io,
    mem::MaybeUninit,
    os::{fd::AsRawFd, unix::net::UnixStream},
    ptr,
    sync::{
        OnceLock,
        atomic::{AtomicI32, Ordering},
    },
};

/// What a user or a supervisor sends to stop a program.
const ENDINGS: [c_int; 4] = [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM];

/// The ends to read from and to write to.
static PIPE: OnceLock<(UnixStream, UnixStream)> = OnceLock::new();
/// Where the handler writes. Negative until there is a pipe.
static WAKE: AtomicI32 = AtomicI32::new(-1);

/// From now on, one byte arrives here for each signal that would have ended this process.
pub(crate) fn termination() -> io::Result<&'static UnixStream> {
    let (reader, writer) = if let Some(pipe) = PIPE.get() {
        pipe
    } else {
        let (reader, writer) = UnixStream::pair()?;
        // A handler must never block, even if nobody reads.
        writer.set_nonblocking(true)?;
        PIPE.get_or_init(|| (reader, writer))
    };
    WAKE.store(writer.as_raw_fd(), Ordering::SeqCst);
    for signal in ENDINGS {
        catch(signal)?;
    }
    Ok(reader)
}

fn catch(signal: c_int) -> io::Result<()> {
    // SAFETY: `sigaction` is plain data, and all zeroes is a valid value on every platform.
    let mut action: libc::sigaction = unsafe { MaybeUninit::zeroed().assume_init() };
    // SAFETY: the pointer leads to the mask of a live `sigaction`. This cannot fail.
    let _ = unsafe { libc::sigemptyset(&raw mut action.sa_mask) };
    action.sa_sigaction = on_signal as extern "C" fn(c_int) as libc::sighandler_t;
    action.sa_flags = libc::SA_RESTART;
    // SAFETY: `action` is live and complete, and nobody asks for the old one.
    super::check(unsafe { libc::sigaction(signal, &raw const action, ptr::null_mut()) })?;
    Ok(())
}

/// Where this thread keeps its errno.
fn errno() -> *mut c_int {
    #[cfg(target_os = "macos")]
    // SAFETY: takes nothing and always returns this thread's errno.
    unsafe {
        libc::__error()
    }
    #[cfg(target_os = "linux")]
    // SAFETY: takes nothing and always returns this thread's errno.
    unsafe {
        libc::__errno_location()
    }
}

extern "C" fn on_signal(signal: c_int) {
    let descriptor = WAKE.load(Ordering::SeqCst);
    let (true, Ok(byte)) = (descriptor >= 0, u8::try_from(signal)) else {
        return;
    };
    let errno = errno();
    // SAFETY: the pointer leads to this thread's errno.
    let saved = unsafe { *errno };
    // SAFETY: `write` is async-signal-safe and reads one byte from a live local. The descriptor is
    // never closed, and a full socket already holds a wake-up.
    let _ = unsafe { libc::write(descriptor, (&raw const byte).cast(), 1) };
    // SAFETY: as above. The interrupted code must find the errno it was about to read.
    unsafe { *errno = saved };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_signal_becomes_a_byte() {
        let mut pipe = termination().unwrap();
        assert!(ptr::eq(pipe, termination().unwrap()), "there is one pipe");
        for signal in [libc::SIGTERM, libc::SIGHUP] {
            // SAFETY: `raise` takes a plain integer, and the handler is installed.
            assert_eq!(unsafe { libc::raise(signal) }, 0);
            let mut byte = [0];
            pipe.read_exact(&mut byte).unwrap();
            assert_eq!(c_int::from(byte[0]), signal);
        }
    }
}
