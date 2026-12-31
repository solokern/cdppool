//! Finds an installed Chromium.
//!
//! `$PATH` is not used. `npx` and similar tools put folders of the current repository into it, and
//! a repository must not choose what is executed here.

#![forbid(unsafe_code)]

use super::{PROGRAMS, lowercase_name};
use crate::{Error, Result, text::shown};
use std::{
    env, fs,
    fs::File,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// Where Playwright keeps its browsers, below the home folder.
const PLAYWRIGHT: &str = if cfg!(target_os = "macos") {
    "Library/Caches/ms-playwright"
} else {
    ".cache/ms-playwright"
};

/// What is in a `chromium-<revision>` folder of Playwright, newest layout first.
#[cfg(target_os = "macos")]
const LAYOUTS: &[&str] = &[
    "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "chrome-mac/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "chrome-mac/Chromium.app/Contents/MacOS/Chromium",
];
#[cfg(not(target_os = "macos"))]
const LAYOUTS: &[&str] = &[
    "chrome-linux64/chrome",
    "chrome-linux-arm64/chrome",
    "chrome-linux/chrome",
];

/// Browsers that nobody uses by hand come first, so that the one of the user is left alone.
#[cfg(target_os = "macos")]
const INSTALLED: &[&str] = &[
    "Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "Chromium.app/Contents/MacOS/Chromium",
    "Google Chrome.app/Contents/MacOS/Google Chrome",
    "Brave Browser.app/Contents/MacOS/Brave Browser",
];
#[cfg(not(target_os = "macos"))]
const INSTALLED: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "brave-browser",
];

/// `/usr/bin/chromium` leads to this script on Alpine Linux. The browser is next to it.
const ALPINE: &str = "chromium-launcher.sh";

/// The browser that the pool starts: the given one, or else the first that is installed.
///
/// # Errors
///
/// [`Error::Refused`] if the given program is not a Chromium that can be started,
/// [`Error::Browser`] if there is none.
pub fn find_browser(given: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = given {
        return verify(path).map_err(|why| Error::refused(format!("{}: {why}", shown(path))));
    }
    let home = env::home_dir().filter(|home| home.is_absolute());
    let playwright = home.as_ref().map(|home| playwright(&home.join(PLAYWRIGHT)));
    let folders = folders(home.as_deref());
    let installed = INSTALLED
        .iter()
        .flat_map(|program| folders.iter().map(move |folder| folder.join(program)));
    let mut candidates = playwright.into_iter().flatten().chain(installed);
    candidates
        .find_map(|path| verify(&path).ok())
        .ok_or_else(|| {
            Error::browser(
                "there is no Chrome or Chromium on this computer. Install one, for example with \
             `npx playwright install chromium`, or name it with --browser",
            )
        })
}

#[cfg(target_os = "macos")]
fn folders(home: Option<&Path>) -> Vec<PathBuf> {
    let own = home.map(|home| home.join("Applications"));
    [Some(PathBuf::from("/Applications")), own]
        .into_iter()
        .flatten()
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn folders(_: Option<&Path>) -> Vec<PathBuf> {
    ["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"]
        .map(PathBuf::from)
        .into()
}

/// The browsers in Playwright's folder, newest first.
fn playwright(cache: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(cache).into_iter().flatten().flatten();
    let mut found: Vec<(u32, PathBuf)> = entries
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let revision = name.strip_prefix("chromium-")?.parse().ok()?;
            Some((revision, entry.path()))
        })
        .collect();
    found.sort_by_key(|(revision, _)| std::cmp::Reverse(*revision));
    let programs = |(_, folder): (u32, PathBuf)| LAYOUTS.iter().map(move |l| folder.join(l));
    found.into_iter().flat_map(programs).collect()
}

