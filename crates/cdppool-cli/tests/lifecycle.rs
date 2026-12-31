//! The life of the shared browser: start, race, sleep, crash and stop.
#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

mod common;
use common::{Lab, Run, Server, kill, wait_until};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const PAGE: &str = "<title>Hello</title>";

/// A script that tells the server that it runs, and then takes its time.
fn hold(server: &Server, ms: u32) -> String {
    let ping = server.url("/ping");
    format!("await fetch('{ping}'); await new Promise(r => setTimeout(r, {ms})); 'done'")
}

#[test]
fn commands_share_one_browser_until_it_is_stopped() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("page.html", PAGE);
    assert_eq!(lab.status()["state"], "stopped");
    assert!(!lab.state_dir().exists(), "looking creates nothing");
    let run = || {
        lab.line("eval page.html --js document.title --json")
            .expect(0)
            .json()
    };
    assert_eq!(run()["cold"], true);
    let status = lab.status();
    assert_eq!(
        (&status["state"], &status["open_pages"]),
        (&json!("running"), &json!(0))
    );
    assert_eq!(status["idle_ttl_seconds"], 300.0);
    assert!(
        status["memory_bytes"].as_u64().unwrap() > 20 << 20,
        "{status}"
    );
    assert_eq!(run()["cold"], false);
    assert_eq!(lab.status()["browser_pid"], status["browser_pid"]);
    let mode = |name: &str| {
        let meta = fs::metadata(lab.state_dir().join(name)).unwrap();
        meta.permissions().mode() & 0o777
    };
    assert_eq!(
        (mode(""), mode("state.json"), mode("profile")),
        (0o700, 0o600, 0o700)
    );
    // Full precision needs strings.
    let state = fs::read_to_string(lab.state_dir().join("state.json")).unwrap();
    let state: serde_json::Value = serde_json::from_str(&state).unwrap();
    for name in ["daemon_start_time", "browser_start_time"] {
        assert!(state[name].as_str().unwrap().parse::<u64>().unwrap() > 0);
    }

    let stop = lab.line("stop --json").expect(0).json();
    assert_eq!(
        (&stop["was_running"], &stop["orphans_ended"]),
        (&json!(true), &json!(0))
    );
    assert_eq!(lab.processes(), [0; 0]);
    for name in ["profile", "state.json"] {
        assert!(!lab.state_dir().join(name).exists(), "{name}");
    }
    assert_eq!(
        lab.line("stop --json").expect(0).json()["was_running"],
        false
    );
}

#[test]
fn commands_that_start_together_get_one_browser_and_see_nothing_of_each_other() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let page = server.page("/", PAGE);
    let start = |n: u32| {
        let js = format!(
            "const seen = document.cookie + localStorage.length;
             document.cookie = 'id={n}'; localStorage.id = {n};
             await new Promise(r => setTimeout(r, 600));
             [seen, document.cookie, localStorage.id]"
        );
        (n, lab.spawn(&["eval", &page, "--js", &js]))
    };
    for (n, child) in (0..5).map(start).collect::<Vec<_>>() {
        let run = Run::of(child).expect(0);
        assert_eq!(run.out, format!("[\"0\",\"id={n}\",\"{n}\"]\n"));
    }
    let status = lab.status();
    assert_eq!(status["open_pages"], 0);
    // The helpers of closed pages take a moment to end.
    wait_until("cdppool and the system agree", || {
        lab.status()["browser_processes"] == lab.processes().len()
    });
}

#[test]
fn a_crash_is_repaired_by_the_next_command() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("page.html", PAGE);
    let title = || assert_eq!(lab.eval("page.html", "document.title"), "Hello");
    let is_stopped = || lab.status()["state"] == "stopped";
    title();
    // Without its daemon, the browser is an orphan. The next command replaces it.
    let status = lab.status();
    kill(&status["daemon_pid"]);
    wait_until("the daemon is gone", is_stopped);
    let orphan = u32::try_from(status["browser_pid"].as_u64().unwrap()).unwrap();
    assert!(lab.processes().contains(&orphan));
    assert!(lab.status()["browser_processes"].as_u64() > Some(0));
    title();
    assert!(!lab.processes().contains(&orphan));
    // Without its browser, the daemon ends.
    kill(&lab.status()["browser_pid"]);
    title();
    // `stop` finds orphans as well.
    kill(&lab.status()["daemon_pid"]);
    wait_until("the daemon is gone", is_stopped);
    let stop = lab.line("stop --json").expect(0).json();
    assert_eq!(stop["was_running"], true);
    assert!(stop["orphans_ended"].as_u64() > Some(0), "{stop}");
    assert_eq!(lab.processes(), [0; 0]);
}

#[test]
fn an_unused_browser_ends_but_never_under_a_command() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("page.html", PAGE);
    let js = "new Promise(r => setTimeout(() => r('awake'), 2500))";
    let long = ["eval", "page.html", "--js", js, "--idle-minutes", "0.02"];
    assert_eq!(lab.run(&long).expect(0).out, "awake\n");
    // Asking for the status does not keep it awake.
    wait_until("it sleeps", || lab.status()["state"] == "stopped");
    wait_until("all processes are gone", || lab.processes().is_empty());
    wait_until("the profile is gone", || {
        !lab.state_dir().join("profile").exists()
    });
}

