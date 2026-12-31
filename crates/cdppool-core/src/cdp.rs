//! Requests and events of the Chrome DevTools Protocol, over one connection to the browser.

#![forbid(unsafe_code)]

use crate::{Error, Result, json::Json, ws::WebSocket};
use std::{io, time::Instant};

pub(crate) struct Connection {
    socket: WebSocket,
    last_id: u64,
}

/// What the browser says.
pub(crate) enum Message {
    /// The answer to the request with this id. `Err` holds the words of the browser.
    Reply(u64, Result<Json, String>),
    Event(Json),
}

impl Connection {
    pub(crate) fn open(port: u16, path: &str, deadline: Instant) -> Result<Self> {
        let socket = WebSocket::connect(port, path, deadline).map_err(|e| lost(&e))?;
        Ok(Self { socket, last_id: 0 })
    }

    /// Sends a request and returns its id. Does not wait for the answer.
    pub(crate) fn send(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Json,
    ) -> Result<u64> {
        self.last_id += 1;
        let mut request = Json::object([
            ("id", self.last_id.into()),
            ("method", method.into()),
            ("params", params),
        ]);
        if let Some(session) = session {
            request.set("sessionId", session);
        }
        self.socket
            .send(&request.to_string())
            .map_err(|e| lost(&e))?;
        Ok(self.last_id)
    }

    /// The next message, or `None` if the deadline passes first.
    pub(crate) fn next(&mut self, deadline: Instant) -> Result<Option<Message>> {
        let Some(text) = self.socket.receive(deadline).map_err(|e| lost(&e))? else {
            return Ok(None);
        };
        let mut message =
            Json::parse(&text).ok_or_else(|| Error::browser("a DevTools message is damaged"))?;
        let Some(id) = message.whole("id") else {
            return Ok(Some(Message::Event(message)));
        };
        let result = match message.text("error.message") {
            Some(error) => Err(error.to_owned()),
            None => Ok(message.take("result").unwrap_or(Json::Null)),
        };
        Ok(Some(Message::Reply(id, result)))
    }

    /// Asks the browser itself, not a page, and waits for the answer. Events are ignored.
    pub(crate) fn call(&mut self, method: &str, params: Json, deadline: Instant) -> Result<Json> {
        let id = self.send(None, method, params)?;
        loop {
            match self.next(deadline)? {
                Some(Message::Reply(other, result)) if other == id => {
                    return result.map_err(|e| Error::browser(format!("{method}: {e}")));
                }
                Some(_) => {}
                None => return Err(Error::timeout("waiting for the browser")),
            }
        }
    }
}

fn lost(error: &io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::TimedOut => Error::timeout("connecting to the browser"),
        io::ErrorKind::Other => Error::browser(error.to_string()),
        _ => Error::browser(format!("the connection to the browser broke: {error}")),
    }
}
