# Working on cdppool

A shared headless browser for coding agents. Rust 2024, two crates: `crates/cdppool-core` (library) and `crates/cdppool-cli` (the `cdppool` program). Read [ARCHITECTURE.md](ARCHITECTURE.md) before a change that spans modules.

## Commands

```sh
cargo test --workspace                                  # about a minute, needs Chrome or Chromium
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
scripts/check-hygiene.sh                                # personal data, file length, unsafe, copies
benches/run.sh                                          # the numbers in the README, below a minute
```

All but the last must pass before a commit. Tests that need a browser are skipped if there is none. `CDPPOOL_REQUIRE_BROWSER=1` makes them fail instead, as in CI.

## Rules

- Nothing may be left running. A change to `pool`, `browser` or `sys` needs a test in `lifecycle.rs`.
- Never signal a process by its number alone. Use `Identity` and `Group`.
- Every new way for a page to reach something needs a test in `hostile.rs` that fails without the rule.
- `cdppool-core` never prints and never exits, and nothing may panic outside of tests.
- `unsafe` only in `crates/cdppool-core/src/sys/`, with a `// SAFETY:` comment.
- At most 500 lines per file.
- Text from a page goes through `line`, `lines` or `Json::cleaned` before it is printed.
- A new key in `.cdppool.toml` is a security decision. See the security floor in [SECURITY.md](SECURITY.md).
- The audit prefers silence to a false alarm. A new check needs a case in `broken.html` *and* one that looks similar in `clean.html`.

## Where things are

| To change | Look at |
| --- | --- |
| What the audit finds | `crates/cdppool-core/src/js/audit.js`, `audit.rs`, expectations in `crates/cdppool-cli/tests/pages.rs` |
| When a page is ready | `js/settle.js`, `page/load.rs` |
| What a page may load | `policy/request.rs`, `page/events.rs` |
| Which names are refused | `policy/denylist.rs`, and the list in `SECURITY.md` |
| Flags of the browser | `browser/launch.rs` |
| Text and JSON output | `crates/cdppool-cli/src/text.rs`, `json.rs`, `assets/v1.output.schema.json` and its copy in `schemas/` |
| Flags and help | `crates/cdppool-cli/src/args.rs`, `assets/help.txt` |
| The snippets for other projects | `crates/cdppool-cli/assets/agent-guide.md`, quoted in the README, and `init.md` |
