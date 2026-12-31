//! A visit to one page: the whole way from the pool to the answer.

#![forbid(unsafe_code)]

use crate::{
    Address, Audit, Error, Json, Launch, Output, Result, View, audit,
    page::{Journal, Page, Picture},
    pool::Lease,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// Everything that is needed to look at one page.
///
/// ```no_run
/// use cdppool_core::{Launch, View, Visit, Workspace};
/// use std::time::Duration;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let launch = Launch {
///     state_dir: "/home/user/.cache/cdppool".into(),
///     daemon: std::env::current_exe()?,
///     browser: None,
///     idle: Duration::from_secs(300),
///     sandbox: true,
/// };
/// let workspace = Workspace::open(None, &launch.state_dir)?;
/// let visit = Visit {
///     launch: &launch,
///     address: &workspace.page("localhost:3000", false)?,
///     view: View::default(),
///     timeout: Duration::from_secs(30),
/// };
/// let (visited, shot) = visit.shot(&workspace.output("home.png".as_ref())?, None)?;
/// println!("{} is {} x {}", visited.url, shot.width, shot.height);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Visit<'a> {
    /// The browser to use.
    pub launch: &'a Launch,
    /// The page to open.
    pub address: &'a Address,
    /// The window that the page sees.
    pub view: View,
    /// For everything together, including the start of a browser.
    pub timeout: Duration,
}

/// What happened on the way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visited {
    /// Where the page ended up after redirects.
    pub url: String,
    /// `None` for files.
    pub http_status: Option<u16>,
    /// How many requests of the page were refused.
    pub blocked_requests: u64,
    /// The first 10 different ones.
    pub blocked_urls: Vec<String>,
    /// The browser had to be started first.
    pub cold: bool,
    /// From the first step to the last.
    pub elapsed: Duration,
}

/// A screenshot that was saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shot {
    /// The file.
    pub path: PathBuf,
    /// In device pixels.
    pub width: u32,
    /// In device pixels.
    pub height: u32,
    /// The size of the file.
    pub bytes: u64,
    /// The page is larger than the picture.
    pub truncated: bool,
}

impl Visit<'_> {
    /// Saves a screenshot of the window, or of the whole page up to `full_height` device pixels.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] if the page leads to a place that it may not go to, [`Error::Page`] if it
    /// does not load, [`Error::Browser`] if there is no browser, [`Error::Timeout`], and
    /// [`Error::Io`] if the file cannot be written.
    pub fn shot(&self, output: &Output, full_height: Option<u32>) -> Result<(Visited, Shot)> {
        let (mut visited, picture) =
            self.open(|page| page.capture(full_height), |picture, _| picture)?;
        let Picture {
            png,
            width,
            height,
            is_truncated,
        } = picture;
        let start = Instant::now();
        output.write(&png)?;
        visited.elapsed += start.elapsed();
        let shot = Shot {
            path: output.path().to_owned(),
            width,
            height,
            bytes: png.len() as u64,
            truncated: is_truncated,
        };
        Ok((visited, shot))
    }

    /// Looks for layout problems, broken images and errors of scripts.
    ///
    /// # Errors
    ///
    /// The same as for [`Visit::shot`]. Problems of the page are no error.
    pub fn audit(&self) -> Result<(Visited, Audit)> {
        self.open(audit::measure, Audit::with)
    }

    /// Runs a script in the page and returns its value, or that of its promise.
    ///
    /// # Errors
    ///
    /// The same as for [`Visit::shot`], and [`Error::Page`] if the script fails.
    pub fn eval(&self, script: &str) -> Result<(Visited, Json)> {
        self.open(|page| page.evaluate(script), |value, _| value.cleaned())
    }

    /// Opens the page, does something with it, closes it, and finishes with what is known then.
    fn open<T>(
        &self,
        act: impl FnOnce(&mut Page<'_>) -> Result<T>,
        finish: impl FnOnce(T, &mut Journal) -> T,
    ) -> Result<(Visited, T)> {
        let start = Instant::now();
        self.view.check()?;
        let deadline = start.checked_add(self.timeout);
        let deadline = deadline.ok_or_else(|| Error::invalid("the time limit is too long"))?;
        let mut lease = Lease::take(self.launch, deadline)?;
        let mut page = Page::open(&mut lease.connection, &self.view, self.address, deadline)?;
        let result = act(&mut page);
        // Closed in any case, and then the error counts.
        let mut journal = page.close();
        let result = finish(result?, &mut journal);
        let visited = Visited {
            url: crate::line(&journal.url),
            http_status: journal.http_status,
            blocked_requests: journal.blocked,
            blocked_urls: journal.blocked_urls,
            cold: lease.is_cold,
            elapsed: start.elapsed(),
        };
        Ok((visited, result))
    }
}
