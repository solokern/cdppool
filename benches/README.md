# Benchmark

`benches/run.sh` prints the table in the main README. It needs Bash, Python 3, Perl and a Chrome, takes about a minute, and uses no network. Every tool gets a home folder of its own that is deleted at the end.

```sh
benches/run.sh
PLAYWRIGHT_CLI=/path/to/playwright-cli AGENT_BROWSER=/path/to/agent-browser benches/run.sh
```

## Pages

- `page/index.html` is a dashboard. A script builds it after loading, about 400 elements. It is served from a folder on the same computer, so the numbers are about the tools and not about a server.
- `page/probe.html` shows what a tool does by the color of the picture. It fetches something that the server sends after 80 ms, and it remembers in `localStorage` that it was visited.

## Method

- **Every picture** is 2560 x 1600 pixels: a window of 1280 x 800 at a scale of 2. The script stops if one is not.
- **Cold** is the median of 5 runs. Each starts with no browser, which is stopped before the clock runs.
- **Warm** is the median of 20 runs, or 10 for `@playwright/cli`, with the browser running. The time is that of the whole command, from the start of the program to its end.
- **Peak memory** is the largest sum over the browser, its helpers and the tool's own processes during ten more runs. On macOS it is the footprint that `top` shows, on Linux the proportional set size, so memory that processes share is not counted twice.
- **Cookies and storage** is `clean` if `probe.html` finds nothing of the visit before.
- **Data that comes later** is `waits` if the picture of `probe.html` was taken after the answer of the server.

| Tool | One warm run |
| --- | --- |
| `cdppool` | `cdppool shot <url> -o <png>` |
| `agent-browser` | `agent-browser batch "open <url>" "screenshot <png>"`, one process for both steps |
| `@playwright/cli` | `playwright-cli goto <url>` and `playwright-cli screenshot --hires --filename=<png>` |
| Chrome | `chrome --headless --screenshot=<png> <url>` with a new profile. It has no warm run |

All of them wait for the load event. The last two columns are the reason why the times cannot be compared without them.
