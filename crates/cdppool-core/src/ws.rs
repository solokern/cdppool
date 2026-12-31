//! A WebSocket client (RFC 6455) for a server on this computer.

#![forbid(unsafe_code)]

use crate::{base64, sha1::sha1, sys};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};

/// The largest message. A screenshot of 16384x16384 pixels with a lot of detail can exceed it.
const MAX_MESSAGE: usize = 64 << 20;
const TOO_LARGE: &str =
    "a DevTools message is larger than 64 MiB. Try a smaller page or a lower scale";
const MAX_HANDSHAKE: usize = 16 << 10;
/// From the standard.
const MAGIC: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub(crate) struct WebSocket {
    stream: TcpStream,
    /// Received but not yet understood.
    buffer: Vec<u8>,
    /// The fragments of a message so far.
    partial: Vec<u8>,
}

/// True for a path that cannot break out of the first line of a request.
pub(crate) fn is_valid_path(path: &str) -> bool {
    path.starts_with('/') && path.bytes().all(|b| b.is_ascii_graphic())
}

/// The answer that proves that a server has understood `key`.
fn accept_for(key: &str) -> String {
    base64::encode(&sha1(format!("{key}{MAGIC}").as_bytes()))
}

impl WebSocket {
    pub(crate) fn connect(port: u16, path: &str, deadline: Instant) -> io::Result<Self> {
        if !is_valid_path(path) {
            return Err(io::Error::other(
                "the path of the DevTools endpoint is damaged",
            ));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&address, left)?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let key = base64::encode(&sys::random()?.to_ne_bytes());
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        // One write, so that the request travels in one packet.
        stream.write_all(request.as_bytes())?;
        let mut socket = Self {
            stream,
            buffer: Vec::new(),
            partial: Vec::new(),
        };
        socket.shake(&key, deadline)?;
        Ok(socket)
    }

    /// The random id in the path tells the browser that we are allowed in. The answer tells us that
    /// this is not some other server that got the port.
    fn shake(&mut self, key: &str, deadline: Instant) -> io::Result<()> {
        let end = loop {
            if let Some(at) = self.buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            if self.buffer.len() > MAX_HANDSHAKE {
                return Err(io::Error::other("the answer to the handshake is too long"));
            }
            if !self.fill(deadline, 0)? {
                return Err(io::ErrorKind::TimedOut.into());
            }
        };
        let head: Vec<u8> = self.buffer.drain(..end).collect();
        let head = String::from_utf8_lossy(&head);
        let mut lines = head.lines();
        if !lines.next().is_some_and(|l| l.starts_with("HTTP/1.1 101")) {
            return Err(io::Error::other("this is not a DevTools endpoint"));
        }
        let expected = accept_for(key);
        let is_proof = |(name, value): (&str, &str)| {
            name.eq_ignore_ascii_case("sec-websocket-accept") && value.trim() == expected
        };
        if lines.filter_map(|line| line.split_once(':')).any(is_proof) {
            Ok(())
        } else {
            Err(io::Error::other("the WebSocket handshake is not valid"))
        }
    }

