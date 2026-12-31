//! Pages that want to read files, reach the network, or fool whoever looks at them.
#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

mod common;
use common::{Lab, Server, wait_until};
use serde_json::json;
use std::{
    fs,
    net::UdpSocket,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    time::Duration,
};

#[test]
fn local_pages_cannot_read_beyond_their_folder() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let names = [
        "ok.js",
        "sub/deep.js",
        "prod.env",
        ".aws/x.js",
        "../outside.js",
    ];
    for name in names {
        lab.write(name, format!("(window.seen ||= []).push('{name}')"));
    }
    symlink("../outside.js", lab.site.join("escape.js")).unwrap();
    let scripts = names.iter().chain(&["escape.js"]);
    let scripts = scripts.map(|name| format!("<script src='{name}'></script>"));
    let scripts: String = scripts.collect();
    let fetch = "<script>fetch('ok.js').catch(() => window.fetched = false)</script>";
    lab.write("page.html", scripts + fetch);
    for flag in ["--no-allow-remote", "--allow-remote"] {
        let args = ["eval", "page.html", "--js", "window.seen", flag, "--json"];
        let run = lab.run(&args).expect(0).json();
        assert_eq!(run["value"], json!(["ok.js", "sub/deep.js"]), "{flag}");
        assert_eq!(run["blocked_requests"], 4, "{run}");
    }
}

/// The picture must not depend on what is in the framed file, or something of it has leaked.
#[test]
fn local_files_do_not_leak_into_pictures() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let shoot = |target: &str, content: &str| {
        lab.write(target, content);
        let frame = format!("<body style='margin:0'><iframe src='{target}' width=800 height=600>");
        lab.write("frame.html", frame);
        let shot = lab
            .line("shot frame.html -o a.png --scale 1 --json")
            .expect(0);
        let is_open = shot.json()["blocked_requests"] == 0;
        (fs::read(lab.site.join("a.png")).unwrap(), is_open)
    };
    let secret = "<body style='background:navy'><h1>secret</h1>";
    for target in ["notes.txt", "prod.env", "../outside.html"] {
        let (with, is_open) = shoot(target, secret);
        let (without, _) = shoot(target, "");
        assert!(!is_open, "{target} was framed");
        assert!(with == without, "{target} leaked");
    }
    // A page of the same folder may be framed, so the comparison means something.
    let (with, is_open) = shoot("part.html", secret);
    assert!(is_open && with != shoot("part.html", "").0);
}

#[test]
fn the_web_never_reaches_local_files() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let file = format!("file://{}", lab.write("page.html", "secret").display());
    let redirect = server.redirect("/redirect", &file);
    let image = server.redirect("/image", &format!("file://{}/a.svg", lab.site.display()));
    lab.write(
        "a.svg",
        "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>",
    );
    let body = format!(
        "<iframe src='{file}'></iframe><img src='{image}'><script>
         fetch('{file}').then(() => window.leak = 1).catch(() => {{}});
         try {{ window.frames[0].location = '{file}' }} catch {{}}</script>"
    );
    let framing = server.page("/framing", &body);
    for flag in ["--no-allow-remote", "--allow-remote"] {
        let run = lab.run(&["shot", &redirect, "-o", "a.png", flag]).expect(3);
        assert!(run.err.contains("the web cannot open"), "{run:?}");
        let js = "[window.leak, document.images[0].naturalWidth]";
        let run = lab.run(&["eval", &framing, "--js", js, flag]).expect(0);
        assert_eq!(run.out, "[null,0]\n");
    }
    // A local page that moves on to the web leaves its folder behind.
    let moved = format!(
        "<script>location = '{}'</script>",
        server.page("/x", "<p>x")
    );
    lab.write("moves.html", moved);
    let js = format!("fetch('{file}').then(() => 'leak', () => 'no')");
    assert_eq!(lab.eval("moves.html", &js), "no");
}

