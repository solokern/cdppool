//! Navigation, and waiting until the page stands still.

#![forbid(unsafe_code)]

use super::Page;
use crate::{Error, Result, json::Json, text::shorten};
use std::time::{Duration, Instant};

/// Longest wait for a page without a fixed `wait`.
const CAP: Duration = Duration::from_millis(250);
/// The page stands still if nothing has changed for this many milliseconds.
const QUIET: u64 = 50;

impl Page<'_> {
    /// Loads the page and waits until it is ready to be looked at.
    pub(super) fn load(&mut self, url: &str) -> Result<()> {
        let opened = self.call("Page.navigate", Json::object([("url", url.into())]))?;
        if let Some(error) = opened.text("errorText").filter(|e| !e.is_empty()) {
            return Err(cannot_load(url, error));
        }
        loop {
            while !self.is_loaded {
                if !self.pump(self.deadline)? {
                    let url = shorten(url, 200);
                    return Err(Error::timeout(format!("{url} was loading")));
                }
            }
            match self.view.wait {
                Some(wait) => self.sleep(wait)?,
                None => self.settle()?,
            }
            if let Some(url) = self.unreachable.take() {
                return Err(cannot_load(&url, "the page went there by itself"));
            }
            // If a script has gone on to another page meanwhile, wait for that one.
            if self.is_loaded {
                return Ok(());
            }
        }
    }

    /// Waits for a fixed time. A wait beyond the time limit is cut short, to leave time for what
    /// the visit is for.
    fn sleep(&mut self, wait: Duration) -> Result<()> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        let reserve = (left / 2).min(Duration::from_secs(1));
        let until = Instant::now() + wait.min(left.saturating_sub(reserve));
        while self.pump(until)? {}
        Ok(())
    }

    /// Returns when fonts are ready, nothing is loading and the page has not changed for a moment.
    fn settle(&mut self) -> Result<()> {
        let end = (Instant::now() + CAP).min(self.deadline);
        loop {
            let left = end.saturating_duration_since(Instant::now()).as_millis();
            if left == 0 || !self.is_loaded {
                return Ok(());
            }
            // The world is gone if the page goes on to another one. `is_loaded` tells the caller.
            if let Some(world) = self.world(end)? {
                let script = format!("({})({QUIET}, {left})", include_str!("../js/settle.js"));
                self.run_until(&script, world, end)?;
            }
            if self.requests.is_empty() {
                return Ok(());
            }
            // The next event may be the end of the last request.
            self.pump(end)?;
        }
    }
}

fn cannot_load(url: &str, error: &str) -> Error {
    if error.contains("ERR_UNSAFE_REDIRECT") {
        // Chromium has the same rule as we do, and is faster.
        let url = shorten(url, 200);
        return Error::refused(format!(
            "{url} redirects to a place that the web cannot open"
        ));
    }
    let hint = match error.trim_start_matches("net::") {
        "ERR_CONNECTION_REFUSED" => ". Is the server running?",
        "ERR_ABORTED" => ". This is a download, or the answer was empty",
        "ERR_CERT_AUTHORITY_INVALID" => ". Try http:// or a certificate that this computer trusts",
        _ => "",
    };
    Error::page(format!("cannot load {}: {error}{hint}", shorten(url, 200)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_come_with_a_hint() {
        let text = |error| cannot_load("http://localhost:1/", error).to_string();
        assert_eq!(
            text("net::ERR_CONNECTION_REFUSED"),
            "cannot load http://localhost:1/: net::ERR_CONNECTION_REFUSED. Is the server running?"
        );
        assert!(text("net::ERR_ABORTED").contains("download"));
        assert!(text("net::ERR_FAILED").ends_with("ERR_FAILED"));
        assert!(text("net::ERR_UNSAFE_REDIRECT").starts_with("refused: "));
    }
}
