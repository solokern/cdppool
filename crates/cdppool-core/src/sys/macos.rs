//! macOS: `libproc` and `sysctl`.

use super::user_id;
use libc::c_int;
use std::{
    ffi::OsString,
    io,
    mem::MaybeUninit,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr,
};

/// `PROC_UID_ONLY` of `sys/proc_info.h`, which `libc` does not have.
const BY_USER: u32 = 4;

fn usage(pid: i32) -> Option<libc::rusage_info_v0> {
    let mut info = MaybeUninit::<libc::rusage_info_v0>::zeroed();
    // SAFETY: `info` has room for this version of the struct, which is what the call fills in. The
    // odd type of the pointer is that of the C declaration.
    let result =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V0, info.as_mut_ptr().cast()) };
    // SAFETY: all zeroes is a valid value, and the call may have replaced it with another one.
    (result == 0).then(|| unsafe { info.assume_init() })
}

/// When a process started, in Mach time. Also known for one that has ended but was not collected.
pub(super) fn start_time(pid: i32) -> Option<u64> {
    let start = usage(pid)?.ri_proc_start_abstime;
    (start > 0).then_some(start)
}

/// The physical footprint in bytes, the number that Activity Monitor shows.
pub(crate) fn memory(pid: i32) -> u64 {
    usage(pid).map_or(0, |info| info.ri_phys_footprint)
}

/// The kernel already ignores zombies when it is asked for a group.
pub(super) fn is_alive_group(_: i32) -> bool {
    true
}

/// The program that a process runs, according to the kernel and not to the process.
pub(crate) fn executable(pid: i32) -> Option<PathBuf> {
    let mut path = vec![0u8; usize::try_from(libc::PROC_PIDPATHINFO_MAXSIZE).ok()?];
    let size = u32::try_from(path.len()).ok()?;
    // SAFETY: `path` has room for `size` bytes.
    let written = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), size) };
    path.truncate(usize::try_from(written).ok().filter(|n| *n > 0)?);
    Some(OsString::from_vec(path).into())
}

/// The ids of all processes of this user.
pub(crate) fn own_processes() -> io::Result<Vec<i32>> {
    // More than any user can have.
    let mut pids = vec![0i32; 16 << 10];
    let size = c_int::try_from(size_of_val(pids.as_slice())).map_err(io::Error::other)?;
    // SAFETY: `pids` has room for `size` bytes.
    let written =
        unsafe { libc::proc_listpids(BY_USER, user_id(), pids.as_mut_ptr().cast(), size) };
    if written <= 0 {
        return Err(io::Error::last_os_error());
    }
    pids.truncate(usize::try_from(written).map_err(io::Error::other)? / size_of::<i32>());
    pids.retain(|pid| *pid > 1);
    Ok(pids)
}

/// The arguments of a process, its name included. `None` if there is no such process, or if the
/// kernel does not tell.
pub(crate) fn arguments(pid: i32) -> Option<Vec<OsString>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size = 0;
    // SAFETY: `name` has three entries. Without a buffer, the call only reports the size.
    let result = unsafe {
        let (name, count) = (name.as_mut_ptr(), 3);
        libc::sysctl(
            name,
            count,
            ptr::null_mut(),
            &raw mut size,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    let mut bytes = vec![0u8; size];
    // SAFETY: as above, and `bytes` has room for `size` bytes.
    let result = unsafe {
        let (name, count, bytes) = (name.as_mut_ptr(), 3, bytes.as_mut_ptr().cast());
        libc::sysctl(name, count, bytes, &raw mut size, ptr::null_mut(), 0)
    };
    bytes.truncate(size);
    if result == 0 { parse(&bytes) } else { None }
}

/// The number of arguments, the path of the program, padding, the arguments, the environment. The
/// last part may hold secrets and is not looked at.
fn parse(bytes: &[u8]) -> Option<Vec<OsString>> {
    let (count, rest) = bytes.split_first_chunk()?;
    let count = usize::try_from(i32::from_ne_bytes(*count)).ok()?;
    let path_end = rest.iter().position(|b| *b == 0)?;
    let rest = rest.get(path_end..)?;
    let padding_end = rest.iter().position(|b| *b != 0)?;
    let texts = rest.get(padding_end..)?.split(|b| *b == 0);
    let arguments: Vec<_> = texts
        .take(count)
        .map(|text| std::ffi::OsStr::from_bytes(text).to_owned())
        .collect();
    (arguments.len() == count).then_some(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_end_before_the_environment() {
        let mut bytes = 2i32.to_ne_bytes().to_vec();
        bytes.extend(b"/bin/x\0\0\0\0x\0--a b\0TOKEN=hunter2\0");
        assert_eq!(parse(&bytes).unwrap(), ["x", "--a b"]);
        assert_eq!(parse(&bytes[..12]), None);
        assert_eq!(parse(b"\0"), None);
    }
}
