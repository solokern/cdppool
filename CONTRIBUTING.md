# Contributing

The most useful bug report is a small HTML file and what `cdppool` says about it. A false alarm of `audit` is a bug.

## Before a pull request

```sh
scripts/check-hygiene.sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

The tests need Chrome or Chromium and start their own, away from yours. CI runs the same on macOS and Linux, with musl and with Rust 1.89.

## Rules

- No file above 500 lines.
- No `unsafe` outside of `crates/cdppool-core/src/sys/`, and a `// SAFETY:` comment on each use there.
- No `unwrap`, `expect`, `panic!` or indexing outside of tests. A panic would leave a browser behind.
- A new dependency needs a reason that is longer than its code.
- Fix a bug together with a test that fails without the fix.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org).

[ARCHITECTURE.md](ARCHITECTURE.md) explains how the parts fit together. Problems with safety go to [private reporting](SECURITY.md#reporting-a-vulnerability), not into an issue.

## Changing the JSON

Edit `crates/cdppool-cli/assets/v1.output.schema.json` and copy it to `schemas/`. New fields are fine. Anything else needs a new `schema_version`.

## Releasing

1. Set the version in `Cargo.toml`, in `[workspace.package]` and for `cdppool-core` in `[workspace.dependencies]`.
2. Draft the section with `git cliff --unreleased --tag vX.Y.Z --prepend CHANGELOG.md`, then edit it for readers.
3. Run `benches/run.sh` and update the table in the README if the numbers moved.
4. Merge, then push the tag `vX.Y.Z`. [`dist`](https://axodotdev.github.io/cargo-dist) builds four targets, checksums, attestations, the installer and the Homebrew formula. That last step needs the secret `HOMEBREW_TAP_TOKEN`.
5. `cargo publish -p cdppool-core`, then `cargo publish -p cdppool`.

`.github/workflows/release.yml` is generated. Change `dist-workspace.toml` and run `dist generate`.

Contributions are licensed under MIT and Apache-2.0, like the rest.
