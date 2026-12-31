//! Starts a headless browser that only this computer can reach.

#![forbid(unsafe_code)]

use crate::{
    Error, Result,
    json::Json,
    sys::{Group, Identity},
    text::{line, shorten},
    ws::is_valid_path,
};
use std::{
    env,
    ffi::OsString,
    fs::{self, DirBuilder},
    io::{self, BufRead, BufReader, Read},
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::Path,
    process::{Child, ChildStderr, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(20);
/// How long the processes of a browser that did not start may take to end.
const GRACE: Duration = Duration::from_secs(3);

/// Quiet, without services of its own, and unable to go around the proxy of a context.
const FLAGS: &[&str] = &[
    "--headless=new",
    "--remote-debugging-address=127.0.0.1",
    "--remote-debugging-port=0",
    "--no-startup-window",
    "--no-first-run",
    "--no-default-browser-check",
    // Pages cannot open windows, which would be outside of our control.
    "--block-new-web-contents",
    // WebRTC would send UDP packets around a proxy. The second name is the one that older versions
    // know. Link prefetching would send DNS queries.
    "--webrtc-ip-handling-policy=disable_non_proxied_udp",
    "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    "--dns-prefetch-disable",
    // Never ask for the keychain of the user.
    "--use-mock-keychain",
    "--password-store=basic",
    // Nothing in the background, and nothing that calls home.
    "--disable-background-networking",
    "--disable-breakpad",
    "--disable-client-side-phishing-detection",
    "--disable-component-update",
    "--disable-default-apps",
    "--disable-domain-reliability",
    "--disable-extensions",
    "--disable-search-engine-choice-screen",
    "--disable-sync",
    "--metrics-recording-only",
    "--no-pings",
    "--disable-features=AutofillServerCommunication,DialMediaRouteProvider,MediaRouter,OptimizationHints,Translate",
    // Several pages at once, none of them slowed down for being in the background.
    "--disable-background-timer-throttling",
    "--disable-backgrounding-occluded-windows",
    "--disable-renderer-backgrounding",
    // The same picture everywhere.
    "--disable-gpu",
    "--force-color-profile=srgb",
    "--hide-scrollbars",
    "--mute-audio",
];
/// `/dev/shm` has only 64 MB in a container, and a page that needs more would crash.
#[cfg(target_os = "linux")]
const PLATFORM_FLAGS: &[&str] = &["--disable-dev-shm-usage"];
#[cfg(not(target_os = "linux"))]
const PLATFORM_FLAGS: &[&str] = &[];

/// The only variables that processes in the background get. The others can hold keys and tokens.
pub(crate) fn inherited_environment() -> impl Iterator<Item = (&'static str, OsString)> {
    let names = ["HOME", "PATH", "TMPDIR", "USER", "LANG", "LC_ALL"];
    let with_value = |name| env::var_os(name).map(|value| (name, value));
    names.into_iter().filter_map(with_value)
}

/// A browser that runs and answers.
pub(crate) struct Launched {
    pub(crate) child: Child,
    pub(crate) identity: Identity,
    pub(crate) port: u16,
    /// The path of the DevTools endpoint. Its random id is no secret: the port tells it to every
    /// program on this computer. Only web pages are kept out, by the browser itself.
    pub(crate) path: String,
}

/// Refuses all downloads, and keeps what has arrived until then out of the user's download folder.
///
/// Chromium writes a download to a temporary file before it decides. `Browser.setDownloadBehavior`
/// must not be used: then that file is always in the user's folder, also for `deny`, and stays there
/// if the browser ends too soon.
fn refuse_downloads(profile: &Path) -> Result<()> {
    let (settings, downloads) = (profile.join("Default"), profile.join("downloads"));
    let folder = downloads
        .to_str()
        .ok_or_else(|| Error::refused("the path of the state folder has to be Unicode"))?;
    let preferences = Json::object([
        (
            "download",
            Json::object([("default_directory", folder.into())]),
        ),
        // All of them, see the policy `DownloadRestrictions`.
        ("download_restrictions", 3_u32.into()),
    ]);
    let write = || {
        for folder in [&settings, &downloads] {
            DirBuilder::new().mode(0o700).create(folder)?;
        }
        fs::write(settings.join("Preferences"), preferences.to_string())
    };
    write().map_err(Error::path(profile))
}

/// Starts the browser as the leader of its own process group and waits until it answers. The profile
/// has to be an empty folder.
pub(crate) fn launch(program: &Path, profile: &Path, has_sandbox: bool) -> Result<Launched> {
    refuse_downloads(profile)?;
    let mut data = OsString::from("--user-data-dir=");
    data.push(profile);
    let mut command = Command::new(program);
    command
        .args(FLAGS)
        .args(PLATFORM_FLAGS)
        .args((!has_sandbox).then_some("--no-sandbox"))
        .arg(data)
        .env_clear()
        .envs(inherited_environment())
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command
        .spawn()
        .map_err(Error::io("cannot start the browser"))?;
    let result = endpoint(child.stderr.take()).and_then(|(port, path)| {
        let identity = Identity::of_child(&child);
        Ok((identity.map_err(Error::io("the browser"))?, port, path))
    });
    match result {
        Ok((identity, port, path)) => Ok(Launched {
            child,
            identity,
            port,
            path,
        }),
        Err(error) => {
            // Collected last, so that the number of the group stays ours until it is empty.
            if let Ok(identity) = Identity::of_child(&child) {
                Group::led_by(identity).kill(GRACE);
            }
            let _ = child.wait();
            Err(error)
        }
    }
}

/// Reads what the browser says until it names its endpoint.
fn endpoint(stderr: Option<ChildStderr>) -> Result<(u16, String)> {
    let stderr = stderr.ok_or_else(|| Error::browser("the browser has no output"))?;
    let (found, result) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            let mut stderr = BufReader::new(stderr);
            let _ = found.send(read_endpoint(&mut stderr));
            // Go on reading, or the browser would block on a full pipe one day.
            let _ = io::copy(&mut stderr, &mut io::sink());
        })
        .map_err(Error::io("cannot start a thread"))?;
    match result.recv_timeout(LIMIT) {
        Ok(Ok(endpoint)) => Ok(endpoint),
        Ok(Err(output)) => Err(Error::browser(explain(&output))),
        Err(_) => Err(Error::browser(
            "the browser did not open its DevTools port in 20 seconds",
        )),
    }
}