/// `x.localhost` and `0.0.0.0` reach the server of the test, but are not on the list of names for
/// this computer. So a request that does not arrive was stopped, and did not just fail.
#[test]
fn nothing_leaves_this_computer_without_permission() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let port = server.port;
    let other = format!("http://x.localhost:{port}/ping");
    let from_everywhere = format!(
        "<script>
         fetch('{other}').catch(() => {{}});
         new WebSocket('ws://x.localhost:{port}/ping');
         navigator.sendBeacon('{other}');
         new Worker(URL.createObjectURL(new Blob([\"fetch('{other}')\"])));
         </script>"
    );
    // `localhost` and `127.0.0.1` are different sites, so this frame gets a process of its own,
    // where nobody sees its requests.
    let nested = server.page("/nested", &from_everywhere);
    let nested = nested.replace("127.0.0.1", "localhost");
    let probe = |body: &str, flag: &str| {
        server.count_pings();
        let page = server.page("/probe", body);
        let js = "new Promise(r => setTimeout(() => r(1), 700))";
        let run = lab
            .run(&["eval", &page, "--js", js, "--json", flag])
            .expect(0)
            .json();
        (
            server.count_pings(),
            run["blocked_requests"].as_u64().unwrap(),
        )
    };
    let zero = format!("<img src='http://0.0.0.0:{port}/ping'>");
    for (name, body, is_seen) in [
        ("image", format!("<img src='{other}'>"), true),
        (
            "style",
            format!("<link rel=stylesheet href='{other}'>"),
            true,
        ),
        ("frame", format!("<iframe src='{other}'></iframe>"), true),
        (
            "form",
            format!(
                "<form action='{other}' target=f></form><iframe name=f></iframe>
            <script>document.forms[0].submit()</script>"
            ),
            true,
        ),
        ("window", format!("<script>open('{other}')</script>"), false),
        ("scripts", from_everywhere, true),
        ("nested", format!("<iframe src='{nested}'></iframe>"), false),
        ("zero", zero, true),
    ] {
        let (pings, blocked) = probe(&body, "--no-allow-remote");
        assert_eq!(pings, 0, "{name} got out");
        assert!(!is_seen || blocked > 0, "{name} was not counted");
        // The same with permission, except for what is never possible.
        if !matches!(name, "window" | "zero") {
            assert!(
                probe(&body, "--allow-remote").0 > 0,
                "{name} proves nothing"
            );
        }
    }
    // This computer itself can be reached under all of its names.
    let local = server.url("/ping");
    let named = local.replace("127.0.0.1", "localhost");
    let body = format!("<script>fetch('{local}'); fetch('{named}')</script>");
    assert_eq!(probe(&body, "--no-allow-remote"), (2, 0));
}

#[test]
fn webrtc_does_not_go_around_the_proxy() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let port = socket.local_addr().unwrap().port();
    let js = format!(
        "const c = new RTCPeerConnection({{iceServers: [{{urls: 'stun:127.0.0.1:{port}'}}]}});
         c.createDataChannel('x');
         await c.setLocalDescription(await c.createOffer());
         await new Promise(r => setTimeout(r, 700)); 'tried'"
    );
    lab.write("page.html", "<p>x");
    assert_eq!(lab.eval("page.html", &js), "tried");
    assert!(socket.recv_from(&mut [0; 99]).is_err(), "a packet arrived");
}

#[test]
fn pages_cannot_control_the_browser() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let page = server.page("/", "<p>x");
    lab.eval(&page, "1");
    // Even with the secret path, which no page knows.
    let state = fs::read_to_string(lab.state_dir().join("state.json")).unwrap();
    let state: serde_json::Value = serde_json::from_str(&state).unwrap();
    let (port, path) = (&state["port"], state["path"].as_str().unwrap());
    let js = format!(
        "new Promise(r => {{ const s = new WebSocket('ws://127.0.0.1:{port}{path}');
         s.onopen = () => r('open'); s.onerror = () => r('refused') }})"
    );
    assert_eq!(lab.eval(&page, &js), "refused");
    let js = format!("fetch('http://127.0.0.1:{port}/json').then(r => r.text(), () => 'refused')");
    assert_eq!(lab.eval(&page, &js), "refused");
}

#[test]
fn hostile_scripts_cannot_blind_or_stall_an_audit() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let timers = "window.setTimeout = window.requestAnimationFrame = () => 0;";
    let hostile = format!(
        "<!doctype html><title>h</title><script>{timers}
         Array.prototype.push = () => 0; Array.prototype.filter = () => [];
         Element.prototype.getBoundingClientRect = () => ({{}}); Map.prototype.has = () => false;
         performance.now = () => 0; window.getComputedStyle = () => ({{}});
         window.Promise = window.MutationObserver = function () {{}}</script>
         <div style='width:3000px;height:20px;background:#ccc'>wide</div>"
    );
    lab.write("hostile.html", hostile);
    let audit = lab.line("audit hostile.html --json").expect(1).json();
    let checks = json!({"page_overflow": 1, "overflowing_element": 1});
    assert_eq!(audit["counts"], checks, "{audit}");
    // Changes all the time, and has no timers that a script of the page could wait with.
    let restless = "setInterval(() => document.body.dataset.x = Math.random(), 1)";
    lab.write(
        "restless.html",
        format!("<body><script>{timers}{restless}</script>"),
    );
    for page in ["hostile.html", "restless.html"] {
        let shot = lab
            .run(&["shot", page, "-o", "a.png", "--json"])
            .expect(0)
            .json();
        assert!(shot["elapsed_ms"].as_u64().unwrap() < 5000, "{shot}");
    }
}

