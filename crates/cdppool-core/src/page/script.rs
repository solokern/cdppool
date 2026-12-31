//! JavaScript in the page.

#![forbid(unsafe_code)]

use super::{Page, events::exception};
use crate::{Error, Result, json::Json};
use std::time::Instant;

impl Page<'_> {
    /// Runs a script as if the page had done it. `await` works at the top level.
    pub(crate) fn evaluate(&mut self, script: &str) -> Result<Json> {
        let params = Json::object([("expression", script.into()), ("replMode", true.into())]);
        let result = self.result("Runtime.evaluate", params)?;
        let Some(object) = result.text("objectId") else {
            return Ok(value(result));
        };
        // This mode does not wait for a promise that is the result, but a function does.
        let by_value = Json::object([
            ("objectId", object.into()),
            ("functionDeclaration", "function () { return this }".into()),
            ("returnByValue", true.into()),
            ("awaitPromise", true.into()),
        ]);
        self.result("Runtime.callFunctionOn", by_value).map(value)
    }

    /// Runs a script of ours. It sees the same document, but not a single object of the page: a
    /// page that has replaced `getComputedStyle` cannot fool it.
    pub(crate) fn inspect(&mut self, script: &str) -> Result<Json> {
        let world = self.world(self.deadline)?;
        let world =
            world.ok_or_else(|| Error::page("the page went away while it was inspected"))?;
        let mut params = evaluation(script);
        params.set("contextId", world);
        self.result("Runtime.evaluate", params).map(value)
    }

    /// Calls a method that runs a script. An exception is an error.
    fn result(&mut self, method: &str, params: Json) -> Result<Json> {
        let mut answer = self.call(method, params)?;
        if let Some(details) = answer.at("exceptionDetails") {
            return Err(Error::page(format!(
                "the script failed: {}",
                exception(details)
            )));
        }
        Ok(answer.take("result").unwrap_or(Json::Null))
    }

    /// Like [`Self::inspect`], but gives up at the given time, or if the page goes away.
    pub(super) fn run_until(&mut self, script: &str, world: u64, until: Instant) -> Result<()> {
        let mut params = evaluation(script);
        params.set("contextId", world);
        let id = self.send("Runtime.evaluate", params)?;
        self.reply_until(id, until).map(drop)
    }

    /// The world of ours in the current document. `None` if the document goes away first.
    pub(super) fn world(&mut self, until: Instant) -> Result<Option<u64>> {
        if self.world.is_none() {
            let params = Json::object([
                ("frameId", self.target.as_str().into()),
                ("worldName", "cdppool".into()),
            ]);
            let id = self.send("Page.createIsolatedWorld", params)?;
            let reply = self.reply_until(id, until)?;
            self.world = reply.and_then(|reply| reply.whole("executionContextId"));
        }
        Ok(self.world)
    }

    /// `None` if the call fails, the page goes away or the time is over.
    fn reply_until(&mut self, id: u64, until: Instant) -> Result<Option<Json>> {
        while !self.replies.contains_key(&id) {
            if !self.pump(until)? || !self.is_loaded {
                self.awaited.remove(&id);
                break;
            }
        }
        Ok(self.replies.remove(&id).and_then(Result::ok))
    }
}

fn value(mut result: Json) -> Json {
    if let Some(value) = result.take("value") {
        return value;
    }
    // NaN, -0 and big integers have no form in JSON.
    let special = result.text("unserializableValue");
    special.map_or(Json::Null, Json::from)
}

fn evaluation(script: &str) -> Json {
    Json::object([
        ("expression", script.into()),
        ("returnByValue", true.into()),
        ("awaitPromise", true.into()),
    ])
}
