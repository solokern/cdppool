//! Screenshots, audits and scripts with a real browser.
#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

mod common;
use common::{Lab, Server, png_size};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::MetadataExt};

const CLEAN: &str = include_str!("pages/clean.html");
/// Everything that looks like a mistake and is none.
const LAYERED: &str = include_str!("pages/layered.html");
const BROKEN: &str = include_str!("pages/broken.html");

#[test]
fn shots_have_the_size_that_was_asked_for() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("clean.html", CLEAN);
    let first = lab.line("shot clean.html -o a.png --json").expect(0).json();
    assert_eq!(
        (&first["cold"], &first["truncated"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(first["path"], json!(lab.site.join("a.png")));
    assert_eq!(png_size(lab.site.join("a.png")), (2560, 1600));
    let meta = fs::metadata(lab.site.join("a.png")).unwrap();
    assert_eq!(
        (meta.mode() & 0o777, json!(meta.len())),
        (0o600, first["bytes"].clone())
    );

    let phone = "--width 390 --height 844 --scale 1 --json";
    let shot = lab
        .line(&format!("shot clean.html -o b.png {phone}"))
        .expect(0);
    assert_eq!(shot.json()["cold"], false);
    assert_eq!(png_size(lab.site.join("b.png")), (390, 844));
    let full = lab.line(&format!("shot clean.html -o b.png --full-page {phone}"));
    let full = full.expect(0).json();
    let (width, height) = png_size(lab.site.join("b.png"));
    assert!(width == 390 && height > 1500, "{width}x{height}");
    assert_eq!(
        (&full["height"], &full["truncated"]),
        (&json!(height), &json!(false))
    );

    lab.line("shot clean.html -o dark.png --dark").expect(0);
    let read = |name: &str| fs::read(lab.site.join(name)).unwrap();
    assert!(read("a.png") != read("dark.png"), "dark is dark");
    lab.line("shot clean.html -o again.png").expect(0);
    assert!(
        read("a.png") == read("again.png"),
        "pictures can be compared"
    );
    let names = fs::read_dir(&lab.site).unwrap().count();
    assert_eq!(names, 5, "no temporary files");
}

#[test]
fn long_pages_are_cut_off_with_a_mark() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("long.html", "<body style='margin:0;height:30000px'>");
    let line = "shot long.html -o a.png --full-page --width 100";
    let shot = lab.line(&format!("{line} --json")).expect(0).json();
    assert_eq!(
        (&shot["height"], &shot["truncated"]),
        (&json!(16384), &json!(true))
    );
    assert_eq!(png_size(lab.site.join("a.png")), (200, 16384));
    lab.write(".cdppool.toml", "max_page_height = 1000");
    let shot = lab.line(line).expect(0);
    assert!(shot.out.contains("size=200x1000"), "{shot:?}");
    assert!(shot.out.contains(" truncated=true ") && shot.err.contains("larger than"));
}

#[test]
fn audits_tell_clean_from_broken() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("clean.html", CLEAN);
    lab.write("layered.html", LAYERED);
    lab.write("broken.html", BROKEN);
    lab.write("part.png", "not a picture");
    for line in [
        "clean.html",
        "clean.html --dark",
        "clean.html --width 390",
        "layered.html",
    ] {
        let clean = lab.line(&format!("audit {line} --json"));
        assert_eq!(clean.expect(0).json()["findings"], json!([]), "{line}");
    }
    let broken = lab.line("audit broken.html --json").expect(1).json();
    assert_eq!(
        (&broken["clean"], &broken["ok"]),
        (&json!(false), &json!(true))
    );
    let findings = broken["findings"].as_array().unwrap();
    let page = format!("file://{}", lab.site.join("broken.html").display());
    for (check, place, detail) in [
        (
            "console_error",
            format!("{page}:32:"),
            "boom 3 Error: inner",
        ),
        (
            "console_error",
            format!("{page}/../gone.png"),
            "there is no such file",
        ),
        ("exception", format!("{page}:33:"), "Error: late"),
        (
            "blocked_request",
            "https://example.com/font.woff2".into(),
            "example.com is not on this",
        ),
        (
            "page_overflow",
            "html".into(),
            "2000px of content in 1280px",
        ),
        (
            "overflowing_element",
            "div.wide".into(),
            "right edge at 2000px of 1280px",
        ),
        ("clipped_text", "p.clip \"This text".into(), "width"),
        (
            "clipped_element",
            "button#half".into(),
            "div.box \"Half of it\" cuts off 40px",
        ),
        ("low_contrast", "p.low \"faint words\"".into(), "needs 4.5"),
        (
            "overlap",
            "div.up \"Second line".into(),
            "div.first \"First line",
        ),
        (
            "small_target",
            "button#tiny \"x\"".into(),
            "20 x 20, needs 44 x 44",
        ),
        (
            "unnamed_control",
            "button#mute".into(),
            "no text, label or title",
        ),
        ("missing_alt", "img#bare".into(), "no alt attribute"),
        ("broken_image", "img#bad".into(), "part.png"),
    ] {
        let place = place.replace("broken.html/../", "");
        let is_it = |found: &&Value| {
            found["check"] == check
                && found["where"].as_str().unwrap().starts_with(&place)
                && found["detail"].as_str().unwrap().contains(detail)
        };
        assert!(
            findings.iter().any(|f| is_it(&f)),
            "{check} {place}: {broken:#}"
        );
        assert!(broken["counts"][check].as_u64() >= Some(1), "{check}");
    }
    assert_eq!(
        broken["counts"]["blocked_request"],
        broken["blocked_requests"]
    );
    let again = lab.line("audit broken.html --json").expect(1).json();
    assert_eq!(broken["findings"], again["findings"], "the same every time");

    let text = lab.line("audit broken.html").expect(1).out;
    assert!(text.starts_with("issues="), "{text}");
    assert!(
        text.contains("\nsmall_target: button#tiny \"x\": 20 x 20"),
        "{text}"
    );
}

