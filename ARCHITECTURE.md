# Architecture

`cdppool` is a command that talks to a browser which is already running, and a daemon that makes sure there is one.

```
cdppool shot ──┐                                 ┌── daemon ── owns, watches and ends the browser
cdppool audit ─┼─ flock and state.json ──────────┤      │ parent of
cdppool eval ──┘  in a 0700 folder               │      ▼
      │                                          └── headless Chromium
      │      DevTools over WebSocket, loopback             │
      └──────────────────────────────────────────▶ one browser context per command
```

The daemon is not between the commands and the browser. A command finds the port in `state.json` and connects by itself, so nothing has to be copied or translated on the way, and a daemon that sleeps costs nothing.

## One call

1. `cli` reads the arguments and the configuration, and checks the address and the target of the picture. What is refused is refused here, before there is a browser.
2. `pool` takes a share of `use.lock` and connects. If there is no browser, it starts the daemon and waits for it.
3. `page` creates a browser context and a tab, sets the size and `Fetch.enable`, and opens the address.
4. Every request of the page stops at `policy::request`, which lets it go on or not.
5. After the load event, `settle.js` waits until the page stands still.
6. `capture`, `audit` or `script` does what the command is for. The context is thrown away.
7. `cli` prints text or JSON. The exit code says how it went.

## Crates

| Crate | Job | Rules |
| --- | --- | --- |
| `cdppool-core` | The pool, the browser, pages and the rules for them | Never prints, never exits, never panics. Depends on `libc` only |
| `cdppool` (`crates/cdppool-cli`) | Arguments, configuration, text, JSON, exit codes | No knowledge of DevTools or processes |

### `cdppool-core`

| Module | Job |
| --- | --- |
| `visit` | The way through all the others: one page from the pool to the answer |
| `pool` | Joining, starting and stopping. `state` has the folder and its locks, `record` is `state.json`, `daemon` owns the browser, `reap` ends browsers whose daemon was killed |
| `browser` | `find` looks for an installed browser, `launch` starts it, `processes` finds what belongs to it |
| `cdp`, `ws`, `json`, `base64`, `sha1` | The DevTools protocol, from bytes to messages |
| `page` | One context with one tab: `load`, `script`, `capture`, and `events` for what the page does meanwhile |
| `audit`, `js/` | Findings, and the two scripts that run in the page |
| `policy` | What may be opened, loaded and written: `url`, `request`, `workspace`, and `denylist`, the security floor |
| `text`, `open`, `error` | Text that is safe to print, files that are safe to open, the error type |
| `sys` | The only `unsafe` code: processes, signals, and folders as handles. `macos` and `linux` hold what differs |

## Decisions

**Locks are the truth, files are a hint.** A process that dies leaves its files behind, but the kernel takes back its locks. So "is there a daemon" is a question to `daemon.lock`, and `state.json` only counts while that is held. Commands share `use.lock`. The daemon needs it alone before it ends an idle browser, so it never does that under a running command. `start.lock` makes sure that ten commands at once start one browser.

**The daemon exists to be a parent.** Only the parent of a process decides when its number can be reused. The daemon notices the end of the browser with `waitid` and `WNOWAIT` (a browser that is only stopped has not ended, although macOS reports that as well), ends what is left of the group, and collects the browser last. Until then, the numbers of the browser and its group cannot belong to anybody else.

**A process is a number and a start time.** Without the daemon there is no such guarantee, so `state.json` holds the start time too: `ri_proc_start_abstime` on macOS, field 22 of `/proc/<pid>/stat` on Linux. It is compared before every signal. The times are stored as strings, because many JSON readers would round a 64-bit number.

**Two walls around a page.** `Fetch.enable` sees requests with their address and their purpose, which gives good messages and rules for files. But it does not see everything a browser can send. So the context also has a proxy on a port where nothing listens, and the bypass list names the hosts of this computer. What the first wall does not see runs into the second. A test for each kind of connection shows that nothing arrives.

**Checked by the real path, after checking the written one.** A path is refused if it looks like a secret, and again if it leads to one. What is opened then is the real path. Pictures are written through a handle of the target folder, so exchanging the folder for a link in between changes nothing.

**A page stands still, or 250 ms are over.** Waiting for a fixed time is either too short or too long. `settle.js` watches the document from a world of its own and resolves when fonts are loaded and nothing has changed for 50 ms. If requests are still running, it starts again. The cap is what keeps a page with a clock in it fast.

**Findings, not scores.** The audit prints what to change: an element, two numbers. The rules err towards silence. Contrast on top of an image cannot be measured without a picture, so nothing is said about it. A tool that cries wolf gets ignored, by people and by agents.

**The answer does not depend on luck.** Findings are sorted, so the same page gives the same text. Errors of the console arrive in any order, and a diff between two runs should show what has changed on the page.

**Own code instead of dependencies.** The WebSocket client talks to one known server, never fragments, and has a limit of 64 MiB per message. JSON, Base64 and SHA-1 are a few hundred lines together. In exchange there is no async runtime and no TLS, the library depends on `libc` alone, and the program is smaller than one of its screenshots of a long page. `toml` reads the configuration, because people write it by hand and need good error messages.

**The browser is the user's.** `cdppool` does not download one. Chrome updates itself, and that matters more for safety than anything here.

## JSON

`schemas/v1.output.schema.json` describes every object. Within `schema_version` 1, fields may be added but not removed, renamed or given another meaning.

## Tests

- Unit tests sit next to the code. Those for the protocol use a fake server, those for processes use `sh`.
- `crates/cdppool-cli/tests` runs the program against a real browser and a small server. Every test has a home folder and a pool of its own, and fails if a process is left at the end.
- `hostile.rs` tries to get out: to other hosts, other files, other pages, the terminal and the DevTools port.
- `contract.rs` compares the documents, the help and the JSON Schema with what the program does.
