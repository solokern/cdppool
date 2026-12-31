//! Text that is safe to print, whoever wrote it.
//!
//! Pages choose the text of their console, their exceptions and their elements. Printed as it is,
//! it could move the cursor, set the clipboard, retitle the window, or show one word and mean
//! another. An agent would also read characters that a person cannot see.

#![forbid(unsafe_code)]

use std::{fmt::Write, iter::Peekable, path::Path, str::Chars};

/// One line without escape sequences, control characters and marks that reorder or hide text.
///
/// ```
/// assert_eq!(cdppool_core::line("\u{1b}[31mred\u{1b}[0m\nnext"), "red next");
/// ```
#[must_use]
pub fn line(text: &str) -> String {
    clean(text, |_| ' ')
}

/// The same for text whose lines matter: line breaks and tabs stay.
#[must_use]
pub fn lines(text: &str) -> String {
    clean(text, |c| if c == '\r' { '\n' } else { c })
}

fn clean(text: &str, space: impl Fn(char) -> char) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.next_if_eq(&'\n').is_some() => out.push(space('\n')),
            '\n' | '\r' | '\t' => out.push(space(c)),
            '\u{1b}' => skip_escape(&mut chars),
            '\u{9b}' => skip_control(&mut chars),
            '\u{90}' | '\u{98}' | '\u{9d}'..='\u{9f}' => skip_string(&mut chars),
            c if c.is_control() || is_deceptive(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// What follows an ESC.
fn skip_escape(chars: &mut Peekable<Chars<'_>>) {
    match chars.peek() {
        Some('[') => {
            chars.next();
            skip_control(chars);
        }
        // OSC, DCS, SOS, PM and APC: a text of any length for the terminal.
        Some(']' | 'P' | 'X' | '^' | '_') => {
            chars.next();
            skip_string(chars);
        }
        _ => {
            while chars.next_if(|c| (' '..='/').contains(c)).is_some() {}
            chars.next_if(|c| ('0'..='~').contains(c));
        }
    }
}

/// A control sequence (CSI): parameters up to a final letter or symbol.
fn skip_control(chars: &mut Peekable<Chars<'_>>) {
    while chars.next_if(|c| (' '..='?').contains(c)).is_some() {}
    chars.next_if(|c| ('@'..='~').contains(c));
}

/// A control string, such as a window title or a link: up to BEL or the string terminator.
fn skip_string(chars: &mut Peekable<Chars<'_>>) {
    while let Some(c) = chars.next() {
        match c {
            '\u{7}' | '\u{9c}' => return,
            '\u{1b}' => {
                chars.next_if_eq(&'\\');
                return;
            }
            _ => {}
        }
    }
}

/// Characters that reorder text or cannot be seen. The two joiners (U+200C and U+200D) are not
/// among them, because emoji and several languages need them.
fn is_deceptive(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// True for anything that must be written as an escape in JSON.
pub(crate) fn needs_escape(c: char) -> bool {
    c.is_control() || is_deceptive(c)
}

/// True for characters without a width, which could make two names look the same.
pub(crate) fn is_invisible(c: char) -> bool {
    is_deceptive(c) || matches!(c, '\u{200c}' | '\u{200d}')
}

/// A path for messages. A file name can hold anything, so what [`line()`] would remove is spelled
/// out instead: the name should still be recognizable.
///
/// ```
/// assert_eq!(cdppool_core::shown("a\u{1b}[2J.png".as_ref()), r"a\u{1b}[2J.png");
/// ```
#[must_use]
pub fn shown(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || is_invisible(c) {
            // Writing to a string cannot fail.
            let _ = write!(out, "{}", c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// At most `limit` characters, with a mark where something is missing.
pub(crate) fn shorten(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        None => text.to_owned(),
        Some((end, _)) => format!("{}…", text.get(..end).unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_text_cannot_drive_the_terminal() {
        for (raw, clean) in [
            ("a\r\nb\tc", "a b c"),
            ("\x1b[31mred\x1b[0m é", "red é"),
            ("\x1b[2J\x1b[1;1Hx", "x"),
            ("\x1b[38;2;1;2;3;4mx", "x"),
            ("\x1b]0;title\x07x", "x"),
            ("\x1b]8;;http://e\x1b\\link\x1b]8;;\x1b\\", "link"),
            ("\x1b]52;c;ZXZpbA==\x07x", "x"),
            ("\x1bP1$r0m\x1b\\x", "x"),
            ("\x1b_app\u{9c}x", "x"),
            ("\x1b(0x", "x"),
            ("\x1b#8x\x1bcy", "xy"),
            ("\u{9b}31mx\x08\x07\x7f\x1b", "x"),
            ("\u{9d}0;title\u{9c}x", "x"),
            ("\u{90}q\u{9c}x\u{85}", "x"),
            ("\x1b[31", ""),
            ("\x1b]never ends", ""),
            ("user\u{202e}gnp.exe\u{2066}", "usergnp.exe"),
            ("a\u{200b}b\u{feff}c\u{ad}d", "abcd"),
            ("hidden\u{e0049}\u{e0047}", "hidden"),
            (
                "👩\u{200d}💻 می\u{200c}خواهم",
                "👩\u{200d}💻 می\u{200c}خواهم",
            ),
        ] {
            assert_eq!(line(raw), clean, "{raw:?}");
        }
    }

    #[test]
    fn lines_keep_their_layout() {
        assert_eq!(lines("a\r\n\tb\x1b[0m\rc\n"), "a\n\tb\nc\n");
    }

    #[test]
    fn paths_stay_recognizable() {
        for (name, want) in [
            ("shots/größe 日本.png", "shots/größe 日本.png"),
            ("a\nb", r"a\u{a}b"),
            ("a\u{9b}2J", r"a\u{9b}2J"),
            ("gnp.\u{202e}exe", r"gnp.\u{202e}exe"),
            ("a\u{200d}b", r"a\u{200d}b"),
        ] {
            assert_eq!(shown(Path::new(name)), want);
        }
    }

    #[test]
    fn shortening_counts_characters() {
        assert_eq!(shorten("äöü", 3), "äöü");
        assert_eq!(shorten("äöü", 2), "äö…");
    }
}