    /// Reads once. False if the deadline passes first; what has arrived so far is kept.
    fn fill(&mut self, deadline: Instant, wanted: usize) -> io::Result<bool> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        let limit = left.max(Duration::from_millis(1));
        self.stream.set_read_timeout(Some(limit))?;
        let old = self.buffer.len();
        self.buffer.resize(old + wanted.clamp(64 << 10, 1 << 20), 0);
        let result = match self.buffer.get_mut(old..) {
            Some(room) => self.stream.read(room),
            None => Ok(0),
        };
        self.buffer.truncate(old + *result.as_ref().unwrap_or(&0));
        match result {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => Ok(true),
            Err(e) => match e.kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Ok(false),
                io::ErrorKind::Interrupted => Ok(true),
                _ => Err(e),
            },
        }
    }

    pub(crate) fn send(&mut self, text: &str) -> io::Result<()> {
        self.write_frame(1, text.as_bytes())
    }

    fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        const MASKED: u8 = 0x80;
        const FINAL: u8 = 0x80;
        let [mask @ .., _, _, _, _, _, _, _, _, _, _, _, _] = sys::random()?.to_ne_bytes();
        let mut out = Vec::with_capacity(payload.len() + 14);
        out.push(FINAL | opcode);
        if let Some(short) = u8::try_from(payload.len()).ok().filter(|n| *n < 126) {
            out.push(MASKED + short);
        } else if let Ok(medium) = u16::try_from(payload.len()) {
            out.push(MASKED + 126);
            out.extend(medium.to_be_bytes());
        } else {
            out.push(MASKED + 127);
            out.extend((payload.len() as u64).to_be_bytes());
        }
        out.extend(mask);
        out.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
        self.stream.write_all(&out)
    }

    /// The next message, or `None` if the deadline passes first.
    pub(crate) fn receive(&mut self, deadline: Instant) -> io::Result<Option<String>> {
        loop {
            // Also with a full buffer: a page that never stops talking must not outlast it.
            if Instant::now() >= deadline {
                return Ok(None);
            }
            let Some(head) = Head::parse(&self.buffer)? else {
                if !self.fill(deadline, 0)? {
                    return Ok(None);
                }
                continue;
            };
            let end = head.offset + head.length;
            if self.partial.len() + end > MAX_MESSAGE {
                return Err(io::Error::other(TOO_LARGE));
            }
            let Some(payload) = self.buffer.get(head.offset..end) else {
                if !self.fill(deadline, end - self.buffer.len())? {
                    return Ok(None);
                }
                continue;
            };
            match head.opcode {
                // The start or the rest of a text or binary message.
                0..=2 => {
                    self.partial.extend_from_slice(payload);
                    self.buffer.drain(..end);
                    if head.is_final {
                        let message = std::mem::take(&mut self.partial);
                        let message = String::from_utf8(message).map_err(io::Error::other)?;
                        return Ok(Some(message));
                    }
                }
                8 => return Err(io::ErrorKind::ConnectionAborted.into()),
                // A ping wants its payload back.
                9 => {
                    let echo = payload.to_vec();
                    self.buffer.drain(..end);
                    self.write_frame(10, &echo)?;
                }
                _ => {
                    self.buffer.drain(..end);
                }
            }
        }
    }
}

/// The part of a frame before its payload.
struct Head {
    is_final: bool,
    opcode: u8,
    offset: usize,
    length: usize,
}

