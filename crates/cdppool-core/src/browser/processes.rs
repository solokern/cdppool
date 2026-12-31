//! Finds the processes of our browser, and no others.

#![forbid(unsafe_code)]

use super::lowercase_name;
use crate::sys::{self, Identity};
use std::{
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
};

/// The processes of this user that run a Chromium with this profile.
///
/// The profile is a private folder with a path that no other browser uses. The program is what the
/// kernel says, because any process can write what it likes into its arguments.
pub(crate) fn belonging_to(profile: &Path) -> io::Result<Vec<Identity>> {
    let find = |pid: i32| {
        // Noted first and compared last, so all answers in between are about the same process.
        let process = Identity::of(pid)?;
        let is_ours = is_chromium(&sys::executable(pid)?)
            && uses_profile(&sys::arguments(pid)?, profile)
            && process.is_current();
        is_ours.then_some(process)
    };
    Ok(sys::own_processes()?.into_iter().filter_map(find).collect())
}

/// Helpers have names like `Google Chrome Helper (Renderer)` and `chrome_crashpad_handler`.
fn is_chromium(program: &Path) -> bool {
    let name = lowercase_name(program);
    name.contains("chrom") || name.contains("brave")
}

/// Looks for a `--flag=<profile>`, or a path below it, as the crash handler has.
fn uses_profile(arguments: &[OsString], profile: &Path) -> bool {
    let is_flag = |flag: &[u8]| {
        let mut parts = flag.splitn(2, |b| *b == b'=');
        let value = parts.nth(1).map(OsStr::from_bytes);
        value.is_some_and(|value| Path::new(value).starts_with(profile))
    };
    if let [title] = arguments {
        // Helpers on Linux write their arguments over the original ones as a single text.
        return split_flags(title.as_bytes()).any(is_flag);
    }
    let flags = arguments.iter().skip(1).map(|a| a.as_bytes());
    flags.filter_map(|a| a.strip_prefix(b"--")).any(is_flag)
}

/// The parts of a text that start with ` --`, up to the next one.
fn split_flags(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    const START: &[u8] = b" --";
    let find = |text: &[u8]| text.windows(START.len()).position(|w| w == START);
    let mut rest = find(text).and_then(|at| text.get(at + START.len()..));
    std::iter::from_fn(move || {
        let flag = rest?;
        let end = find(flag);
        rest = end.and_then(|at| flag.get(at + START.len()..));
        flag.get(..end.unwrap_or(flag.len()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = "/c/pool/profile";

    fn matches(arguments: &[&str]) -> bool {
        let arguments: Vec<OsString> = arguments.iter().map(Into::into).collect();
        uses_profile(&arguments, Path::new(PROFILE))
    }

    #[test]
    fn only_the_exact_profile_counts() {
        assert!(matches(&[
            "chrome",
            "--a",
            "--user-data-dir=/c/pool/profile",
            "--b"
        ]));
        assert!(matches(&["handler", "--database=/c/pool/profile/Crashpad"]));
        for other in [
            &["chrome", "--user-data-dir=/c/pool/profile2"][..],
            &["chrome", "--user-data-dir=/x/c/pool/profile"],
            &["chrome", "http://x/?a=/c/pool/profile"],
            &["--user-data-dir=/c/pool/profile", "x"],
            &["chrome"],
            &[],
        ] {
            assert!(!matches(other), "{other:?}");
        }
    }

    #[test]
    fn titles_of_helpers_are_understood() {
        assert!(matches(&[
            "/a b/chrome --type=zygote --user-data-dir=/c/pool/profile --x"
        ]));
        assert!(matches(&[
            "/a b/chrome --type=zygote --user-data-dir=/c/pool/profile"
        ]));
        assert!(!matches(&[
            "/a b/chrome --type=zygote --user-data-dir=/c/pool/profile2 --x"
        ]));
        assert!(!matches(&["/a b/chrome"]));
    }

    #[test]
    fn a_process_that_only_looks_like_a_browser_is_not_ours() {
        let mut decoy = std::process::Command::new("sh")
            .args(["-c", "read line", "chrome"])
            .arg(format!("--user-data-dir={PROFILE}"))
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        assert_eq!(belonging_to(Path::new(PROFILE)).unwrap(), []);
        decoy.kill().unwrap();
        decoy.wait().unwrap();
    }
}