#[test]
fn stop_lets_running_commands_finish() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let page = server.page("/", PAGE);
    let child = lab.spawn(&["eval", &page, "--js", &hold(&server, 700)]);
    server.pings.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(lab.status()["open_pages"], 1);
    let stop = lab.line("stop --json").expect(0).json();
    assert_eq!(stop["was_running"], true);
    assert_eq!(Run::of(child).expect(0).out, "done\n");
}

#[test]
fn a_command_that_is_killed_leaves_no_page_behind() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let server = Server::new();
    let page = server.page("/", PAGE);
    let mut child = lab.spawn(&["eval", &page, "--js", &hold(&server, 60_000)]);
    server.pings.recv_timeout(Duration::from_secs(20)).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    wait_until("the page is closed", || lab.status()["open_pages"] == 0);
}

/// A browser that takes a while to start.
fn slow_browser(lab: &Lab) -> String {
    let found = lab.line("config --show --json").expect(0).json();
    let real = found["browser_found"].as_str().unwrap();
    let script = format!("#!/bin/sh\nsleep 1.5\nexec '{real}' \"$@\"\n");
    let slow = lab.write("../chromium", script);
    fs::set_permissions(&slow, PermissionsExt::from_mode(0o755)).unwrap();
    slow.display().to_string()
}

#[test]
fn stop_waits_for_a_browser_that_is_still_starting() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("page.html", PAGE);
    let slow = slow_browser(&lab);
    let mut child = lab.spawn(&["eval", "page.html", "--js", "1", "--browser", &slow]);
    wait_until("it starts", || lab.state_dir().join("profile").exists());
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!lab.state_dir().join("state.json").exists());
    lab.line("stop").expect(0);
    assert_eq!(lab.processes(), [0; 0]);
    assert_eq!(lab.status()["state"], "stopped");
}

#[test]
fn the_time_limit_includes_the_start() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("page.html", PAGE);
    let slow = slow_browser(&lab);
    let args = [
        "eval",
        "page.html",
        "--js",
        "1",
        "--browser",
        &slow,
        "--timeout",
    ];
    let start = Instant::now();
    let run = lab.run(&[&args[..], &["0.5"]].concat()).expect(124);
    assert!(
        run.err.contains("while the browser was starting"),
        "{run:?}"
    );
    assert!(start.elapsed() < Duration::from_millis(1400));
    // The start was not in vain.
    lab.run(&[&args[..], &["30"]].concat()).expect(0);
}

#[test]
fn only_our_own_browser_is_ever_ended() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("page.html", PAGE);
    lab.eval("page.html", "1");
    // Looks like a part of the browser to everybody who reads arguments only.
    let profile = lab.state_dir().join("profile").display().to_string();
    let mut decoy = Command::new("/bin/sh")
        .args(["-c", "read line", "chrome"])
        .arg(format!("--user-data-dir={profile}"))
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    kill(&lab.status()["daemon_pid"]);
    wait_until("the daemon is gone", || lab.status()["state"] == "stopped");
    lab.line("stop").expect(0);
    assert_eq!(lab.processes(), [decoy.id()]);
    assert!(decoy.try_wait().unwrap().is_none(), "it survived");
    decoy.kill().unwrap();
    decoy.wait().unwrap();
}

#[test]
fn processes_in_the_background_know_no_secrets() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    lab.write("page.html", PAGE);
    let mut command = lab.command(&["eval", "page.html", "--js", "1"]);
    let command = command.env("SOME_API_KEY", "hunter2");
    assert!(command.output().unwrap().status.success());
    let status = lab.status();
    for pid in [&status["daemon_pid"], &status["browser_pid"]] {
        let environment = if cfg!(target_os = "linux") {
            fs::read(format!("/proc/{pid}/environ")).unwrap()
        } else {
            let mut ps = Command::new("/bin/ps");
            let ps = ps.args(["-Eww", "-o", "command=", "-p", &pid.to_string()]);
            ps.output().unwrap().stdout
        };
        let environment = String::from_utf8_lossy(&environment);
        assert!(!environment.contains("hunter2"), "{environment}");
        // macOS does not show the environment of signed programs, but shows that of the daemon.
        let is_shown = environment.contains("HOME=");
        assert!(is_shown || *pid == status["browser_pid"], "{environment}");
    }
}

#[test]
fn a_browser_without_a_sandbox_is_not_used_by_accident() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    if std::env::var_os("CDPPOOL_TEST_NO_SANDBOX").is_some() {
        return;
    }
    lab.write("page.html", PAGE);
    lab.line("eval page.html --js 1 --no-sandbox").expect(0);
    assert_eq!(lab.status()["sandbox"], false);
    let refused = lab.line("eval page.html --js 1").expect(3);
    assert!(refused.err.contains("has no sandbox"), "{refused:?}");
    lab.line("eval page.html --js 1 --no-sandbox").expect(0);
}