#[test]
fn many_problems_are_counted_but_not_all_listed() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let button = "<button style='width:20px;height:20px'>x</button> ";
    lab.write("many.html", button.repeat(60));
    let many = lab.line("audit many.html --json").expect(1).json();
    assert_eq!(many["counts"], json!({"small_target": 60}));
    assert_eq!(many["findings"].as_array().unwrap().len(), 25);
    let text = lab.line("audit many.html").expect(1).out;
    assert!(text.ends_with("small_target: 35 more\n"), "{text}");
}

#[test]
fn refused_images_are_not_broken() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("part.png", "not a picture");
    let image = |n: usize| {
        // Longer than what the audit reports, and with a part that is not sent.
        let path = format!("{n}/{}", "a".repeat(if n < 20 { 9 } else { 400 }));
        format!("<img alt=x src='https://example.com/{path}.png#part'>")
    };
    let images: String = (0..40).map(image).collect();
    let audit = |body: &str| {
        lab.write("images.html", body);
        let audit = lab.line("audit images.html --json").expect(1).json();
        assert_eq!(audit["blocked_urls"].as_array().unwrap().len(), 10);
        audit["counts"].clone()
    };
    assert_eq!(audit(&images), json!({"blocked_request": 40}));
    // One that is really broken is found among them.
    let images = images + "<img alt=x src=part.png>";
    let counts = json!({"blocked_request": 40, "broken_image": 1});
    assert_eq!(audit(&images), counts);
}

