//! One configuration file: the keys that it may have, and their types.

#![forbid(unsafe_code)]

use crate::exit::{Failure, Result};
use cdppool_core::shown;
use std::{fs::File, io::Read, ops::Range, path::Path};
use toml::de::{DeTable, DeValue};

const MAX_BYTES: u64 = 64 << 10;

/// The keys of one file. Whether a value is allowed is up to the next step.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Layer {
    pub(crate) width: Option<u64>,
    pub(crate) height: Option<u64>,
    pub(crate) scale: Option<f64>,
    pub(crate) timeout: Option<f64>,
    pub(crate) idle_minutes: Option<f64>,
    pub(crate) max_page_height: Option<u64>,
    pub(crate) trusted: Trusted,
}

/// Keys that decide what is executed, or how far a page can reach. A repository must not have them.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Trusted {
    pub(crate) allow_remote: Option<bool>,
    pub(crate) sandbox: Option<bool>,
    pub(crate) browser: Option<String>,
    pub(crate) state_dir: Option<String>,
}

impl Trusted {
    pub(crate) const KEYS: [&str; 4] = ["allow_remote", "sandbox", "browser", "state_dir"];
}

impl Layer {
    /// The parser would print the line that it does not understand, which may contain anything.
    /// Only the reason and the number of the line are passed on.
    pub(crate) fn read(file: File, path: &Path, is_trusted: bool) -> Result<Self> {
        let mut text = String::new();
        let size = file.take(MAX_BYTES + 1).read_to_string(&mut text);
        let size = size.map_err(|e| broken(path, &e.to_string()))?;
        if size as u64 > MAX_BYTES {
            return Err(broken(path, "it is larger than 64 KiB"));
        }
        let wrong = |place: Option<Range<usize>>, reason: &str| {
            let before = place.and_then(|place| text.get(..place.start));
            let line = before.map_or(1, |text| text.matches('\n').count() + 1);
            broken(path, &format!("line {line}: {reason}"))
        };
        let table =
            DeTable::parse(&text).map_err(|e| wrong(e.span(), &shown(Path::new(e.message()))))?;
        let mut layer = Self::default();
        for (key, value) in table.get_ref() {
            let name: &str = key.get_ref();
            let set = if !is_trusted && Trusted::KEYS.contains(&name) {
                Err(format!(
                    "a repository cannot set {name}. Use your own configuration file or a flag"
                ))
            } else {
                layer.set(name, value.get_ref())
            };
            set.map_err(|reason| wrong(Some(key.span()), &reason))?;
        }
        Ok(layer)
    }

    /// A misspelled key is an error, not a silent default.
    fn set(&mut self, key: &str, value: &DeValue<'_>) -> Result<(), String> {
        const WHOLE: &str = "a whole number from 0 up";
        const SWITCH: &str = "true or false";
        let trusted = &mut self.trusted;
        let expected = match key {
            "width" => put(&mut self.width, whole(value), WHOLE),
            "height" => put(&mut self.height, whole(value), WHOLE),
            "scale" => put(&mut self.scale, number(value), "a number"),
            "timeout" => put(&mut self.timeout, number(value), "a number of seconds"),
            "idle_minutes" => put(&mut self.idle_minutes, number(value), "a number of minutes"),
            "max_page_height" => put(&mut self.max_page_height, whole(value), WHOLE),
            "allow_remote" => put(&mut trusted.allow_remote, value.as_bool(), SWITCH),
            "sandbox" => put(&mut trusted.sandbox, value.as_bool(), SWITCH),
            "browser" => put(&mut trusted.browser, string(value), "a path"),
            "state_dir" => put(&mut trusted.state_dir, string(value), "a path"),
            _ => return Err(format!("unknown field `{}`", shown(Path::new(key)))),
        };
        expected.map_or(Ok(()), |expected| Err(format!("{key} takes {expected}")))
    }
}

pub(crate) fn broken(path: &Path, what: &str) -> Failure {
    Failure::config(format!("{}: {what}", shown(path)))
}

/// Stores the value, or says what it should have been.
fn put<T>(slot: &mut Option<T>, value: Option<T>, expected: &'static str) -> Option<&'static str> {
    *slot = value;
    slot.is_none().then_some(expected)
}

fn whole(value: &DeValue<'_>) -> Option<u64> {
    let number = value.as_integer()?;
    u64::from_str_radix(number.as_str(), number.radix()).ok()
}

fn number(value: &DeValue<'_>) -> Option<f64> {
    let Some(number) = value.as_integer() else {
        return value.as_float()?.as_str().parse().ok();
    };
    // Any number that makes sense here fits, and the next step has better words for the others.
    let number = i32::from_str_radix(number.as_str(), number.radix());
    number.ok().map(f64::from)
}

fn string(value: &DeValue<'_>) -> Option<String> {
    value.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str, is_trusted: bool) -> Result<Layer> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("x.toml");
        std::fs::write(&path, text).unwrap();
        Layer::read(File::open(&path).unwrap(), Path::new("x.toml"), is_trusted)
    }

    #[test]
    fn numbers_in_every_form_of_toml() {
        let layer = read(
            "width = 1_000\nheight = 0x10\nscale = 2\ntimeout = 5e-1",
            false,
        );
        let layer = layer.unwrap();
        assert_eq!((layer.width, layer.height), (Some(1000), Some(16)));
        assert_eq!((layer.scale, layer.timeout), (Some(2.0), Some(0.5)));
        assert_eq!(read("", false).unwrap(), Layer::default());
    }

    #[test]
    fn a_repository_cannot_ask_for_trust() {
        for (key, value) in Trusted::KEYS.iter().zip(["false", "true", "'/x'", "'/x'"]) {
            let text = format!("width = 100\n{key} = {value}");
            assert_ne!(read(&text, true).unwrap().trusted, Trusted::default());
            let failure = read(&text, false).unwrap_err();
            assert_eq!((failure.exit, failure.code), (3, "config"));
            let want = format!("x.toml: line 2: a repository cannot set {key}.");
            assert!(failure.message.starts_with(&want), "{}", failure.message);
        }
    }

    #[test]
    fn mistakes_name_the_line_and_are_not_quoted() {
        for (text, want) in [
            ("width = 'hunter2'", "line 1: width takes a whole number"),
            ("width = 1.5", "line 1: width takes a whole number"),
            ("\nheight = -1", "line 2: height takes a whole number"),
            ("timeout = true", "timeout takes a number of seconds"),
            ("width.x = 1", "width takes a whole number"),
            ("[widths]", "line 1: unknown field `widths`"),
            ("width = 1\nwidth = 2", "line 2: duplicate key"),
            ("width = 1\nSECRET=hunter2", "line 2:"),
            ("\u{0}", "line 1:"),
        ] {
            let failure = read(text, false).unwrap_err();
            assert_eq!((failure.exit, failure.code), (3, "config"), "{text}");
            let message = failure.message;
            assert!(message.contains(want), "{text}: {message}");
            assert!(!message.contains("hunter2"), "{message}");
        }
        assert!(read(&"#".repeat(70_000), false).is_err());
    }
}
