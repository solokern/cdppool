# Security

## Reporting a vulnerability

Use [private vulnerability reporting](https://github.com/solokern/cdppool/security/advisories/new). Please do not open a public issue. The latest release gets fixes.

## What cdppool protects

Agents open pages that nobody has read yet: from a fresh clone, from an `npm install`, from another agent. Such a page must not reach your files, your network or the pages of others. So:

| Rule | How |
| --- | --- |
| Pages stay on this computer | Every request is stopped and checked in the browser (`Fetch.enable` on `*`). Independent of that, the context has a proxy that does not exist, with exceptions for `localhost`, `127.0.0.1` and `[::1]` only. It catches what never becomes a request: WebSockets, workers, frames of other sites. Nothing of that gets out, but `blocked_requests` does not always count it. WebRTC may not use UDP, and links are not looked up in advance. Other names for this computer, such as `app.localhost` or `0.0.0.0`, count as remote. |
| Pages from the web read no files | `http(s)` pages cannot open, embed, load or be redirected to `file://`. |
| Local pages read their own folder only | A `file://` page can load regular files in and below the folder it is in, after `..` and links are resolved. Frames have to be `.html`, `.htm`, `.xhtml` or `.svg`, so no other file ends up in a picture. The page itself has to be below `--root`. |
| No secrets | [Names that hold secrets](#names-that-are-always-refused) are refused for pages, for what pages load and for pictures, in any letter case, before and after links are resolved. |
| Nothing is shared between calls | Every call has its own browser context, without cookies, storage or cache, and it ends with the connection, even if the command is killed. Downloads and new windows are refused. |
| Pages cannot tamper with the audit | `cdppool` measures in a JavaScript world of its own. A page can neither see it nor replace the functions that it uses. A page that never stops is ended by `--timeout`. |
| Pictures are private and complete | They are written as `0600` to a new file with a random name (`O_EXCL`, `O_NOFOLLOW`) next to the target, and renamed when they are complete. Targets outside of `--root`, links, folders and devices are refused. |
| Clean output | Escape sequences, control characters (C0 and C1) and marks that reorder text are removed from everything that a page can influence, in text and in JSON. |
| Nobody else is hit | Before any signal, the number *and* the start time of a process are compared, so a number that the system has given to somebody else is never signalled. The browser stays uncollected until its whole group is gone, which reserves the number of the group. |
| Nothing is left | The daemon ends the browser, its helpers and its profile when it is stopped, idle or broken. If the daemon was killed, the next command or `cdppool stop` does it. |
| No secrets in the background | The daemon and the browser start with a cleared environment, so tokens in the environment of an agent do not live on there. |
| Only a browser is started | `--browser` has to be the absolute path of a Chrome, Chromium or Brave that not everybody can change. That is checked on every call, and a pool that runs another browser is refused. `$PATH` is not searched, because `npx` and similar tools put folders of a repository into it. |

## The DevTools port

The browser listens on a random port of the loopback interface. Nobody on the network can reach it. Chromium refuses web pages, because it checks the `Host` and `Origin` of a request.

**It does not refuse programs.** Any program on this computer that finds the port can connect, whatever user it runs as, and also from a container that shares the network of the host. Chromium has no password for this port, and tells its full address to everybody who asks. Whoever connects controls the browser, which runs as you and is not bound by any of the rules above. It can read your files, look at pages that are open in the pool and reach your network.

- On a computer where you are the only user, this gives nothing to anybody: programs that run as you can do all that already.
- **On a computer that you share with people you do not trust, do not use `cdppool`**, or use it in a container or virtual machine with a network of its own.
- The port only exists while the browser runs. `cdppool stop` closes it, and so does the idle limit after 5 minutes.
- The port is written to `state.json` in a folder that only you can enter. That is to avoid mistakes, and does not hide it.

## The security floor

`.cdppool.toml` arrives with `git clone`, so it is not trusted. It may set `width`, `height` and `scale`, and it may lower `timeout`, `idle_minutes` and `max_page_height`. A value that would raise a limit is ignored, and `cdppool config --show` says so.

- `allow_remote`, `browser`, `sandbox` and `state_dir` in such a file are an error with exit code 3, before anything is started. So is a key that does not exist, and a file that is broken, a link, not a regular file or larger than 64 KiB.
- Files count from the top of the repository down to `--root`, never from above it.
- The rules in the table and the list below have no key in any file and no flag, so no layer can weaken them. The exceptions are the ones that you ask for by name: `--allow-remote` for a page from the internet, and `--no-sandbox` for a container.

### Names that are always refused

In any part of a path, `*` stands for anything:

- Sign-in of programs: `.ssh`, `.aws`, `.azure`, `.gcloud`, `.config/gcloud`, `.gnupg`, `.git`, `.kube`, `.docker`, `.dockercfg`, `.password-store`, `keychains`, `.netrc`, `_netrc`, `.npmrc`, `.pypirc`, `.pgpass`, `.my.cnf`, `.htpasswd`, `.git-credentials`, `.vault-token`, `.s3cfg`, `.boto`, `gh/hosts.yml`
- Coding agents: `.claude`, `.codex`, `.gemini`, `.claude.json*`
- Secrets by convention: `.env*`, `*.env`, `.secret*`, `.credential*`, `*.secret`, `*.secrets`, `*.credentials`, `auth.json`, `credentials.json`, `secrets.json`, `secrets.yml`, `secrets.yaml`, `application_default_credentials.json`, `service-account*.json`, `*.tfstate`, `*.tfstate.*`, `*.tfvars`, `*.tfvars.json`
- Keys and certificates: `id_rsa*`, `id_ed25519*`, `id_ecdsa*`, `id_dsa*`, `*.pem`, `*.key`, `*.p8`, `*.p12`, `*.pfx`, `*.jks`, `*.keystore`, `*.kdbx`, `*.gpg`, `*.age`, `*.mobileprovision`, `*.keychain*`
- The computer: `etc/passwd`, `etc/shadow`, `etc/master.passwd`, `etc/sudoers`, `.*_history`
- The state of the pool: `caches/cdppool`, `.cache/cdppool`, and the folder of `--state-dir`

There is one exception. Coding agents keep checkouts in `.claude/worktrees/<name>/`, `.codex/worktrees/<name>/` and `.gemini/worktrees/<name>/`. What is below `<name>` is judged like any other path. The folders themselves and everything next to them stay refused.

## What it does not do

- It does not protect servers on this computer. A page that you open can send requests to `localhost`, as in any browser. Do not open a page that you do not trust while something runs there that trusts everybody.
- With `--allow-remote`, a page can load from everywhere and send what it knows. Local files stay confined.
- The list of names prevents accidents. An agent that can run `cat` does not need a browser to read a file.
- `eval` runs the script that it is given. Its rights are those of the page.
- Chromium's own sandbox is what stops a page that exploits a bug in the browser. Keep the browser up to date, and use `--no-sandbox` only where the container is the sandbox. A pool that runs without a sandbox is not used by commands that expect one.
- `~/.cdppool.toml` and other files above a repository are not read, but your own `config.toml` is trusted completely.

## Releases

Every release has SHA-256 checksums and a signed SLSA build provenance:

```sh
gh attestation verify cdppool-aarch64-apple-darwin.tar.xz --repo solokern/cdppool
```

`cargo deny` checks licenses, advisories and sources on every change.
