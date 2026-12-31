//! One page in a browser context of its own: opened, loaded, looked at and thrown away.
//!
//! | File | What |
//! | --- | --- |
//! | `mod` | The tab, and the conversation with it |
//! | `load` | Navigation, and waiting until the page stands still |
//! | `events` | What the page does meanwhile: requests, errors, dialogs, crashes |
//! | `script` | JavaScript, as the page or hidden from it |
//! | `capture` | Pictures |

#![forbid(unsafe_code)]

mod capture;
mod events;
mod load;
mod script;

pub(crate) use capture::Picture;
pub(crate) use events::{Journal, MAX_PER_CHECK};

use crate::{
    Error, Result,
    cdp::{Connection, Message},
    json::Json,
    policy::{Address, Rules},
};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// Chromium cannot draw a picture with an edge longer than this.
pub const MAX_PIXELS: u32 = 16_384;

/// What reaches a page that has to stay on this computer.
///
/// Every request is checked before it is sent, but only for the page itself. Web sockets, workers
/// and frames that Chromium moves to another process do not ask. So everything that is not for this
/// computer goes to a proxy that does not exist. `<-loopback>` takes back the exception for
/// loopback addresses that Chromium makes by itself, and then only the exact names are left.
const NO_PROXY: &str = "http://127.0.0.1:9";
const DIRECT: &str = "<-loopback>;localhost;127.0.0.1;[::1]";

/// How long to wait for the browser to throw a page away.
const CLOSE: Duration = Duration::from_secs(3);

/// The window that a page sees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// In CSS pixels.
    pub width: u32,
    /// In CSS pixels.
    pub height: u32,
    /// Device pixels per CSS pixel. 2 is a Retina screen.
    pub scale: f64,
    /// Whether the page is told that the user prefers dark colors.
    pub dark: bool,
    /// How long to wait after the page has loaded. `None` waits until it stands still, but not
    /// longer than 250 ms.
    pub wait: Option<Duration>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 800,
            scale: 2.0,
            dark: false,
            wait: None,
        }
    }
}

impl View {
    /// # Errors
    ///
    /// [`Error::Invalid`] if the picture of the window would be empty or larger than
    /// [`MAX_PIXELS`].
    pub fn check(&self) -> Result<()> {
        if !(0.25..=8.0).contains(&self.scale) {
            return Err(Error::invalid("the scale has to be between 0.25 and 8"));
        }
        let fits = |css: u32| css >= 16 && f64::from(css) * self.scale <= f64::from(MAX_PIXELS);
        if fits(self.width) && fits(self.height) {
            Ok(())
        } else {
            Err(Error::invalid(format!(
                "width and height have to be at least 16, and at most {MAX_PIXELS} after scaling"
            )))
        }
    }
}

pub(crate) struct Page<'a> {
    browser: &'a mut Connection,
    view: &'a View,
    deadline: Instant,
    /// What the page may load.
    rules: Rules,
    context: String,
    /// Also the id of the main frame.
    target: String,
    session: String,
    /// Requests of ours whose answer matters. The others are dropped on arrival.
    awaited: HashSet<u64>,
    replies: HashMap<u64, Result<Json, String>>,
    /// The JavaScript world of ours in the current document.
    world: Option<u64>,
    /// The id of the current document. Its load event is the one that counts.
    loader: Option<String>,
    is_loaded: bool,
    /// The HTTP status of the document that is about to come.
    document_status: Option<u16>,
    /// What the page is loading right now.
    requests: HashSet<String>,
    /// Ends the visit as soon as the events that led to it are handled.
    failure: Option<Error>,
    /// The page tried to go here, and Chromium shows an error page of its own instead.
    unreachable: Option<String>,
    journal: Journal,
}

impl<'a> Page<'a> {
    /// Opens a tab in a new context, prepares it and loads the page.
    pub(crate) fn open(
        browser: &'a mut Connection,
        view: &'a View,
        address: &Address,
        deadline: Instant,
    ) -> Result<Self> {
        let rules = address.rules().clone();
        // The context also ends with our connection, so nothing stays if we are killed.
        let mut params = Json::object([("disposeOnDetach", true.into())]);
        if !rules.allow_remote() {
            params.set("proxyServer", NO_PROXY);
            params.set("proxyBypassList", DIRECT);
        }
        let context = browser.call("Target.createBrowserContext", params, deadline)?;
        let mut page = Self {
            context: field(&context, "browserContextId")?,
            browser,
            view,
            deadline,
            rules,
            target: String::new(),
            session: String::new(),
            awaited: HashSet::new(),
            replies: HashMap::new(),
            world: None,
            loader: None,
            is_loaded: false,
            document_status: None,
            requests: HashSet::new(),
            failure: None,
            unreachable: None,
            journal: Journal::default(),
        };
        match page.prepare().and_then(|()| page.load(address.url())) {
            Ok(()) => Ok(page),
            Err(error) => {
                page.close();
                Err(error)
            }
        }
    }

