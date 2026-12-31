//! Addresses: which ones are on this computer, and paths in `file://` ones.

#![forbid(unsafe_code)]

use std::{
    ffi::OsString,
    fmt::Write,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// What the browser reaches without a flag. Chromium resolves these names itself, so neither DNS
/// nor `/etc/hosts` can point them elsewhere.
const LOCAL: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// Why an address is not opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Denied {
    /// It is on another computer, and `--allow-remote` would let it pass.
    Remote(String),
    /// Nothing would let it pass.
    Never(String),
}

fn never(why: &str) -> Denied {
    Denied::Never(why.to_owned())
}

/// `localhost:3000/path`, as people write it. The scheme is added.
pub(super) fn with_scheme(input: &str) -> Option<String> {
    let has_host = |host: &&str| {
        let rest = input.strip_prefix(*host);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/', '?', '#']))
    };
    LOCAL
        .iter()
        .any(has_host)
        .then(|| format!("http://{input}"))
}

/// The scheme in lowercase, or an empty text.
pub(super) fn scheme(url: &str) -> String {
    let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme);
    scheme.to_ascii_lowercase()
}

/// Checks an `http://` or `https://` address. It is refused if there is any doubt about which host
/// the browser would connect to.
pub(super) fn check_web(url: &str, allow_remote: bool) -> Result<(), Denied> {
    let is_odd = |c: char| c.is_control() || c.is_whitespace() || c == '\\';
    if url.contains(is_odd) {
        return Err(never(
            "the URL has white space, control characters or backslashes in it",
        ));
    }
    let rest = match url.split_once("://") {
        Some((scheme, rest))
            if ["http", "https"]
                .iter()
                .any(|s| scheme.eq_ignore_ascii_case(s)) =>
        {
            rest
        }
        _ => return Err(never("only http://, https:// and file:// can be opened")),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err(never("the URL has a user name or a password in it"));
    }
    let host = host(authority).ok_or_else(|| never("the URL has no valid host"))?;
    if allow_remote || LOCAL.contains(&host.as_str()) {
        Ok(())
    } else {
        Err(Denied::Remote(host))
    }
}

/// The host in lowercase, without the port.
fn host(authority: &str) -> Option<String> {
    let (host, port) = match authority.find(']') {
        Some(end) if authority.starts_with('[') => authority.split_at_checked(end + 1)?,
        _ => authority.split_at_checked(authority.find(':').unwrap_or(authority.len()))?,
    };
    let is_port = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    let is_valid =
        !host.is_empty() && (port.is_empty() || port.strip_prefix(':').is_some_and(is_port));
    is_valid.then(|| host.to_ascii_lowercase())
}

/// The path in a `file://` address. `None` if there is a host, or anything that Chromium might
/// understand differently.
pub(super) fn file_path(url: &str) -> Option<PathBuf> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    let mut bytes = path.split(['?', '#']).next()?.bytes();
    let mut out = Vec::with_capacity(path.len());
    while let Some(byte) = bytes.next() {
        out.push(if byte == b'%' {
            let digits = [bytes.next()?, bytes.next()?];
            let digits = str::from_utf8(&digits).ok()?;
            let byte = u8::from_str_radix(digits, 16).ok()?;
            // Chromium keeps an escaped slash escaped, so this would be the path of another file.
            Some(byte).filter(|b| *b != b'/')?
        } else {
            byte
        });
    }
    let is_plain = out.starts_with(b"/") && !out.contains(&0);
    is_plain.then(|| OsString::from_vec(out).into())
}

/// The part of an address from the first `?` or `#` on.
pub(super) fn suffix(url: &str) -> &str {
    let at = url.find(['?', '#']);
    at.and_then(|at| url.get(at..)).unwrap_or_default()
}

/// The `file://` address of an absolute path.
pub(super) fn file_url(path: &Path) -> String {
    let mut url = "file://".to_owned();
    for byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(byte) {
            url.push(char::from(*byte));
        } else {
            // Writing to a string cannot fail.
            let _ = write!(url, "%{byte:02X}");
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_needs_no_flag() {
        for url in [
            "http://127.0.0.1:3000/a?b#c",
            "http://LOCALHOST",
            "HTTPS://localhost:8443/",
            "http://[::1]:80/x",
            "http://localhost?q",
        ] {
            assert_eq!(check_web(url, false), Ok(()), "{url}");
        }
    }

    #[test]
    fn other_computers_need_a_flag() {
        for (url, host) in [
            ("https://example.com", "example.com"),
            ("http://localhost.evil.com", "localhost.evil.com"),
            ("http://127.0.0.1.evil.com/", "127.0.0.1.evil.com"),
            ("http://0.0.0.0/", "0.0.0.0"),
            ("http://127.1/", "127.1"),
            ("http://2130706433/", "2130706433"),
            ("http://%6cocalhost/", "%6cocalhost"),
            ("http://localhost./", "localhost."),
            ("http://app.localhost/", "app.localhost"),
            ("http://169.254.169.254/latest", "169.254.169.254"),
            ("http://[fe80::1]/", "[fe80::1]"),
        ] {
            assert_eq!(
                check_web(url, false),
                Err(Denied::Remote(host.into())),
                "{url}"
            );
            assert_eq!(check_web(url, true), Ok(()), "{url}");
        }
    }

    #[test]
    fn tricks_are_always_refused() {
        for url in [
            "http://localhost@example.com/",
            "http://localhost\\@evil.com/",
            "http://local\thost/",
            "http:///x",
            "http://",
            "http://[::1]evil.com/",
            "http://localhost:80x/",
            "http://localhost:80:90/",
            "javascript:alert(1)",
            "chrome://settings",
            "data:text/html,x",
            "ftp://localhost/",
        ] {
            assert!(
                matches!(check_web(url, true), Err(Denied::Never(_))),
                "{url}"
            );
        }
    }

    #[test]
    fn the_scheme_can_be_left_out_for_this_computer() {
        for input in ["localhost:3000", "localhost", "127.0.0.1/x", "[::1]:80"] {
            assert_eq!(with_scheme(input), Some(format!("http://{input}")));
        }
        for input in [
            "localhost.html",
            "example.com",
            "index.html",
            "127.0.0.1.evil.com",
        ] {
            assert_eq!(with_scheme(input), None);
        }
    }

    #[test]
    fn paths_survive_the_way_to_an_address_and_back() {
        for path in ["/a/b c.html", "/a/ü%2F#?.html", "/a/\u{1b}\n.html", "/"] {
            let url = file_url(Path::new(path));
            assert!(url.is_ascii() && !url.contains([' ', '#', '?']), "{url}");
            assert_eq!(file_path(&url).unwrap(), Path::new(path));
        }
        let odd = PathBuf::from(OsString::from_vec(b"/a\xff.html".to_vec()));
        assert_eq!(file_path(&file_url(&odd)), Some(odd));
        assert_eq!(
            file_path("FILE://localhost/a%20b?q#f").unwrap(),
            Path::new("/a b")
        );
        assert_eq!(suffix("file:///a?q#f"), "?q#f");
        for bad in [
            "file://server/x.html",
            "file://",
            "file:/x",
            "http://localhost/x",
            "file:///a%2Fb",
            "file:///a%00b",
            "file:///a%2",
            "file:///a%zz",
        ] {
            assert_eq!(file_path(bad), None, "{bad}");
        }
    }
}
