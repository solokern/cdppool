//! What a page does while it is open.

#![forbid(unsafe_code)]

use super::Page;
use crate::{
    Error, Result,
    json::Json,
    policy::Purpose,
    text::{line, shorten},
};
use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write,
};

/// A page can log forever. This many problems of each kind are enough to know what is wrong.
pub(crate) const MAX_PER_CHECK: usize = 25;
const MAX_BLOCKED: usize = 10;
/// How many refused images are remembered. Nobody sees this list, so it can be longer.
const MAX_BLOCKED_IMAGES: usize = 256;
/// How much of an address `js/audit.js` reports for a broken image.
const IMAGE_URL: usize = 200;

/// Something that went wrong in the page. Clean and ready to be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Issue {
    pub(crate) check: &'static str,
    /// Where in the source, as far as the browser knows.
    pub(crate) location: String,
    pub(crate) detail: String,
}

/// Everything worth to know about a page after it is gone.
#[derive(Default)]
pub(crate) struct Journal {
    /// Where the page ended up.
    pub(crate) url: String,
    /// The HTTP status of the document. `None` for files.
    pub(crate) http_status: Option<u16>,
    /// How many requests the rules have refused.
    pub(crate) blocked: u64,
    /// The first few of them, each one once.
    pub(crate) blocked_urls: Vec<String>,
    /// The images among them, as [`image_key`] writes them.
    blocked_images: HashSet<String>,
    /// The first of each kind.
    pub(crate) issues: Vec<Issue>,
    /// How many there were of each kind.
    pub(crate) counts: BTreeMap<&'static str, u64>,
}

impl Journal {
    fn note(&mut self, check: &'static str, location: &str, detail: &str) {
        *self.counts.entry(check).or_default() += 1;
        let issue = Issue {
            check,
            location: shorten(&line(location), 300),
            detail: shorten(&line(detail), 500),
        };
        let known = self.issues.iter().filter(|other| other.check == check);
        // A message that comes in a loop is listed once.
        if known.clone().count() < MAX_PER_CHECK && !self.issues.contains(&issue) {
            self.issues.push(issue);
        }
    }

    fn note_blocked(&mut self, url: &str, why: &str) {
        self.blocked += 1;
        self.note("blocked_request", url, why);
        let url = shorten(&line(url), 300);
        if self.blocked_urls.len() < MAX_BLOCKED && !self.blocked_urls.contains(&url) {
            self.blocked_urls.push(url);
        }
    }

    pub(crate) fn note_blocked_image(&mut self, url: &str) {
        if self.blocked_images.len() < MAX_BLOCKED_IMAGES {
            self.blocked_images.insert(image_key(url));
        }
    }

    /// True if the rules have refused this image, or if there were too many to remember them all.
    /// Then nobody can tell, and silence is better than a false alarm.
    pub(crate) fn may_have_blocked_image(&self, url: &str) -> bool {
        self.blocked_images.len() >= MAX_BLOCKED_IMAGES
            || self.blocked_images.contains(&image_key(url))
    }
}

/// What the address in a request and that of an `<img>` have in common: the browser does not send
/// the fragment, and the audit cuts off what is long.
fn image_key(url: &str) -> String {
    let sent = url.split('#').next().unwrap_or_default();
    line(sent).chars().take(IMAGE_URL).collect()
}

