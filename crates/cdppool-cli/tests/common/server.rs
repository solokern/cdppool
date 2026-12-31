//! A small web server on a random port.

use std::{
    collections::HashMap,
    fmt::Write as _,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

/// Answers that a test has prepared: status line, extra headers and body, by path.
type Answers = Arc<Mutex<HashMap<String, (String, String)>>>;

pub struct Server {
    pub port: u16,
    /// One message for every request to `/ping`, from whatever page or worker.
    pub pings: mpsc::Receiver<()>,
    answers: Answers,
}

impl Server {
    pub fn new() -> Self {
        // On all interfaces, so that a request to a name that is not allowed would arrive.
        let listener = TcpListener::bind("0.0.0.0:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sender, pings) = mpsc::channel();
        let answers = Answers::default();
        let served = answers.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (sender, served) = (sender.clone(), served.clone());
                thread::spawn(move || serve(stream, &sender, &served));
            }
        });
        Self {
            port,
            pings,
            answers,
        }
    }

    /// A URL where nobody answers.
    pub fn unused() -> String {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
        format!("http://{}/", port.unwrap())
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// Serves an HTML page and returns its URL.
    pub fn page(&self, path: &str, body: &str) -> String {
        self.answer(path, "200 OK", body)
    }

    pub fn redirect(&self, path: &str, target: &str) -> String {
        self.answer(path, &format!("302 Found\r\nLocation: {target}"), "")
    }

    pub fn answer(&self, path: &str, head: &str, body: &str) -> String {
        let answer = (head.to_owned(), body.to_owned());
        self.answers.lock().unwrap().insert(path.to_owned(), answer);
        self.url(path)
    }

    /// How many requests to `/ping` have arrived since the last call.
    pub fn count_pings(&self) -> usize {
        self.pings.try_iter().count()
    }
}

fn serve(mut stream: TcpStream, pings: &mpsc::Sender<()>, answers: &Answers) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let (mut request, mut buffer) = (Vec::new(), [0; 2048]);
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buffer) {
            Ok(size) if size > 0 => request.extend_from_slice(&buffer[..size]),
            _ => return,
        }
    }
    let request = String::from_utf8_lossy(&request);
    let path = request.split([' ', '?']).nth(1).unwrap_or("/");
    let prepared = answers.lock().unwrap().get(path).cloned();
    let (head, body) = match (path, prepared) {
        (_, Some(answer)) => answer,
        ("/ping", None) => {
            let _ = pings.send(());
            let head = "200 OK\r\nAccess-Control-Allow-Origin: *";
            (head.to_owned(), String::new())
        }
        ("/hang", None) => {
            thread::sleep(Duration::from_secs(5));
            return;
        }
        _ => ("404 Not Found".to_owned(), "missing".to_owned()),
    };
    let mut answer = format!("HTTP/1.1 {head}\r\n");
    if !head.contains("Content-Type") {
        answer.push_str("Content-Type: text/html; charset=utf-8\r\n");
    }
    let _ = write!(
        answer,
        "Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(answer.as_bytes());
}