    fn prepare(&mut self) -> Result<()> {
        let deadline = self.deadline;
        let context = || Json::from(self.context.as_str());
        // A page must not put files into the user's download folder.
        let downloads =
            Json::object([("behavior", "deny".into()), ("browserContextId", context())]);
        self.browser
            .send(None, "Browser.setDownloadBehavior", downloads)?;
        let tab = Json::object([
            ("url", "about:blank".into()),
            ("browserContextId", context()),
            ("width", self.view.width.into()),
            ("height", self.view.height.into()),
        ]);
        let tab = self.browser.call("Target.createTarget", tab, deadline)?;
        self.target = field(&tab, "targetId")?;
        let target = Json::object([
            ("targetId", self.target.as_str().into()),
            ("flatten", true.into()),
        ]);
        let session = self
            .browser
            .call("Target.attachToTarget", target, deadline)?;
        self.session = field(&session, "sessionId")?;
        // All at once, so that this costs a single round trip.
        let setup = self.setup();
        let mut sent = Vec::with_capacity(setup.len());
        for (method, params) in setup {
            sent.push((method, self.send(method, params)?));
        }
        sent.into_iter()
            .try_for_each(|(method, id)| self.reply(method, id).map(drop))
    }

    fn setup(&self) -> [(&'static str, Json); 8] {
        let none = || Json::object([]);
        let pattern = |url: &str| Json::object([("urlPattern", url.into())]);
        // If the page may load anything, only documents and local files are left to check.
        let patterns = if self.rules.allow_remote() {
            let mut documents = pattern("*");
            documents.set("resourceType", "Document");
            vec![documents, pattern("file://*")]
        } else {
            vec![pattern("*")]
        };
        let colors = Json::object([
            ("name", "prefers-color-scheme".into()),
            (
                "value",
                if self.view.dark { "dark" } else { "light" }.into(),
            ),
        ]);
        let screen = Json::object([
            ("width", self.view.width.into()),
            ("height", self.view.height.into()),
            ("deviceScaleFactor", self.view.scale.into()),
            ("mobile", false.into()),
        ]);
        let on = Json::object([("enabled", true.into())]);
        let media = Json::object([("features", vec![colors].into())]);
        let checked = Json::object([("patterns", patterns.into())]);
        [
            ("Page.enable", none()),
            ("Page.setLifecycleEventsEnabled", on),
            ("Runtime.enable", none()),
            ("Log.enable", none()),
            ("Network.enable", none()),
            ("Emulation.setDeviceMetricsOverride", screen),
            ("Emulation.setEmulatedMedia", media),
            ("Fetch.enable", checked),
        ]
    }

    /// Throws the page away, with its cookies and everything it has stored.
    pub(crate) fn close(self) -> Journal {
        let context = Json::object([("browserContextId", self.context.into())]);
        let deadline = Instant::now() + CLOSE;
        // If this fails, the context ends together with the connection.
        let _ = self
            .browser
            .call("Target.disposeBrowserContext", context, deadline);
        self.journal
    }

    fn send(&mut self, method: &str, params: Json) -> Result<u64> {
        let id = self.browser.send(Some(&self.session), method, params)?;
        self.awaited.insert(id);
        Ok(id)
    }

    /// Sends a request whose answer nobody reads.
    fn post(&mut self, method: &str, params: Json) -> Result<()> {
        self.browser
            .send(Some(&self.session), method, params)
            .map(drop)
    }

    fn call(&mut self, method: &str, params: Json) -> Result<Json> {
        let id = self.send(method, params)?;
        self.reply(method, id)
    }

    fn reply(&mut self, method: &str, id: u64) -> Result<Json> {
        loop {
            if let Some(result) = self.replies.remove(&id) {
                return result.map_err(|e| Error::browser(format!("{method}: {e}")));
            }
            if !self.pump(self.deadline)? {
                return Err(Error::timeout("the page was busy"));
            }
        }
    }

    /// Handles one message. False if there was none before the given time.
    fn pump(&mut self, until: Instant) -> Result<bool> {
        match self.browser.next(until)? {
            None => return Ok(false),
            Some(Message::Reply(id, result)) => {
                if self.awaited.remove(&id) {
                    self.replies.insert(id, result);
                }
            }
            Some(Message::Event(event)) => {
                if event.text("sessionId") == Some(&self.session) {
                    self.on_event(&event)?;
                }
            }
        }
        match self.failure.take() {
            Some(failure) => Err(failure),
            None => Ok(true),
        }
    }
}

fn field(reply: &Json, name: &str) -> Result<String> {
    let value = reply.text(name).map(str::to_owned);
    value.ok_or_else(|| Error::browser(format!("the browser sent no {name}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_has_a_sane_size() {
        assert!(View::default().check().is_ok());
        for (width, height, scale, is_ok) in [
            (320, 568, 3.0, true),
            (8192, 8192, 2.0, true),
            (8193, 800, 2.0, false),
            (1280, 0, 1.0, false),
            (1280, 800, 0.0, false),
            (1280, 800, f64::NAN, false),
            (1280, 800, f64::INFINITY, false),
            (u32::MAX, 800, 1.0, false),
        ] {
            let view = View {
                width,
                height,
                scale,
                ..View::default()
            };
            assert_eq!(view.check().is_ok(), is_ok, "{width}x{height} at {scale}");
        }
    }
}