impl Head {
    /// `None` if it has not arrived completely.
    fn parse(buffer: &[u8]) -> io::Result<Option<Self>> {
        let [first, second, rest @ ..] = buffer else {
            return Ok(None);
        };
        if second & 0x80 != 0 {
            return Err(io::Error::other("a server must not mask its frames"));
        }
        let (extra, length) = match second & 0x7f {
            126 => match rest.first_chunk() {
                Some(bytes) => (2, u64::from(u16::from_be_bytes(*bytes))),
                None => return Ok(None),
            },
            127 => match rest.first_chunk() {
                Some(bytes) => (8, u64::from_be_bytes(*bytes)),
                None => return Ok(None),
            },
            short => (0, u64::from(short)),
        };
        let length = usize::try_from(length).ok().filter(|n| *n <= MAX_MESSAGE);
        Ok(Some(Self {
            is_final: first & 0x80 != 0,
            opcode: first & 0x0f,
            offset: 2 + extra,
            length: length.ok_or_else(|| io::Error::other(TOO_LARGE))?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread};

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    /// Runs `serve` for one connection, after the request has been read. It gets the right answer
    /// to the handshake.
    fn server<T: Send + 'static>(
        serve: impl FnOnce(TcpStream, String) -> T + Send + 'static,
    ) -> (u16, thread::JoinHandle<T>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.extend(byte);
            }
            let request = String::from_utf8(request).unwrap();
            let key = request.split("Sec-WebSocket-Key: ").nth(1).unwrap();
            let accept = accept_for(key.lines().next().unwrap());
            let answer = format!("HTTP/1.1 101 X\r\nsec-websocket-accept: {accept}\r\n\r\n");
            serve(stream, answer)
        });
        (port, handle)
    }

    fn error(port: u16, path: &str) -> String {
        let result = WebSocket::connect(port, path, soon());
        result.err().unwrap().to_string()
    }

    #[test]
    fn the_handshake_is_verified() {
        // The example of the standard.
        let accept = accept_for("dGhlIHNhbXBsZSBub25jZQ==");
        assert_eq!(accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");

        for (answer, want) in [
            (
                "HTTP/1.1 101 X\r\nSec-WebSocket-Accept: bm8=\r\n\r\n",
                "not valid",
            ),
            ("HTTP/1.1 101 X\r\n\r\n", "not valid"),
            ("HTTP/1.1 404 Not Found\r\n\r\n", "not a DevTools endpoint"),
        ] {
            let (port, handle) = server(move |mut s, _| s.write_all(answer.as_bytes()));
            assert!(error(port, "/").contains(want), "{answer}");
            handle.join().unwrap().unwrap();
        }
        let (port, handle) = server(|mut s, _| s.write_all(&vec![b'a'; 40 << 10]));
        assert!(error(port, "/").contains("too long"));
        let _ = handle.join().unwrap();
        for path in ["/x HTTP/1.1\r\nEvil: 1", "/a b", "/\u{e9}", "x", ""] {
            assert!(error(port, path).contains("damaged"), "{path:?}");
        }
    }

    #[test]
    fn fragments_pings_and_partial_reads() {
        let (port, handle) = server(|mut s, answer| {
            s.write_all(answer.as_bytes()).unwrap();
            s.write_all(b"\x01\x02he\x89\x01p\x80\x03l").unwrap();
            thread::sleep(Duration::from_millis(80));
            s.write_all(b"lo").unwrap();
            let mut pong = [0; 7];
            s.read_exact(&mut pong).unwrap();
            // The payload is masked with the four bytes before it.
            (pong[0], pong[1], pong[6] ^ pong[2])
        });
        let mut socket = WebSocket::connect(port, "/", soon()).unwrap();
        let brief = Instant::now() + Duration::from_millis(10);
        assert_eq!(socket.receive(brief).unwrap(), None);
        assert_eq!(socket.receive(soon()).unwrap().as_deref(), Some("hello"));
        assert_eq!(handle.join().unwrap(), (0x8a, 0x81, b'p'));
    }

    #[test]
    fn a_full_buffer_does_not_outlast_the_deadline() {
        let (port, handle) = server(|mut s, answer| {
            s.write_all(format!("{answer}\u{1}").as_bytes()).unwrap();
            s
        });
        let mut socket = WebSocket::connect(port, "/", soon()).unwrap();
        let _open = handle.join().unwrap();
        socket.buffer = b"\x81\x01a\x81\x01b".to_vec();
        assert_eq!(socket.receive(soon()).unwrap().as_deref(), Some("a"));
        assert_eq!(socket.receive(Instant::now()).unwrap(), None);
        assert_eq!(socket.receive(soon()).unwrap().as_deref(), Some("b"));
    }

    #[test]
    fn long_messages_arrive_and_leave_in_one_piece() {
        let (port, handle) = server(|mut s, answer| {
            s.write_all(answer.as_bytes()).unwrap();
            let mut received = Vec::new();
            for (length, header) in [(200usize, 8), (70_000, 14)] {
                let mut frame = vec![0; header + length];
                s.read_exact(&mut frame).unwrap();
                let (mask, payload) = frame[header - 4..].split_at(4);
                received.push(
                    payload
                        .iter()
                        .zip(mask.iter().cycle())
                        .all(|(b, m)| b ^ m == b'x'),
                );
            }
            let mut frame = b"\x81\x7f\0\0\0\0\0\x03\0\0".to_vec();
            frame.resize(frame.len() + (3 << 16), b'y');
            s.write_all(&frame).unwrap();
            received
        });
        let mut socket = WebSocket::connect(port, "/", soon()).unwrap();
        socket.send(&"x".repeat(200)).unwrap();
        socket.send(&"x".repeat(70_000)).unwrap();
        let message = socket.receive(soon()).unwrap().unwrap();
        assert!(message.len() == 3 << 16 && message.bytes().all(|b| b == b'y'));
        assert_eq!(handle.join().unwrap(), [true, true]);
    }

    #[test]
    fn huge_and_masked_frames_are_refused() {
        assert!(Head::parse(&[0x81, 127, 255, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(Head::parse(&[0x81, 127, 0, 0, 0, 0, 4, 0, 0, 0]).is_ok());
        assert!(Head::parse(&[0x81, 127, 0, 0, 0, 0, 4, 0, 0, 1]).is_err());
        assert!(Head::parse(&[0x81, 0x81, 0, 0, 0, 0, 0]).is_err());
        for short in [&[0x81][..], &[0x81, 126, 1], &[0x81, 127, 0, 0, 0]] {
            assert!(Head::parse(short).unwrap().is_none());
        }
    }
}
