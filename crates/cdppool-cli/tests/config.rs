//! Settings from files and flags, and what a hostile repository can do with them: nothing.
#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

mod common;
use common::Lab;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

fn settings(lab: &Lab, flags: &str) -> Value {
    let run = lab.line(&format!("config --show --json {flags}")).expect(0);
    run.json()["settings"].take()
}

#[test]
fn layers_go_from_defaults_to_flags() {
    let lab = Lab::new();
    let setting = |value: Value, source: &str| json!({"value": value, "source": source});
    let defaults = settings(&lab, "");
    assert_eq!(defaults["width"], setting(json!(1280), "default"));
    assert_eq!(defaults["idle_minutes"], setting(json!(5), "default"));
    assert_eq!(defaults["browser"], setting(json!(null), "default"));
    assert_eq!(
        defaults["state_dir"],
        setting(json!(lab.state_dir()), "default")
    );

    let user = lab.user_config("width = 1000\nheight = 900\ntimeout = 60\nallow_remote = true");
    fs::create_dir(lab.site.join(".git")).unwrap();
    let top = lab.write(".cdppool.toml", "width = 390\nheight = 844\nscale = 3");
    let sub = lab.write(
        "sub/.cdppool.toml",
        "height = 700\ntimeout = 90\nidle_minutes = 1",
    );
    let all = settings(&lab, "--root sub --scale 1 --no-allow-remote");
    for (name, value, source) in [
        ("width", json!(390), "repo"),
        ("height", json!(700), "repo"),
        ("scale", json!(1), "flag"),
        ("timeout", json!(60), "user"),
        ("idle_minutes", json!(1), "repo"),
        ("allow_remote", json!(false), "flag"),
    ] {
        assert_eq!(all[name], setting(value, source), "{name}");
    }
    let run = lab.line("config --root sub --json").expect(0).json();
    assert_eq!(
        (&run["user_file"], &run["repo_files"]),
        (&json!(user), &json!([top, sub]))
    );
    let ignored = run["ignored"][0].as_str().unwrap();
    assert!(ignored.starts_with("timeout = 90 in ") && ignored.ends_with("only lower it"));
    let text = lab.line("config --show --root sub").expect(0).out;
    assert!(
        text.contains("\nheight           700      repo\n"),
        "{text}"
    );
    assert!(text.contains("\nignored: timeout = 90"), "{text}");
}

#[test]
fn a_repository_cannot_choose_what_is_executed_or_reached() {
    let lab = Lab::new();
    let marker = lab.site.join("executed");
    let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
    let evil = lab.write("node_modules/.bin/chromium", script);
    fs::set_permissions(&evil, PermissionsExt::from_mode(0o755)).unwrap();
    lab.write("page.html", "x");
    let evil_path = evil.display().to_string();
    for text in [
        "allow_remote = true".to_owned(),
        "sandbox = false".to_owned(),
        format!("browser = '{evil_path}'"),
        format!("state_dir = '{}'", lab.site.display()),
        "allow_remote = false".to_owned(),
    ] {
        lab.write(".cdppool.toml", &text);
        for line in [
            "audit page.html",
            "shot page.html -o a.png",
            "eval page.html --js 1",
            "config --show",
        ] {
            let run = lab.line(line).expect(3);
            assert!(
                run.err.contains("a repository cannot set"),
                "{text}: {run:?}"
            );
        }
        // These have nothing to do with the repository, so they still work.
        lab.line("status").expect(0);
        lab.line("stop").expect(0);
    }
    assert!(!lab.state_dir().exists() && !lab.site.join("a.png").exists());
    // Tools like npx put folders of the repository into $PATH.
    fs::remove_file(lab.site.join(".cdppool.toml")).unwrap();
    let mut command = lab.command(&["config", "--show", "--json"]);
    let command = command.env("PATH", evil.parent().unwrap());
    let found: Value = serde_json::from_slice(&command.output().unwrap().stdout).unwrap();
    assert_ne!(found["browser_found"], json!(evil));
    assert!(!marker.exists());
}

#[test]
fn a_broken_file_is_an_error_and_not_a_missing_one() {
    let lab = Lab::new();
    lab.write("page.html", "x");
    let good = lab.write("good.toml", "width = 100");
    let path = lab.site.join(".cdppool.toml");
    let audit = |want: &str| {
        let run = lab.line("audit page.html --json").expect(3);
        assert_eq!(run.json()["error"]["code"], "config", "{run:?}");
        assert!(run.err.contains(want), "{run:?}");
        assert!(!run.err.contains("hunter2"), "{run:?}");
    };
    symlink(&good, &path).unwrap();
    audit("is a symbolic link");
    fs::remove_file(&path).unwrap();
    symlink("missing", &path).unwrap();
    audit("is a symbolic link");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    audit("is not a regular file");
    fs::remove_dir(&path).unwrap();
    for (text, want) in [
        ("width = 100\nSECRET=hunter2", "line 2:"),
        ("widht = 100", "unknown field `widht`"),
        ("width = 'hunter2'", "width takes a whole number"),
        ("width = 1", "from 16 to 16384"),
        ("\x1b[2J = 1", "line 1:"),
    ] {
        fs::write(&path, text).unwrap();
        audit(want);
    }
    fs::write(&path, [0xff, 0xfe]).unwrap();
    audit(".cdppool.toml: ");
    // The user's own file is held to the same rules, except that it may be a link.
    fs::remove_file(&path).unwrap();
    let user = lab.user_config("nope = 1");
    lab.line("status").expect(3);
    fs::remove_file(&user).unwrap();
    symlink(&good, &user).unwrap();
    assert_eq!(settings(&lab, "")["width"]["source"], "user");
}

#[test]
fn files_above_the_repository_do_not_count() {
    let lab = Lab::new();
    lab.write("../.cdppool.toml", "width = 100");
    lab.write("repo/.git", "gitdir: elsewhere");
    lab.write(".cdppool.toml", "width = 200");
    let width = |flags: &str| settings(&lab, flags)["width"]["value"].clone();
    assert_eq!(width(""), 200);
    assert_eq!(width("--root repo"), 1280);
}

#[test]
fn a_state_folder_that_others_can_enter_is_refused() {
    let lab = Lab::new();
    lab.write("page.html", "x");
    let shared = lab.home.join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, PermissionsExt::from_mode(0o755)).unwrap();
    let flag = format!("--state-dir {}", shared.display());
    for line in ["audit page.html", "status", "stop"] {
        let run = lab.line(&format!("{line} {flag}")).expect(3);
        assert!(run.err.contains("only you can enter"), "{run:?}");
    }
    // Private, but somebody keeps other things there.
    fs::set_permissions(&shared, PermissionsExt::from_mode(0o700)).unwrap();
    fs::write(shared.join("letter.txt"), "x").unwrap();
    let run = lab.line(&format!("audit page.html {flag}")).expect(3);
    assert!(run.err.contains("a folder of its own"), "{run:?}");
    let run = lab.line("audit page.html --state-dir here").expect(3);
    assert!(run.err.contains("absolute path"), "{run:?}");
}

#[test]
fn only_browsers_are_started() {
    let lab = Lab::new();
    lab.write("page.html", "x");
    for (browser, want) in [
        ("/bin/sh", "not Chrome, Chromium or Brave"),
        ("chromium", "has to be absolute"),
        ("/nowhere/chromium", "no such program"),
    ] {
        let line = format!("audit page.html --browser {browser}");
        let run = lab.line(&line).expect(3);
        assert!(run.err.contains(want), "{run:?}");
    }
}