impl Page<'_> {
    pub(super) fn on_event(&mut self, event: &Json) -> Result<()> {
        let nothing = Json::Null;
        let params = event.at("params").unwrap_or(&nothing);
        let is_main = params.text("frameId") == Some(self.target.as_str());
        match event.text("method").unwrap_or_default() {
            "Fetch.requestPaused" => self.decide(params)?,
            "Page.frameNavigated" if params.text("frame.parentId").is_none() => {
                self.on_document(params);
            }
            "Page.lifecycleEvent"
                if is_main
                    && params.text("name") == Some("load")
                    && params.text("loaderId") == self.loader.as_deref() =>
            {
                self.is_loaded = true;
            }
            "Page.javascriptDialogOpening" => {
                // A page with an open dialog does nothing else.
                let no = Json::object([("accept", false.into())]);
                self.post("Page.handleJavaScriptDialog", no)?;
            }
            "Network.requestWillBeSent" => {
                self.requests
                    .extend(params.text("requestId").map(str::to_owned));
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                self.requests
                    .remove(params.text("requestId").unwrap_or_default());
            }
            "Network.responseReceived" if is_main && params.text("type") == Some("Document") => {
                let from_web = params
                    .text("response.url")
                    .is_some_and(|u| u.starts_with("http"));
                let status = params.whole("response.status").filter(|_| from_web);
                self.document_status = status.and_then(|status| u16::try_from(status).ok());
            }
            "Runtime.exceptionThrown" => {
                let details = params.at("exceptionDetails").unwrap_or(&nothing);
                let location = place(details);
                self.journal
                    .note("exception", &location, exception(details));
            }
            "Runtime.consoleAPICalled"
                if matches!(params.text("type"), Some("error" | "assert")) =>
            {
                let said: Vec<_> = params.list("args").iter().map(describe).collect();
                let frame = params.list("stackTrace.callFrames").first();
                let location = place(frame.unwrap_or(&nothing));
                self.journal
                    .note("console_error", &location, &said.join(" "));
            }
            "Log.entryAdded" if params.text("entry.level") == Some("error") => {
                self.on_log(params.at("entry").unwrap_or(&nothing));
            }
            "Inspector.targetCrashed" => {
                self.failure = Some(Error::page("the page crashed. It may need too much memory"));
            }
            "Inspector.detached" => {
                self.failure = Some(Error::browser("the page was closed from outside"));
            }
            _ => {}
        }
        Ok(())
    }

    /// The main frame has a new document.
    fn on_document(&mut self, params: &Json) {
        self.loader = params.text("frame.loaderId").map(str::to_owned);
        self.is_loaded = false;
        self.world = None;
        self.unreachable = params.text("frame.unreachableUrl").map(str::to_owned);
        let url = params.text("frame.url").unwrap_or_default();
        url.clone_into(&mut self.journal.url);
        self.journal.http_status = self.document_status.take();
        if url.starts_with("http") {
            self.rules.forget_folder();
        }
    }

    /// Messages of the browser itself, such as a 404 or a violated policy.
    fn on_log(&mut self, entry: &Json) {
        let url = entry.text("url").unwrap_or_default();
        let text = entry.text("text").unwrap_or_default();
        // Browsers ask for this icon on their own, and what the rules refuse is noted already.
        if !url.ends_with("/favicon.ico") && !text.contains("ERR_BLOCKED_BY_CLIENT") {
            self.journal.note("console_error", &place(entry), text);
        }
    }

    /// Applies the rules to a request before it is sent.
    fn decide(&mut self, params: &Json) -> Result<()> {
        let url = params.text("request.url").unwrap_or_default();
        let is_document = params.text("resourceType") == Some("Document");
        let is_main = params.text("frameId") == Some(self.target.as_str());
        let purpose = match (is_document, is_main) {
            (true, true) => Purpose::Page,
            (true, false) => Purpose::Frame,
            (false, _) => Purpose::Part,
        };
        let is_redirect = params.text("redirectedRequestId").is_some();
        let verdict = self.rules.check(url, purpose, is_redirect);
        let id = params.text("requestId").unwrap_or_default();
        let mut answer = Json::object([("requestId", id.into())]);
        let Err(why) = verdict else {
            return self.post("Fetch.continueRequest", answer);
        };
        answer.set("errorReason", "BlockedByClient");
        self.post("Fetch.failRequest", answer)?;
        if self.rules.is_missing(url) {
            // Nothing was refused. The page has a wrong link.
            if purpose == Purpose::Page {
                let url = shorten(url, 200);
                self.failure = Some(Error::page(format!(
                    "the page leads to {url}: no such file"
                )));
            } else {
                self.journal
                    .note("console_error", url, "there is no such file");
            }
        } else if purpose == Purpose::Page {
            let url = shorten(url, 200);
            self.failure = Some(Error::refused(format!("the page leads to {url}: {why}")));
        } else {
            self.journal.note_blocked(url, &why);
            if params.text("resourceType") == Some("Image") {
                self.journal.note_blocked_image(url);
            }
        }
        Ok(())
    }
}

