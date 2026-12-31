//! A small JSON value: enough for DevTools messages and for the output of the program.

#![forbid(unsafe_code)]

mod parse;

use crate::text;
use std::fmt::{self, Write};

/// A JSON value. Printing it gives one line of plain, safe text: control characters and marks that
/// reorder or hide text are written as `\uXXXX`.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    /// `null`
    Null,
    /// `true` or `false`
    Bool(bool),
    /// A whole number from 0 up. A float could not hold all of them.
    Int(u64),
    /// Any other number. Printed as `null` if it is not finite.
    Num(f64),
    /// A string.
    Str(String),
    /// An array.
    Arr(Vec<Json>),
    /// An object, in the order in which the fields were added.
    Obj(Vec<(String, Json)>),
}

impl Json {
    /// An object with these fields.
    ///
    /// ```
    /// use cdppool_core::Json;
    ///
    /// let json = Json::object([("ok", true.into()), ("name", "a \"b\"\n".into())]);
    /// assert_eq!(json.to_string(), r#"{"ok":true,"name":"a \"b\"\n"}"#);
    /// ```
    #[must_use]
    pub fn object<const N: usize>(fields: [(&str, Self); N]) -> Self {
        Self::Obj(fields.map(|(key, value)| (key.to_owned(), value)).into())
    }

    /// Reads a JSON text. `None` if it is damaged or nested too deeply.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        parse::parse(text)
    }

    /// Adds a field to an object. Anything else stays as it is.
    pub fn set(&mut self, key: &str, value: impl Into<Self>) {
        if let Self::Obj(fields) = self {
            fields.push((key.to_owned(), value.into()));
        }
    }

    /// Looks up a dotted path such as `params.frame.url`.
    pub(crate) fn at(&self, path: &str) -> Option<&Self> {
        path.split('.').try_fold(self, |node, key| match node {
            Self::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        })
    }

    /// Takes a field out of an object. A screenshot is megabytes long, so it is not cloned.
    pub(crate) fn take(&mut self, key: &str) -> Option<Self> {
        let Self::Obj(fields) = self else {
            return None;
        };
        let at = fields.iter().position(|(k, _)| k == key)?;
        Some(fields.swap_remove(at).1)
    }

    pub(crate) fn text(&self, path: &str) -> Option<&str> {
        match self.at(path)? {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn whole(&self, path: &str) -> Option<u64> {
        match self.at(path)? {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub(crate) fn number(&self, path: &str) -> Option<f64> {
        match self.at(path)? {
            #[allow(
                clippy::cast_precision_loss,
                reason = "sizes in pixels, far below the limit of 2^53"
            )]
            Self::Int(n) => Some(*n as f64),
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub(crate) fn list(&self, path: &str) -> &[Self] {
        match self.at(path) {
            Some(Self::Arr(items)) => items,
            _ => &[],
        }
    }

    /// The same value with every string cleaned as by [`lines`](crate::lines).
    pub(crate) fn cleaned(self) -> Self {
        match self {
            Self::Str(text) => Self::Str(text::lines(&text)),
            Self::Arr(items) => Self::Arr(items.into_iter().map(Self::cleaned).collect()),
            Self::Obj(fields) => {
                let clean = |(key, value): (String, Self)| (text::line(&key), value.cleaned());
                Self::Obj(fields.into_iter().map(clean).collect())
            }
            other => other,
        }
    }
}

macro_rules! from {
    ($($type:ty: $value:ident => $json:expr;)*) => {
        $(impl From<$type> for Json {
            fn from($value: $type) -> Self {
                $json
            }
        })*
    };
}
from! {
    bool: value => Self::Bool(value);
    u16: value => Self::Int(value.into());
    u32: value => Self::Int(value.into());
    u64: value => Self::Int(value);
    usize: value => Self::Int(value as u64);
    f64: value => Self::Num(value);
    &str: value => Self::Str(value.to_owned());
    String: value => Self::Str(value);
    Vec<Json>: value => Self::Arr(value);
}

impl<T: Into<Self>> From<Option<T>> for Json {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(value) => write!(f, "{value}"),
            Self::Int(number) => write!(f, "{number}"),
            Self::Num(number) if number.is_finite() => write!(f, "{number}"),
            Self::Null | Self::Num(_) => f.write_str("null"),
            Self::Str(text) => quote(f, text),
            Self::Arr(items) => {
                f.write_char('[')?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_char(']')
            }
            Self::Obj(fields) => {
                f.write_char('{')?;
                for (i, (key, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    quote(f, key)?;
                    write!(f, ":{value}")?;
                }
                f.write_char('}')
            }
        }
    }
}

fn quote(f: &mut fmt::Formatter<'_>, text: &str) -> fmt::Result {
    f.write_char('"')?;
    for c in text.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            c if text::needs_escape(c) => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    write!(f, "\\u{unit:04x}")?;
                }
            }
            c => f.write_char(c)?,
        }
    }
    f.write_char('"')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_what_other_parsers_expect() {
        let hostile = "q\"\\\n\r\t\u{1}\u{1b}[31m\u{7f}\u{9b}\u{202e}\u{e0041}é😀";
        let json = Json::object([
            ("text", hostile.into()),
            ("big", u64::MAX.into()),
            ("float", (-2.5).into()),
            ("nan", f64::NAN.into()),
            ("none", None::<u32>.into()),
            ("list", vec![true.into(), Json::object([])].into()),
        ]);
        let text = json.to_string();
        assert!(!text.contains(text::needs_escape), "{text}");
        let other: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(other["text"], hostile);
        assert_eq!(other["big"], u64::MAX);
        assert_eq!(other["float"], -2.5);
        assert!(other["nan"].is_null() && other["none"].is_null());
        assert_eq!(other["list"], serde_json::json!([true, {}]));
    }

    #[test]
    fn lookups() {
        let mut json = Json::parse(r#"{"a":{"b":"x","n":2,"f":1.5},"l":[1,2]}"#).unwrap();
        assert_eq!(json.text("a.b"), Some("x"));
        assert_eq!(
            (json.whole("a.n"), json.number("a.n")),
            (Some(2), Some(2.0))
        );
        assert_eq!((json.whole("a.f"), json.number("a.f")), (None, Some(1.5)));
        assert_eq!(json.list("l").len(), 2);
        assert_eq!((json.text("a.b.c"), json.text("nope")), (None, None));
        assert_eq!(json.take("l").unwrap().to_string(), "[1,2]");
        assert!(json.at("l").is_none());
    }

    #[test]
    fn cleaning_reaches_everything() {
        let json = r#"{"a\u001b[1m":["\u001b]0;t\u0007x\n",{"b":"\u202ey"}],"n":1}"#;
        let clean = Json::parse(json).unwrap().cleaned();
        assert_eq!(clean.to_string(), r#"{"a":["x\n",{"b":"y"}],"n":1}"#);
    }
}