#[test]
fn scripts_return_values_of_every_kind() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("page.html", "<title>Hello</title><p id=p>text</p>");
    for (js, value) in [
        ("document.title", json!("Hello")),
        (
            "({a: [1, null, 1.5], b: undefined})",
            json!({"a": [1, null, 1.5]}),
        ),
        (
            "await new Promise(r => setTimeout(() => r(7), 20))",
            json!(7),
        ),
        ("Promise.resolve(8)", json!(8)),
        ("const x = 20; let y = 1; x + y", json!(21)),
        ("undefined", json!(null)),
        ("NaN", json!("NaN")),
        ("2n ** 70n", json!("1180591620717411303424n")),
    ] {
        assert_eq!(lab.eval("page.html", js), value, "{js}");
    }
    let text = lab.run(&["eval", "page.html", "--js", "document.title"]);
    assert_eq!(text.expect(0).out, "Hello\n");
    let fails = lab.run(&["eval", "page.html", "--js", "nope()"]).expect(2);
    let want = "cdppool: the script failed: ReferenceError: nope is not defined\n";
    assert_eq!((fails.out.as_str(), fails.err.as_str()), ("", want));

    let mut long = lab.command(&["eval", "page.html", "--js", "-"]);
    let script = lab.write("script.js", "document.getElementById('p')\n  .textContent");
    let long = long
        .stdin(fs::File::open(script).unwrap())
        .output()
        .unwrap();
    assert_eq!(long.stdout, b"text\n");
}

#[test]
fn redirects_are_followed_and_failures_explained() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let end = server.page("/end", "<title>end</title>");
    let hop = server.redirect("/hop", "/end");
    let late = "<title>old</title><script>setTimeout(() => location = '/end', 30)</script>";
    let late = server.page("/late", late);
    for url in [hop, late] {
        assert_eq!(
            lab.eval(&url, "[document.title, location.href]"),
            json!(["end", end])
        );
    }
    // The scheme can be left out.
    let short = format!("localhost:{}/end", server.port);
    let run = lab
        .run(&["eval", &short, "--js", "1", "--json"])
        .expect(0)
        .json();
    assert_eq!(
        (&run["http_status"], &run["value"]),
        (&json!(200), &json!(1))
    );

    let missing = lab
        .run(&["audit", &server.url("/nothing"), "--json"])
        .expect(1)
        .json();
    assert_eq!(missing["http_status"], 404);
    assert!(
        missing["findings"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("404")
    );

    let download = "200 OK\r\nContent-Type: application/zip";
    let download = server.answer("/a.zip", download, "x");
    let off = Server::unused();
    let lost = server.page("/off", &format!("<script>location = '{off}'</script>"));
    for (url, want) in [
        (off.clone(), "Is the server running?"),
        (download, "This is a download"),
        (lost, &off),
    ] {
        let run = lab.run(&["shot", &url, "-o", "x.png"]).expect(2);
        assert!(
            run.err.contains("cannot load") && run.err.contains(want),
            "{run:?}"
        );
    }
    assert!(!lab.site.join("x.png").exists());
    let downloads = lab.home.join("Downloads");
    assert!(!downloads.exists(), "a page put a file there");
}

#[test]
fn stubborn_pages_do_not_block_the_pool() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let alert = "<title>a</title><script>alert(1); confirm(2); prompt(3)</script>";
    let alert = server.page("/alert", alert);
    assert_eq!(lab.eval(&alert, "document.title"), "a");
    let page = server.page("/", "<p>x");
    let spin = [
        "eval",
        &page,
        "--js",
        "for (;;) {}",
        "--timeout",
        "1",
        "--json",
    ];
    for args in [
        &["audit", &server.url("/hang"), "--timeout", "1", "--json"][..],
        &spin,
    ] {
        let run = lab.run(args).expect(124).json();
        assert_eq!(
            (&run["error"]["code"], &run["exit_code"]),
            (&json!("timeout"), &json!(124))
        );
    }
    // A wait that is longer than the time limit leaves enough of it to answer.
    let wait = [
        "eval",
        &page,
        "--js",
        "7",
        "--wait-ms",
        "60000",
        "--timeout",
        "2",
    ];
    assert_eq!(lab.run(&wait).expect(0).out, "7\n");
    assert_eq!(lab.status()["open_pages"], 0);
}