/// The message of an exception, without the stack.
pub(super) fn exception(details: &Json) -> &str {
    let text = details
        .text("exception.description")
        .or_else(|| details.text("exception.value"))
        .or_else(|| details.text("text"));
    without_stack(text.unwrap_or("unknown exception"))
}

fn without_stack(text: &str) -> &str {
    text.split_once("\n    at ")
        .map_or(text, |(message, _)| message)
}

/// `url:line:column`, with numbers that start at 1 as in an editor.
fn place(at: &Json) -> String {
    let mut place = at.text("url").unwrap_or_default().to_owned();
    if let (false, Some(line)) = (place.is_empty(), at.whole("lineNumber")) {
        // Writing to a string cannot fail.
        let _ = write!(place, ":{}", line.saturating_add(1));
        if let Some(column) = at.whole("columnNumber") {
            let _ = write!(place, ":{}", column.saturating_add(1));
        }
    }
    place
}

/// An argument of `console.error`.
fn describe(value: &Json) -> String {
    match value.at("value") {
        Some(Json::Str(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => without_stack(value.text("description").unwrap_or("undefined")).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(text: &str) -> Json {
        Json::parse(text).unwrap()
    }

    #[test]
    fn arguments_of_the_console_are_readable() {
        for (argument, text) in [
            (r#"{"type":"string","value":"boom"}"#, "boom"),
            (r#"{"type":"number","value":3}"#, "3"),
            (
                r#"{"description":"Error: x\n    at f (a.js:1:2)"}"#,
                "Error: x",
            ),
            (r#"{"type":"undefined"}"#, "undefined"),
        ] {
            assert_eq!(describe(&json(argument)), text);
        }
    }

    #[test]
    fn places_count_from_one() {
        for (at, text) in [
            (
                r#"{"url":"http://x/a.js","lineNumber":0,"columnNumber":4}"#,
                "http://x/a.js:1:5",
            ),
            (r#"{"url":"http://x/a.js"}"#, "http://x/a.js"),
            (r#"{"url":"","lineNumber":3}"#, ""),
            ("{}", ""),
        ] {
            assert_eq!(place(&json(at)), text);
        }
    }

    #[test]
    fn a_noisy_page_is_cut_short_but_counted() {
        let mut journal = Journal::default();
        for _ in 0..40 {
            journal.note("console_error", "", &"x\x1b[2J".repeat(600));
        }
        assert_eq!(journal.issues.len(), 1);
        for n in 0..40 {
            journal.note("console_error", "", &n.to_string());
        }
        journal.note("exception", "", "late");
        assert_eq!(journal.issues.len(), MAX_PER_CHECK + 1);
        assert_eq!(journal.counts["console_error"], 80);
        assert_eq!(journal.issues[0].detail.chars().count(), 501);
        assert!(!journal.issues[0].detail.contains('\x1b'));
        for n in 0..30 {
            journal.note_blocked(&format!("http://x/{}", n % 12), "no");
        }
        assert_eq!(
            (journal.blocked, journal.blocked_urls.len()),
            (30, MAX_BLOCKED)
        );
    }

    #[test]
    fn refused_images_are_recognized() {
        let mut journal = Journal::default();
        let long = |length: usize| format!("https://x/{}", "a".repeat(length - 10));
        journal.note_blocked_image(&long(400));
        journal.note_blocked_image("https://x/icons.svg");
        for (url, is_blocked) in [
            (long(400).as_str(), true),
            // The audit reports no more than this.
            (&long(IMAGE_URL), true),
            (&long(IMAGE_URL - 1), false),
            ("https://x/icons.svg#home", true),
            ("https://x/icons.svg?2", false),
            ("", false),
        ] {
            assert_eq!(journal.may_have_blocked_image(url), is_blocked, "{url}");
        }
        for n in 0..2 * MAX_BLOCKED_IMAGES {
            journal.note_blocked_image(&format!("https://x/{n}"));
        }
        assert_eq!(journal.blocked_images.len(), MAX_BLOCKED_IMAGES);
        assert!(journal.may_have_blocked_image("https://x/511"));
    }
}