#[test]
fn text_of_a_page_cannot_drive_the_terminal() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let evil = r"\x1b[31mred\r\nnext\x1b]0;t\x07 \u202Eevil\x9b2J";
    lab.write(
        "page.html",
        format!("<!doctype html><script>console.error('{evil}')</script><p id='a\u{202e}b'>x"),
    );
    let is_clean = |text: &str| {
        let is_evil = |c: char| (c.is_control() && c != '\n') || c == '\u{202e}';
        !text.contains(is_evil)
    };
    let throws = format!("throw new Error('{evil}')");
    let returns = format!("['{evil}', {{'{evil}': 1}}]");
    let string = format!("'{evil}'");
    for args in [
        &["audit", "page.html"][..],
        &["audit", "page.html", "--json"],
        &["eval", "page.html", "--js", &throws],
        &["eval", "page.html", "--js", &throws, "--json"],
        &["eval", "page.html", "--js", &returns],
        &["eval", "page.html", "--js", &returns, "--json"],
        &["eval", "page.html", "--js", &string],
    ] {
        let run = lab.run(args);
        let is_json = args.last() == Some(&"--json");
        let text = format!("{}{}", run.out, run.err);
        assert!(text.contains("red") && text.contains("next"), "{run:?}");
        assert!(is_clean(&text) && !text.contains("[31m"), "{run:?}");
        // Not even as an escape, because whoever reads the JSON would print that.
        assert!(!is_json || !run.out.contains("\\u"), "{run:?}");
    }
}

#[test]
fn pages_cannot_store_anything() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let page = "<a id=a download='x.txt' href='data:text/plain,x'>x</a><script>a.click()</script>";
    let page = server.page("/", page);
    let js = "document.cookie = 'a=1; max-age=999'; localStorage.a = 1;
              await new Promise(r => setTimeout(r, 300)); document.cookie";
    assert_eq!(lab.eval(&page, js), "a=1");
    assert_eq!(
        lab.eval(&page, "document.cookie + localStorage.length"),
        "0"
    );
    let names: Vec<_> = fs::read_dir(&lab.home)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert!(!names.iter().any(|name| name == "Downloads"), "{names:?}");
}

#[test]
fn downloads_are_refused_without_a_trace() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let text = "DOWNLOADED".repeat(9000);
    let zip = "200 OK\r\nContent-Type: application/zip";
    let zip = server.answer("/a.zip", zip, &text);
    let link = format!("<a id=a download=b.txt href='data:text/plain,{text}'>x</a>");
    let link = server.page("/link", &format!("{link}<script>a.click()</script>"));
    let kept = lab.state_dir().join("profile/downloads");
    let download = || {
        lab.run(&["shot", &zip, "-o", "x.png"]).expect(2);
        lab.eval(&link, "new Promise(done => setTimeout(done, 300))");
        // Not even kept in the profile.
        wait_until("they are refused", || {
            fs::read_dir(&kept).unwrap().count() == 0
        });
        lab.line("stop").expect(0);
        for file in files_below(&lab.home) {
            let is_download = fs::read(&file).unwrap().starts_with(b"DOWNLOADED");
            assert!(!is_download, "{}", file.display());
        }
    };
    let downloads = lab.home.join("Downloads");
    download();
    assert!(!downloads.exists(), "the folder was created");
    // A file that was there for a moment is gone, but the folder still has a new time.
    fs::create_dir(&downloads).unwrap();
    let time = || fs::metadata(&downloads).unwrap().modified().unwrap();
    let before = time();
    download();
    assert_eq!(time(), before, "a file was in the folder");
}

/// Everything that is not a folder, at any depth.
fn files_below(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.symlink_metadata().unwrap().is_dir() {
            found.append(&mut files_below(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn an_svg_file_is_a_page_too() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='90' height='90'>
               <rect width='90' height='90' fill='#ccc'/><text y='20'>Hi</text></svg>";
    lab.write("logo.svg", svg);
    assert_eq!(lab.line("audit logo.svg").expect(0).err, "");
    lab.line("shot logo.svg -o a.png").expect(0);
}