/// The real path of a program that may be started, or why it may not.
fn verify(path: &Path) -> Result<PathBuf, &'static str> {
    if !path.is_absolute() {
        return Err("the path of a browser has to be absolute");
    }
    let real = canonical(path)?;
    let real = if lowercase_name(&real) == ALPINE {
        canonical(&real.with_file_name("chromium"))?
    } else {
        real
    };
    let meta = fs::metadata(&real).map_err(|_| "it cannot be read")?;
    let mode = meta.permissions().mode();
    if !PROGRAMS.contains(&lowercase_name(&real).as_str()) {
        return Err("this is not Chrome, Chromium or Brave. A snap does not work either");
    }
    if !meta.is_file() || mode & 0o111 == 0 {
        return Err("this is not a program");
    }
    if mode & 0o002 != 0 {
        return Err("everybody on this computer can change this program");
    }
    if starts_snap(&real) {
        return Err("this only starts a snap, which cannot use the private folder of the pool");
    }
    Ok(real)
}

fn canonical(path: &Path) -> Result<PathBuf, &'static str> {
    path.canonicalize().map_err(|_| "there is no such program")
}

/// Ubuntu has a script instead of a browser.
fn starts_snap(program: &Path) -> bool {
    let mut start = Vec::new();
    let read = File::open(program).and_then(|file| file.take(4096).read_to_end(&mut start));
    read.is_ok() && start.starts_with(b"#!") && start.windows(6).any(|w| w == b"/snap/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(path: &Path, content: &str, mode: u32) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
        fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
    }

    #[test]
    fn only_real_browsers_are_started() {
        let scratch = tempfile::tempdir().unwrap();
        let top = scratch.path();
        for (name, content, mode, works) in [
            ("a/chromium", "#!/bin/sh\n", 0o755, true),
            ("b/Google Chrome", "", 0o755, true),
            ("c/chromium", "", 0o644, false),
            ("d/chromium", "", 0o757, false),
            ("e/my-chromium-wrapper", "", 0o755, false),
            (
                "f/chromium-browser",
                "#!/bin/sh\nexec /snap/bin/chromium\n",
                0o755,
                false,
            ),
        ] {
            program(&top.join(name), content, mode);
            assert_eq!(verify(&top.join(name)).is_ok(), works, "{name}");
        }
        std::os::unix::fs::symlink("/bin/sh", top.join("chrome")).unwrap();
        for bad in ["chrome", "a", "missing/chromium"] {
            assert!(verify(&top.join(bad)).is_err(), "{bad}");
        }
        let error = find_browser(Some("chromium".as_ref())).unwrap_err();
        assert_eq!(
            error.code(),
            "refused",
            "relative paths depend on the folder"
        );
        assert!(find_browser(Some("/bin/sh".as_ref())).is_err());
    }

    #[test]
    fn the_script_of_alpine_leads_to_the_browser_next_to_it() {
        let scratch = tempfile::tempdir().unwrap();
        let top = scratch.path().canonicalize().unwrap();
        let link = top.join("chromium-browser");
        std::os::unix::fs::symlink("lib/chromium-launcher.sh", &link).unwrap();
        program(&top.join("lib/chromium-launcher.sh"), "#!/bin/sh\n", 0o755);
        assert_eq!(verify(&link), Err("there is no such program"));
        program(&top.join("lib/chromium"), "", 0o755);
        assert_eq!(verify(&link), Ok(top.join("lib/chromium")));
    }

    #[test]
    fn the_newest_of_playwright_comes_first() {
        let cache = tempfile::tempdir().unwrap();
        for revision in ["999", "1200", "1100"] {
            let folder = cache.path().join(format!("chromium-{revision}"));
            program(&folder.join(LAYOUTS[0]), "", 0o755);
        }
        // Half a download.
        fs::create_dir(cache.path().join("chromium-1300")).unwrap();
        fs::create_dir(cache.path().join("firefox-1400")).unwrap();
        let found = playwright(cache.path());
        let best = found.iter().find(|path| verify(path).is_ok()).unwrap();
        assert!(
            best.starts_with(cache.path().join("chromium-1200")),
            "{best:?}"
        );
    }
}
