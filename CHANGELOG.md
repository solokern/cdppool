# Changelog

All notable changes. Versions follow [Semantic Versioning](https://semver.org).

## 0.1.0 - 2026-12-31

First release.

### Added

- One headless Chrome, Chromium or Brave for all agents on a computer. The first call starts it, and it ends after five minutes without a call or with `cdppool stop`, without leaving a process or a profile behind.
- `cdppool shot` saves a screenshot of a URL or a file. `--full-page` takes up to 16,384 pixels and marks what is cut off.
- `cdppool audit` finds sideways scrolling, clipped text and controls, small touch targets, controls without a name, low contrast, broken images, missing `alt`, overlaps, errors of the console, uncaught exceptions and blocked requests. Exit code 1 if there are any.
- `cdppool eval` runs JavaScript in the page and prints the value, or that of its promise.
- A page is ready when it stands still, after 250 ms at the latest. `--wait-ms` sets a fixed time.
- `cdppool status` shows the processes, the port, the memory and the time until the browser ends.
- Every call has its own browser context. Pages cannot reach other computers without `--allow-remote`, files outside of their folder, or names that hold secrets.
- `--json` with a versioned schema, printed by `cdppool --schema`.
- `cdppool init` and `cdppool agent-guide` print texts for Claude Code, Codex, Cursor and Antigravity, and a `SKILL.md`.
- Settings in `~/.config/cdppool/config.toml` and `.cdppool.toml`, with a security floor that a repository cannot lower.
