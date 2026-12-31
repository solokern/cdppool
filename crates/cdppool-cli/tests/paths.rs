//! What may be opened and written. All of this is decided before a browser is even looked for.
#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

mod common;
use common::Lab;
use std::{fs, os::unix::fs::symlink};

/// Runs a command that must be refused, and makes sure that nothing has happened.
fn refuse(lab: &Lab, args: &[&str], code: i32, want: &str) {
    let run = lab.run(args).expect(code);
    assert!(run.out.is_empty() && run.err.contains(want), "{run:?}");
    assert!(
        run.err.starts_with("cdppool: ") && run.err.lines().count() == 1,
        "{run:?}"
    );
    assert!(
        !lab.state_dir().exists(),
        "a browser was started for {args:?}"
    );
}

#[test]
fn pages_from_elsewhere_need_permission() {
    let lab = Lab::new();
    for page in [
        "https://example.com",
        "http://192.168.1.1/",
        "http://0.0.0.0:3000",
        "http://localhost.example.com",
        "http://[::ffff:8.8.8.8]/",
    ] {
        refuse(&lab, &["audit", page], 3, "Add --allow-remote");
    }
    let args = ["audit", "http://localhost@example.com", "--allow-remote"];
    refuse(&lab, &args, 3, "a user name or a password");
    for page in [
        "ftp://localhost/",
        "chrome://version",
        "view-source:http://localhost/",
    ] {
        let run = lab.run(&["audit", page, "--allow-remote"]);
        assert!(
            [2, 3].contains(&run.code) && !lab.state_dir().exists(),
            "{run:?}"
        );
    }
}

#[test]
fn files_come_from_below_the_root() {
    let lab = Lab::new();
    lab.write("page.html", "x");
    let outside = lab.write("../outside.html", "x");
    lab.write("notes.txt", "x");
    symlink(&outside, lab.site.join("link.html")).unwrap();
    symlink("..", lab.site.join("up")).unwrap();
    let absolute = outside.display().to_string();
    let url = format!("file://{absolute}");
    for page in [
        "../outside.html",
        "link.html",
        "up/outside.html",
        &absolute,
        &url,
    ] {
        refuse(&lab, &["audit", page], 3, "with --root");
    }
    refuse(&lab, &["audit", "missing.html"], 2, "there is no");
    refuse(
        &lab,
        &["audit", "notes.txt"],
        2,
        "only .html, .htm, .xhtml and .svg",
    );
    refuse(&lab, &["audit", "file://host/x.html"], 2, "three slashes");
    refuse(
        &lab,
        &["audit", "page.html", "--root", "nowhere"],
        2,
        "nowhere",
    );
}

#[test]
fn well_known_secrets_are_never_opened_or_overwritten() {
    let lab = Lab::new();
    for name in [
        ".env.html",
        ".ENV.html",
        ".ssh/x.html",
        ".aws/sub/x.html",
        ".claude/x.html",
        ".claude/worktrees/x.html",
        ".claude/worktrees/feature/.env.html",
        ".codex/x.html",
        "prod.key/x.html",
    ] {
        lab.write(name, "x");
        refuse(&lab, &["audit", name], 3, "well-known place for secrets");
        refuse(
            &lab,
            &["audit", name, "--allow-remote"],
            3,
            "well-known place",
        );
        let folder = lab.site.join(name).parent().unwrap().display().to_string();
        if folder != lab.site.display().to_string() && !folder.ends_with("worktrees/feature") {
            let args = ["audit", "x.html", "--root", &folder];
            refuse(&lab, &args, 3, "well-known place");
        }
    }
    lab.write("page.html", "x");
    lab.write("innocent/x", "");
    symlink("../.ssh", lab.site.join("innocent/alias")).unwrap();
    for out in [
        ".env.png",
        ".ssh/a.png",
        "innocent/alias/a.png",
        ".git/../.aws/a.png",
    ] {
        refuse(&lab, &["shot", "page.html", "-o", out], 3, "");
    }
    // Agents work in these folders, so checkouts in them are fine as far as the names go.
    let checkout = lab.write(".claude/worktrees/feature/page.html", "x");
    let root = checkout.parent().unwrap().display().to_string();
    let run = lab
        .run(&["config", "--root", &root, "--json"])
        .expect(0)
        .json();
    assert_eq!(run["root"], root);
}

#[test]
fn screenshots_go_to_plain_files_below_the_root() {
    let lab = Lab::new();
    lab.write("page.html", "x");
    let victim = lab.write("victim.png", "precious");
    symlink(&victim, lab.site.join("link.png")).unwrap();
    symlink("..", lab.site.join("up")).unwrap();
    fs::create_dir(lab.site.join("folder.png")).unwrap();
    let absolute = lab.home.join("a.png").display().to_string();
    for (out, code, want) in [
        ("link.png", 3, "is a symbolic link"),
        ("folder.png", 3, "is not a regular file"),
        ("../a.png", 3, "with --root"),
        ("up/a.png", 3, "with --root"),
        (&absolute, 3, "with --root"),
        ("src/main.rs", 2, "ends in .png"),
        ("nowhere/a.png", 2, "nowhere"),
        (".png", 2, "ends in .png"),
    ] {
        refuse(&lab, &["shot", "page.html", "-o", out], code, want);
    }
    assert_eq!(fs::read(victim).unwrap(), b"precious");
}

#[test]
fn names_cannot_drive_the_terminal() {
    let lab = Lab::new();
    let run = lab.run(&["audit", "a\x1b[2J\u{202e}.html"]).expect(2);
    assert!(run.err.contains(r"a\u{1b}[2J\u{202e}.html"), "{run:?}");
    let run = lab.run(&["\x1b]0;t\x07"]).expect(2);
    assert!(!run.err.contains('\x1b'), "{run:?}");
}
