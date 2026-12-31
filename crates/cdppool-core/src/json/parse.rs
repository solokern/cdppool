//! Reads JSON. Messages can be 64 MiB long, so strings are copied in whole spans.

#![forbid(unsafe_code)]

use super::Json;

/// Deeper values would overflow the stack.
const MAX_DEPTH: usize = 256;

pub(super) fn parse(text: &str) -> Option<Json> {
    let mut parser = Parser { rest: text };
    let value = parser.value(0)?;
    parser.space();
    parser.rest.is_empty().then_some(value)
}

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
    }

    /// Consumes `token` if it comes next.
    fn eat(&mut self, token: &str) -> Option<()> {
        self.rest = self.rest.strip_prefix(token)?;
        Some(())
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        match self.rest.as_bytes().first()? {
            b'n' => self.eat("null").map(|()| Json::Null),
            b't' => self.eat("true").map(|()| Json::Bool(true)),
            b'f' => self.eat("false").map(|()| Json::Bool(false)),
            b'"' => self.string().map(Json::Str),
            b'[' => {
                let mut items = Vec::new();
                self.items("[", "]", |parser| {
                    items.push(parser.value(depth + 1)?);
                    Some(())
                })?;
                Some(Json::Arr(items))
            }
            b'{' => {
                let mut fields = Vec::new();
                self.items("{", "}", |parser| {
                    parser.space();
                    let key = parser.string()?;
                    parser.space();
                    parser.eat(":")?;
                    fields.push((key, parser.value(depth + 1)?));
                    Some(())
                })?;
                Some(Json::Obj(fields))
            }
            _ => self.number(),
        }
    }

    fn items(
        &mut self,
        open: &str,
        close: &str,
        mut item: impl FnMut(&mut Self) -> Option<()>,
    ) -> Option<()> {
        self.eat(open)?;
        self.space();
        if self.eat(close).is_some() {
            return Some(());
        }
        loop {
            item(self)?;
            self.space();
            if self.eat(close).is_some() {
                return Some(());
            }
            self.eat(",")?;
        }
    }

    fn number(&mut self) -> Option<Json> {
        let is_part = |c: char| matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E');
        let end = self.rest.find(|c| !is_part(c)).unwrap_or(self.rest.len());
        let (number, rest) = self.rest.split_at_checked(end)?;
        // Rust also reads `+1`, `.5` and `1.`, which JSON does not have.
        let digits = number.strip_prefix('-').unwrap_or(number).as_bytes();
        if !digits.first()?.is_ascii_digit() || !digits.last()?.is_ascii_digit() {
            return None;
        }
        self.rest = rest;
        match number.parse() {
            Ok(whole) => Some(Json::Int(whole)),
            Err(_) => number.parse().ok().map(Json::Num),
        }
    }

    fn string(&mut self) -> Option<String> {
        self.eat("\"")?;
        let mut out = String::new();
        loop {
            let (span, rest) = self.rest.split_at_checked(self.rest.find(['"', '\\'])?)?;
            out.push_str(span);
            self.rest = rest;
            if self.eat("\"").is_some() {
                return Some(out);
            }
            self.eat("\\")?;
            let mut chars = self.rest.chars();
            let escape = chars.next()?;
            self.rest = chars.as_str();
            out.push(match escape {
                '"' | '\\' | '/' => escape,
                'b' => '\u{8}',
                'f' => '\u{c}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'u' => self.unicode()?,
                _ => return None,
            });
        }
    }

    fn hex(&mut self) -> Option<u32> {
        let (digits, rest) = self.rest.split_at_checked(4)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.rest = rest;
        u32::from_str_radix(digits, 16).ok()
    }

    /// Half of a surrogate pair is legal in JavaScript but not in Rust, so it is replaced.
    fn unicode(&mut self) -> Option<char> {
        let high = self.hex()?;
        if (0xd800..0xdc00).contains(&high) {
            let before = self.rest;
            if self.eat("\\u").is_some() {
                let low = self.hex()?;
                if (0xdc00..0xe000).contains(&low) {
                    return char::from_u32(0x1_0000 + ((high - 0xd800) << 10) + (low - 0xdc00));
                }
                self.rest = before;
            }
        }
        Some(char::from_u32(high).unwrap_or(char::REPLACEMENT_CHARACTER))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let text = r#"{"a":[1,-2.5,true,null,[]],"b":{"c":"x\"\\\n\u0001é"}}"#;
        let value = parse(&format!(" {text}\n")).unwrap();
        assert_eq!(value.to_string(), text);
        assert_eq!(value.text("b.c"), Some("x\"\\\n\u{1}é"));
    }

    #[test]
    fn numbers_keep_their_precision() {
        assert_eq!(parse("18446744073709551615"), Some(Json::Int(u64::MAX)));
        assert_eq!(parse("-1"), Some(Json::Num(-1.0)));
        assert_eq!(parse("1e3"), Some(Json::Num(1000.0)));
    }

    #[test]
    fn unicode_escapes() {
        let text = parse(r#""\ud83d\ude00 \ud800x \ud800\u0041 \u00e9""#);
        assert_eq!(text, Some(Json::Str("😀 \u{fffd}x \u{fffd}A é".into())));
    }

    #[test]
    fn damaged_input_is_no_value() {
        for bad in [
            "",
            "{",
            "[1,]",
            "[1 2]",
            "{\"a\"}",
            "{\"a\":1,}",
            "\"x",
            "1 2",
            "nul",
            "\"\\u12\"",
            "\"\\",
            "\"\\x\"",
            "+1",
            ".5",
            "1.",
            "-",
            "--1",
            "é",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse(&"[".repeat(100_000)), None);
    }
}
