#![forbid(unsafe_code)]

use super::*;

fn read(line: &str) -> Result<Command> {
    parse(line.split_whitespace().map(OsString::from).collect())
}

#[test]
fn options_and_pages_come_in_any_order() {
    let want = Options {
        page: "localhost:3000".into(),
        out: "a.png".into(),
        width: Some(390),
        json: true,
        ..Options::default()
    };
    for line in [
        "shot localhost:3000 -o a.png --width 390 --json",
        "shot --width=390 --json -o a.png localhost:3000",
        "shot --json --output=a.png --width 390 -- localhost:3000",
    ] {
        assert_eq!(read(line), Ok(Command::Shot(want.clone())), "{line}");
    }
}

#[test]
fn every_option_arrives() {
    let line = "shot x.html -o o.png --full-page --dark --wait-ms 9 --root r --width 390 \
                --height 844 --scale 3 --timeout 1.5 --idle-minutes 2 --allow-remote \
                --no-sandbox --browser /b --state-dir /s";
    let want = Options {
        page: "x.html".into(),
        out: "o.png".into(),
        full_page: true,
        dark: true,
        wait: Some(Duration::from_millis(9)),
        root: Some("r".into()),
        width: Some(390),
        height: Some(844),
        scale: Some(3.0),
        timeout: Some(Duration::from_millis(1500)),
        idle: Some(Duration::from_secs(120)),
        allow_remote: Some(true),
        sandbox: Some(false),
        browser: Some("/b".into()),
        state_dir: Some("/s".into()),
        ..Options::default()
    };
    assert_eq!(read(line), Ok(Command::Shot(want)));
    let Ok(Command::Eval(eval)) = read("eval x --js document.title --no-allow-remote") else {
        panic!("not an eval");
    };
    assert_eq!(
        (eval.js.as_str(), eval.allow_remote),
        ("document.title", Some(false))
    );
    let Ok(Command::Init(init)) = read("init --host codex") else {
        panic!("not an init");
    };
    assert_eq!(init.host, Some(Host::Codex));
}

#[test]
fn mistakes_say_what_to_do() {
    for (line, want) in [
        ("localhost:3000", "unknown command"),
        (
            "shot -o a.png",
            "shot needs a URL or a file. Use: cdppool shot",
        ),
        ("shot x", "shot needs -o, the file to write"),
        ("shot x y -o a.png", "unexpected \"y\""),
        ("shot x -o a.png --js 1", "no option \"--js\""),
        ("shot x -o", "-o needs a value"),
        ("shot x -o -- y", "-o needs a value"),
        ("shot x -o a.png --width 15", "from 16 to 16384"),
        ("shot x -o a.png --width -5", "takes a whole number"),
        ("shot x -o a.png --scale nan", "from 0.25 to 8"),
        ("shot x -o a.png --wait-ms 1.5", "takes a whole number"),
        ("audit x --timeout 0", "from 0.1 to 600"),
        ("audit x --timeout soon", "takes a number"),
        ("audit x --full-page", "no option"),
        ("audit x --json=1", "--json takes no value"),
        ("audit x --idle-minutes 0", "from 0.01"),
        ("audit x --browser=", "the value of --browser is empty"),
        ("audit -x.html", "put -- before"),
        ("eval x", "needs --js"),
        ("init --host emacs", "claude, codex"),
        ("status now", "unexpected \"now\""),
        ("status --timeout 3", "no option"),
        ("config --all", "no option"),
        ("--schema x", "unexpected"),
    ] {
        let failure = read(line).unwrap_err();
        assert_eq!((failure.exit, failure.code), (2, "usage"), "{line}");
        let message = &failure.message;
        assert!(message.contains(want), "{line}: {message}");
    }
}

#[test]
fn a_variable_that_was_never_set_is_a_mistake() {
    for line in ["audit ", "shot x -o ", "eval x --js "] {
        let failure = parse(line.split(' ').map(OsString::from).collect()).unwrap_err();
        assert_eq!(failure.code, "usage", "{line}");
    }
}

#[test]
fn every_command_has_help_and_a_version() {
    for command in [
        "shot",
        "audit x",
        "eval",
        "status",
        "stop",
        "config",
        "init",
        "agent-guide",
        "help",
        "--schema",
    ] {
        assert_eq!(read(&format!("{command} --help")), Ok(Command::Help));
        assert_eq!(read(&format!("{command} -V")), Ok(Command::Version));
    }
    assert_eq!(read(""), Ok(Command::Help));
    assert_eq!(read("-h"), Ok(Command::Help));
    assert_eq!(read("config --show"), read("config"));
}

#[test]
fn the_daemon_gets_its_arguments_untouched() {
    let want = Command::Daemon(vec!["--help".into(), "x".into()]);
    assert_eq!(read("__daemon --help x"), Ok(want));
}

#[test]
fn files_may_be_named_like_options() {
    let Ok(Command::Audit(audit)) = read("audit -- --json") else {
        panic!("not an audit");
    };
    assert_eq!((audit.page.as_str(), audit.json), ("--json", false));
    let args = |line: &str| -> Vec<_> { line.split(' ').map(OsString::from).collect() };
    assert!(!wants_json(&args("audit -- --json")));
    assert!(wants_json(&args("nope --json")));
}
