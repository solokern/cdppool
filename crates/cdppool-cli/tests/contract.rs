//! Promises to other programs and to readers: the JSON Schema, the help and the documents.
#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

mod common;
use common::{Lab, Server};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};

fn document(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::read_to_string(root.join(path)).unwrap()
}

/// The part of JSON Schema that our schema uses. An unknown keyword is an error, so that no rule
/// is ever skipped without notice.
fn check(schema: &Value, value: &Value, defs: &Value) -> Result<(), String> {
    let number = |v: &Value| v.as_f64().unwrap();
    for (keyword, rule) in schema.as_object().unwrap() {
        let ok = match keyword.as_str() {
            "$schema" | "$id" | "$defs" | "title" | "description" => true,
            "$ref" => {
                let name = rule.as_str().unwrap().strip_prefix("#/$defs/").unwrap();
                check(&defs[name], value, defs)?;
                true
            }
            "const" => value == rule,
            "enum" => rule.as_array().unwrap().contains(value),
            "type" => match rule {
                Value::Array(types) => types.iter().any(|t| has_type(value, t)),
                one => has_type(value, one),
            },
            "minimum" => value.as_f64().is_none_or(|v| v >= number(rule)),
            "maximum" => value.as_f64().is_none_or(|v| v <= number(rule)),
            "required" => {
                let mut names = rule.as_array().unwrap().iter();
                names.all(|n| value.get(n.as_str().unwrap()).is_some())
            }
            "properties" => {
                for (name, rule) in rule.as_object().unwrap() {
                    if let Some(value) = value.get(name) {
                        check(rule, value, defs).map_err(|e| format!("{name}: {e}"))?;
                    }
                }
                true
            }
            "items" => {
                for item in value.as_array().into_iter().flatten() {
                    check(rule, item, defs)?;
                }
                true
            }
            "oneOf" => {
                let all = rule.as_array().unwrap().iter();
                all.filter(|s| check(s, value, defs).is_ok()).count() == 1
            }
            other => return Err(format!("the test does not know {other}")),
        };
        if !ok {
            return Err(format!("{keyword} {rule} does not hold for {value}"));
        }
    }
    Ok(())
}

fn has_type(value: &Value, name: &Value) -> bool {
    match name.as_str().unwrap() {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "integer" => value.is_u64(),
        "number" => value.is_number(),
        other => panic!("unknown type {other}"),
    }
}

fn schema() -> Value {
    serde_json::from_str(&Lab::new().line("--schema").expect(0).out).unwrap()
}

/// Checks an answer, and that nothing is printed that the schema does not mention.
fn conforms(schema: &Value, value: &Value) {
    assert_eq!(check(schema, value, &schema["$defs"]), Ok(()), "{value}");
    let kind = value["kind"].as_str().unwrap();
    let known = schema["$defs"][kind]["properties"].as_object().unwrap();
    for name in value.as_object().unwrap().keys() {
        assert!(
            known.contains_key(name) || name == "schema_version",
            "{kind} {name}"
        );
    }
}

#[test]
fn the_printed_schema_is_the_published_one() {
    let printed = Lab::new().line("--schema").expect(0).out;
    let is_same = printed == document("schemas/v1.output.schema.json");
    assert!(is_same, "copy assets/v1.output.schema.json to schemas/");
}

#[test]
fn answers_without_a_browser_follow_the_schema() {
    let (lab, schema) = (Lab::new(), schema());
    lab.write("page.html", "x");
    lab.write("sub/.cdppool.toml", "timeout = 600");
    for (line, code) in [
        ("status", 0),
        ("stop", 0),
        ("config --show", 0),
        ("config --root sub", 0),
        ("config --browser /bin/sh", 0),
        ("init", 0),
        ("init --host claude", 0),
        ("init --host codex", 0),
        ("init --host cursor", 0),
        ("init --host antigravity", 0),
        ("init --host skill", 0),
        ("shot page.html", 2),
        ("audit gone.html", 2),
        ("audit https://example.com", 3),
    ] {
        conforms(
            &schema,
            &lab.line(&format!("{line} --json")).expect(code).json(),
        );
    }
}

#[test]
fn answers_with_a_browser_follow_the_schema() {
    let Some(lab) = Lab::with_browser() else {
        return;
    };
    let schema = schema();
    let mut codes = BTreeSet::new();
    let mut run = |args: &[&str], code: i32| {
        let answer = lab.run(&[args, &["--json"]].concat()).expect(code).json();
        conforms(&schema, &answer);
        codes.extend(answer["error"]["code"].as_str().map(str::to_owned));
        answer
    };
    lab.write("clean.html", "<title>x</title>");
    lab.write(
        "bad.html",
        "<button>x</button><img src=http://x.localhost/a.png>",
    );
    let server = Server::new();
    fs::create_dir(lab.site.join("read-only")).unwrap();
    run(&["audit", "clean.html"], 0);
    let bad = run(&["audit", "bad.html"], 1);
    assert_eq!(bad["counts"].as_object().unwrap().len(), 3, "{bad}");
    run(&["shot", "bad.html", "-o", "a.png", "--full-page"], 0);
    run(
        &["eval", &server.page("/", "x"), "--js", "({a: [1, 'b']})"],
        0,
    );
    run(&["status"], 0);
    // One of every kind of error.
    run(&["eval", "clean.html"], 2);
    run(&["audit", "gone.html"], 2);
    run(&["audit", "clean.html", "--root", "gone"], 2);
    run(&["eval", "clean.html", "--js", "nope()"], 2);
    run(&["audit", "../x.html", "--root", "/"], 2);
    run(&["audit", "https://example.com"], 3);
    run(&["audit", &server.url("/hang"), "--timeout", "0.5"], 124);
    run(&["stop"], 0);
    lab.write(".cdppool.toml", "?");
    run(&["audit", "clean.html"], 3);
    let all = schema["$defs"]["error"]["properties"]["error"]["properties"]["code"]["enum"].clone();
    let mut all: BTreeSet<String> = serde_json::from_value(all).unwrap();
    // It would take a bug to see the first one, and a computer without a browser for the second.
    assert!(all.remove("internal") && all.remove("browser"));
    assert_eq!(codes, all);
}

