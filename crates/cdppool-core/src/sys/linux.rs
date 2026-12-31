//! Linux: everything comes from `/proc`.

use super::user_id;
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::PathBuf,
};

/// A few fields of `/proc/<pid>/stat`.
#[derive(Debug, PartialEq, Eq)]
struct Stat {
    state: char,
    group: i32,
    /// In clock ticks since the start of the computer.
    started: u64,
}

fn stat(pid: i32) -> Option<Stat> {
    let line = fs::read(format!("/proc/{pid}/stat")).ok()?;
    parse(&String::from_utf8_lossy(&line))
}

/// `17 (name) S 1 17 ...`. The name can have spaces and parentheses in it.
fn parse(line: &str) -> Option<Stat> {
    let (_, tail) = line.rsplit_once(')')?;
    // The numbers of the fields in `man 5 proc` start at 1, and the state is field 3.
    let mut fields = tail.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let group = fields.nth(1)?.parse().ok()?;
    let started = fields.nth(16)?.parse().ok()?;
    Some(Stat {
        state,
        group,
        started,
    })
}

/// When a process started, in clock ticks since boot (field 22, `starttime`). Also known for one
/// that has ended but was not collected.
pub(super) fn start_time(pid: i32) -> Option<u64> {
    Some(stat(pid)?.started)
}

/// True if a process of the group is more than a zombie. Signals reach zombies as well on Linux, so
/// `kill` cannot answer that.
pub(super) fn is_alive_group(group: i32) -> bool {
    let is_member =
        |pid| stat(pid).is_some_and(|s| s.group == group && !matches!(s.state, 'Z' | 'X' | 'x'));
    // If nobody can tell, it is safer to go on waiting.
    processes().map_or(true, |mut pids| pids.any(is_member))
}

/// The share of physical memory in bytes. Pages that several processes use are split among them.
pub(crate) fn memory(pid: i32) -> u64 {
    let rollup = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
    let share = rollup.lines().find_map(|line| line.strip_prefix("Pss:"));
    let kilobytes = share.and_then(|n| n.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
    kilobytes.unwrap_or(0) * 1024
}

/// The program that a process runs, according to the kernel and not to the process.
pub(crate) fn executable(pid: i32) -> Option<PathBuf> {
    let path = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    // An update replaces the program of a running browser.
    let bytes = path.as_os_str().as_bytes();
    let bytes = bytes.strip_suffix(b" (deleted)").unwrap_or(bytes);
    Some(OsStr::from_bytes(bytes).into())
}

fn processes() -> io::Result<impl Iterator<Item = i32>> {
    let entries = fs::read_dir("/proc")?.flatten();
    Ok(entries.filter_map(|entry| entry.file_name().to_str()?.parse().ok()))
}

/// The ids of all processes of this user.
pub(crate) fn own_processes() -> io::Result<Vec<i32>> {
    let user = user_id();
    let is_own =
        |pid: &i32| *pid > 1 && fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == user);
    Ok(processes()?.filter(is_own).collect())
}

/// The arguments of a process, its name included. `None` if there is no such process, or only what
/// is left of one.
pub(crate) fn arguments(pid: i32) -> Option<Vec<OsString>> {
    let bytes = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let bytes = bytes.strip_suffix(b"\0").unwrap_or(&bytes);
    let texts = bytes.split(|b| *b == 0);
    (!bytes.is_empty()).then(|| texts.map(|t| OsString::from_vec(t.to_owned())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_time_is_field_22() {
        let line = "17 (a) b (c)) S 1 16 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 987 20 21";
        let want = Stat {
            state: 'S',
            group: 16,
            started: 987,
        };
        assert_eq!(parse(line), Some(want));
        for bad in ["", "17 (a", "17 (a) S 1 16 3", "17 (a) S 1 x"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_start_time_agrees_with_the_kernel() {
        let own = std::process::id();
        let line = fs::read_to_string(format!("/proc/{own}/stat")).unwrap();
        // The name of a test program has no spaces, so counting from the front works here.
        let field: u64 = line.split(' ').nth(21).unwrap().parse().unwrap();
        assert_eq!(start_time(i32::try_from(own).unwrap()), Some(field));
    }
}
