//! What the daemon tells the commands: `state.json`.

#![forbid(unsafe_code)]

use crate::{json::Json, sys::Identity, ws::is_valid_path};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Record {
    pub(super) daemon: Identity,
    pub(super) browser: Identity,
    pub(super) port: u16,
    pub(super) path: String,
    pub(super) idle: Duration,
    pub(super) has_sandbox: bool,
    /// Seconds since 1970.
    pub(super) started: u64,
    pub(super) program: PathBuf,
}

impl Record {
    /// True if this is the program of the browser. JSON has no way to write a path that is not
    /// Unicode, so both are compared as they would be written.
    pub(super) fn runs(&self, program: &Path) -> bool {
        self.program.to_string_lossy() == program.to_string_lossy()
    }

    pub(super) fn to_json(&self) -> Json {
        // Start times are strings, because most readers keep numbers in a float, which cannot hold
        // all of them.
        Json::object([
            ("daemon_pid", self.daemon.pid.unsigned_abs().into()),
            ("daemon_start_time", self.daemon.start.to_string().into()),
            ("browser_pid", self.browser.pid.unsigned_abs().into()),
            ("browser_start_time", self.browser.start.to_string().into()),
            ("port", self.port.into()),
            ("path", self.path.as_str().into()),
            ("idle_ms", millis(self.idle).into()),
            ("sandbox", self.has_sandbox.into()),
            ("started", self.started.into()),
            (
                "program",
                self.program.to_string_lossy().into_owned().into(),
            ),
        ])
    }

    /// `None` if anything is missing or makes no sense.
    pub(super) fn from_json(json: &Json) -> Option<Self> {
        let identity = |pid: &str, start: &str| {
            let pid = i32::try_from(json.whole(pid)?).ok()?;
            let start = json.text(start)?.parse().ok()?;
            // Smaller ids would mean a group, or everybody.
            (pid > 1).then_some(Identity { pid, start })
        };
        let Json::Bool(has_sandbox) = json.at("sandbox")? else {
            return None;
        };
        Some(Self {
            daemon: identity("daemon_pid", "daemon_start_time")?,
            browser: identity("browser_pid", "browser_start_time")?,
            port: u16::try_from(json.whole("port")?).ok().filter(|p| *p > 0)?,
            path: json.text("path").filter(|p| is_valid_path(p))?.to_owned(),
            idle: Duration::from_millis(json.whole("idle_ms")?),
            has_sandbox: *has_sandbox,
            started: json.whole("started")?,
            program: json.text("program")?.into(),
        })
    }
}

pub(super) fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
impl Record {
    pub(super) fn sample() -> Self {
        Self {
            daemon: Identity {
                pid: 41,
                start: u64::MAX - 1,
            },
            browser: Identity { pid: 42, start: 6 },
            port: 9000,
            path: "/devtools/browser/x".into(),
            idle: Duration::from_secs(300),
            has_sandbox: true,
            started: 7,
            program: "/a \"b\"".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    #[test]
    fn start_times_keep_all_their_digits() {
        let record = Record::sample();
        let text = record.to_json().to_string();
        assert!(
            text.contains(r#""daemon_start_time":"18446744073709551614""#),
            "{text}"
        );
        assert_eq!(
            Record::from_json(&Json::parse(&text).unwrap()),
            Some(record)
        );
    }

    #[test]
    fn programs_are_compared_as_they_are_written() {
        let mut record = Record::sample();
        let odd: &Path = OsStr::from_bytes(b"/b\xff/chrome").as_ref();
        record.program = odd.into();
        let read = Record::from_json(&record.to_json()).unwrap();
        assert!(read.runs(odd));
        assert!(!read.runs("/b/chrome".as_ref()));
    }

    #[test]
    fn damaged_records_are_no_records() {
        let text = Record::sample().to_json().to_string();
        for (from, to) in [
            ("\"port\":9000", "\"port\":0"),
            ("\"port\":9000", "\"port\":65536"),
            ("\"daemon_pid\":41", "\"daemon_pid\":1"),
            ("\"daemon_pid\":41", "\"daemon_pid\":-1"),
            ("\"browser_pid\":42", "\"browser_pid\":4294967338"),
            (
                "\"browser_start_time\":\"6\"",
                "\"browser_start_time\":\"x\"",
            ),
            ("\"sandbox\":true", "\"sandbox\":1"),
            ("/devtools/browser/x", "/x\\r\\nHost: evil"),
            ("/devtools/browser/x", "/a b"),
            ("/devtools/browser/x", "x"),
        ] {
            let damaged = text.replace(from, to);
            assert_ne!(damaged, text);
            assert_eq!(
                Record::from_json(&Json::parse(&damaged).unwrap()),
                None,
                "{to}"
            );
        }
    }
}