#[test]
fn every_check_of_the_audit_is_in_the_schema_and_in_the_documents() {
    let schema = schema();
    let audit = &schema["$defs"]["audit"]["properties"];
    let listed = audit["findings"]["items"]["properties"]["check"]["enum"].clone();
    let listed: BTreeSet<String> = serde_json::from_value(listed).unwrap();
    let counted = audit["counts"]["properties"].as_object().unwrap();
    assert_eq!(listed, counted.keys().cloned().collect());
    let script = document("crates/cdppool-core/src/js/audit.js");
    let mut found: BTreeSet<String> = script
        .split("add('")
        .skip(1)
        .map(|rest| rest.split('\'').next().unwrap().to_owned())
        .collect();
    found.extend(["console_error", "exception", "blocked_request"].map(str::to_owned));
    assert_eq!(listed, found);
    let readme = document("README.md");
    for check in &listed {
        assert!(
            readme.contains(&format!("| `{check}` |")),
            "README.md: {check}"
        );
    }
}

#[test]
fn the_schema_rejects_what_it_should() {
    let schema = schema();
    let good = Lab::new().line("status --json").expect(0).json();
    for (key, bad) in [
        ("schema_version", json!(2)),
        ("kind", json!("stop")),
        ("ok", json!(false)),
        ("state", json!("idle")),
        ("port", json!(70_000)),
        ("memory_bytes", json!(-1)),
        ("sandbox", json!("no")),
    ] {
        let mut value = good.clone();
        value[key] = bad;
        assert!(check(&schema, &value, &schema["$defs"]).is_err(), "{value}");
    }
}

#[test]
fn documents_quote_the_real_program() {
    let lab = Lab::new();
    let guide = lab.line("agent-guide").expect(0).out;
    let readme = document("README.md");
    assert!(
        readme.contains(guide.trim()),
        "README.md: update the agent snippet"
    );
    let help = lab.line("--help").expect(0).out;
    assert!(help.lines().all(|line| line.len() <= 104), "{help}");
    assert_eq!(lab.run(&[]).expect(0).out, help);

    // Every option of the program is in the help and in the README.
    let source = include_str!("../src/args.rs");
    let quoted = source.split('"').filter(|word| {
        let letters = word.strip_prefix("--").unwrap_or_default();
        !letters.is_empty() && letters.chars().all(|c| c.is_ascii_lowercase() || c == '-')
    });
    let flags: BTreeSet<&str> = quoted.collect();
    assert!(flags.len() >= 20, "{flags:?}");
    for flag in flags {
        assert!(help.contains(flag), "{flag} is not in the help");
        assert!(readme.contains(flag), "{flag} is not in README.md");
    }
    let llms = document("llms.txt");
    let commands = [
        "shot",
        "audit",
        "eval",
        "status",
        "stop",
        "config --show",
        "init",
    ];
    for command in commands {
        for (name, text) in [("help", &help), ("README.md", &readme), ("llms.txt", &llms)] {
            assert!(
                text.contains(&format!("cdppool {command}")),
                "{name}: {command}"
            );
        }
    }
    for code in [0, 1, 2, 3, 124] {
        assert!(
            readme.contains(&format!("| `{code}` |")),
            "README.md: exit code {code}"
        );
    }
}

#[test]
fn the_list_of_refused_names_is_documented() {
    let security = document("SECURITY.md");
    for name in cdppool_core::denied_names() {
        assert!(
            security.contains(&format!("`{name}`")),
            "SECURITY.md: {name}"
        );
    }
}

#[test]
fn init_prints_and_writes_nothing() {
    let lab = Lab::new();
    for (host, file) in [
        ("claude", "add this to CLAUDE.md"),
        ("codex", "add this to AGENTS.md"),
        ("antigravity", "add this to AGENTS.md"),
        ("cursor", "save this as .cursor/rules/cdppool.mdc"),
        ("skill", "save this as cdppool/SKILL.md"),
    ] {
        let run = lab.line(&format!("init --host {host}")).expect(0);
        assert_eq!(run.err, format!("cdppool: {file}\n"));
        assert!(run.out.contains("cdppool audit http"), "{run:?}");
        let has_front_matter = run.out.starts_with("---\n");
        assert_eq!(has_front_matter, file.starts_with("save"), "{host}");
    }
    assert_eq!(fs::read_dir(&lab.site).unwrap().count(), 0);
}