/// The endpoint, or else everything that was said until the end.
fn read_endpoint(output: &mut impl BufRead) -> Result<(u16, String), String> {
    let mut said = String::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = output.by_ref().take(64 << 10).read_until(b'\n', &mut line);
        if !size.is_ok_and(|size| size > 0) {
            return Err(said);
        }
        let line = String::from_utf8_lossy(&line);
        if let Some(endpoint) = parse_endpoint(&line) {
            return Ok(endpoint);
        }
        if said.len() < 64 << 10 {
            said.push_str(&line);
        }
    }
}

/// Only an endpoint on the loopback interface counts. A browser that ignores the flag for that
/// must not be used.
fn parse_endpoint(line: &str) -> Option<(u16, String)> {
    let address = line
        .trim()
        .strip_prefix("DevTools listening on ws://127.0.0.1:")?;
    let (port, path) = address.split_once('/')?;
    let path = format!("/{path}");
    let port = port.parse().ok().filter(|port| *port > 0)?;
    is_valid_path(&path).then_some((port, path))
}

fn explain(output: &str) -> String {
    if output.contains("sandbox") {
        return "the browser cannot start its sandbox. In a container or as root: if that is the \
                sandbox, add --no-sandbox. On Ubuntu, which allows it to known browsers only: \
                install Google Chrome and name it with --browser /usr/bin/google-chrome"
            .to_owned();
    }
    match output.lines().rev().find(|line| !line.trim().is_empty()) {
        Some(last) => format!("the browser ended at once: {}", shorten(&line(last), 300)),
        None => "the browser ended at once and did not say why".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_endpoint_is_on_this_computer() {
        let line = "DevTools listening on ws://127.0.0.1:52397/devtools/browser/ab-1\r\n";
        let endpoint = Some((52397, "/devtools/browser/ab-1".to_owned()));
        assert_eq!(parse_endpoint(line), endpoint);
        for bad in [
            "DevTools listening on ws://0.0.0.0:1/x",
            "DevTools listening on ws://127.0.0.1:0/x",
            "DevTools listening on ws://127.0.0.1:1/x y",
            "[ERROR] noise",
        ] {
            assert_eq!(parse_endpoint(bad), None, "{bad}");
        }
    }

    #[test]
    fn noise_before_the_endpoint_is_skipped() {
        let mut output = &b"\xff noise\n\nDevTools listening on ws://127.0.0.1:9/x\nmore"[..];
        assert_eq!(read_endpoint(&mut output), Ok((9, "/x".to_owned())));
        assert_eq!(output, b"more");
    }

    #[test]
    fn failures_are_explained() {
        let mut output = &b"[1:1:FATAL] No usable sandbox! Update your kernel\n"[..];
        let said = read_endpoint(&mut output).unwrap_err();
        assert!(explain(&said).contains("--no-sandbox"));
        assert!(explain("a\n\x1b[31mlast\n\n").ends_with("at once: last"));
        assert!(explain("").contains("did not say why"));
    }

    #[test]
    fn a_browser_that_fails_leaves_nothing_behind() {
        let scratch = tempfile::tempdir().unwrap();
        // It ignores every argument, says goodbye and leaves a helper behind. The number tells the
        // helper from that of another run of this test.
        let script = scratch.path().join("chromium");
        let nap = (100_000 + std::process::id()).to_string();
        let content = format!("#!/bin/sh\nsleep {nap} 2>/dev/null &\necho bye >&2\n");
        fs::write(&script, content).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&script, mode).unwrap();
        let error = launch(&script, scratch.path(), true).err().unwrap();
        assert_eq!(error.to_string(), "the browser ended at once: bye");
        let is_left = |pid: &i32| {
            crate::sys::arguments(*pid).is_some_and(|a| a.last().is_some_and(|last| *last == *nap))
        };
        assert!(!crate::sys::own_processes().unwrap().iter().any(is_left));
    }

    #[test]
    fn downloads_are_refused_and_have_their_own_folder() {
        let profile = tempfile::tempdir().unwrap();
        refuse_downloads(profile.path()).unwrap();
        let text = fs::read_to_string(profile.path().join("Default/Preferences")).unwrap();
        let preferences = Json::parse(&text).unwrap();
        assert_eq!(preferences.whole("download_restrictions"), Some(3));
        let folder = preferences.text("download.default_directory").unwrap();
        assert_eq!(Path::new(folder), profile.path().join("downloads"));
        assert!(Path::new(folder).is_dir());
    }

    #[test]
    fn dangerous_flags_stay_out() {
        assert!(FLAGS.contains(&"--remote-debugging-address=127.0.0.1"));
        for word in [
            "allow-origins",
            "no-sandbox",
            "disable-web-security",
            "allow-file-access",
        ] {
            assert!(!FLAGS.iter().any(|flag| flag.contains(word)), "{word}");
        }
    }
}
