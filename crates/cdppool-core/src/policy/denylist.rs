//! The security floor: names that are refused whatever the configuration says.

#![forbid(unsafe_code)]

use crate::text::is_invisible;
use std::{
    borrow::Cow,
    fmt,
    path::{Component, Path},
};

/// A pattern for one component of a path. Written in lowercase, matched in any letter case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    /// The whole name.
    Exact(&'static str),
    /// `name*`
    Prefix(&'static str),
    /// `*name`
    Suffix(&'static str),
    /// `start*end`
    Between(&'static str, &'static str),
    /// `*word*`
    Contains(&'static str),
    /// `folder/name`, for a name that is harmless elsewhere.
    Within(&'static str, &'static str),
}

use Rule::{Between, Contains, Exact, Prefix, Suffix, Within};

/// Refused anywhere in a path, for files and folders. There is no way to remove a rule at run time.
const DENIED: &[Rule] = &[
    // Folders and files of programs that sign in somewhere.
    Exact(".ssh"),
    Exact(".aws"),
    Exact(".azure"),
    Exact(".gcloud"),
    Within(".config", "gcloud"),
    Exact(".gnupg"),
    Exact(".git"),
    Exact(".kube"),
    Exact(".docker"),
    Exact(".dockercfg"),
    Exact(".password-store"),
    Exact("keychains"),
    Exact(".netrc"),
    Exact("_netrc"),
    Exact(".npmrc"),
    Exact(".pypirc"),
    Exact(".pgpass"),
    Exact(".my.cnf"),
    Exact(".htpasswd"),
    Exact(".git-credentials"),
    Exact(".vault-token"),
    Exact(".s3cfg"),
    Exact(".boto"),
    Within("gh", "hosts.yml"),
    // Coding agents: their sign-in and past sessions. See `WORKTREE_PARENTS` for the exception.
    Exact(".claude"),
    Exact(".codex"),
    Exact(".gemini"),
    Prefix(".claude.json"),
    // Files that hold secrets by convention.
    Prefix(".env"),
    Suffix(".env"),
    Prefix(".secret"),
    Prefix(".credential"),
    Suffix(".secret"),
    Suffix(".secrets"),
    Suffix(".credentials"),
    Exact("auth.json"),
    Exact("credentials.json"),
    Exact("secrets.json"),
    Exact("secrets.yml"),
    Exact("secrets.yaml"),
    Exact("application_default_credentials.json"),
    Between("service-account", ".json"),
    Suffix(".tfstate"),
    Contains(".tfstate."),
    Suffix(".tfvars"),
    Suffix(".tfvars.json"),
    // Keys and certificates.
    Prefix("id_rsa"),
    Prefix("id_ed25519"),
    Prefix("id_ecdsa"),
    Prefix("id_dsa"),
    Suffix(".pem"),
    Suffix(".key"),
    Suffix(".p8"),
    Suffix(".p12"),
    Suffix(".pfx"),
    Suffix(".jks"),
    Suffix(".keystore"),
    Suffix(".kdbx"),
    Suffix(".gpg"),
    Suffix(".age"),
    Suffix(".mobileprovision"),
    Contains(".keychain"),
    // The computer and its users.
    Within("etc", "passwd"),
    Within("etc", "shadow"),
    Within("etc", "master.passwd"),
    Within("etc", "sudoers"),
    Between(".", "_history"),
    // Our own state: it names the port that controls the browser.
    Within("caches", "cdppool"),
    Within(".cache", "cdppool"),
];

/// Where coding agents keep checkouts, next to their sign-in. What lies in one of them, as in
/// `.claude/worktrees/<name>/index.html`, is the only exception to the denied names. Names from
/// `<name>` on are judged as anywhere else, and so is everything beside these folders.
pub const WORKTREE_PARENTS: [&str; 3] =
    [".claude/worktrees", ".codex/worktrees", ".gemini/worktrees"];

/// What the last component of a path stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Folder,
}

impl Rule {
    fn matches(self, parent: &str, name: &str) -> bool {
        match self {
            Exact(whole) => name == whole,
            Prefix(start) => name.starts_with(start),
            Suffix(end) => name.ends_with(end),
            Between(start, end) => name
                .strip_prefix(start)
                .is_some_and(|rest| rest.ends_with(end)),
            Contains(word) => name.contains(word),
            Within(folder, whole) => parent == folder && name == whole,
        }
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Exact(name) => f.write_str(name),
            Prefix(start) => write!(f, "{start}*"),
            Suffix(end) => write!(f, "*{end}"),
            Between(start, end) => write!(f, "{start}*{end}"),
            Contains(word) => write!(f, "*{word}*"),
            Within(folder, name) => write!(f, "{folder}/{name}"),
        }
    }
}

/// The names that are always refused, as globs. They match in any letter case.
#[must_use]
pub fn denied_names() -> Vec<String> {
    DENIED.iter().map(ToString::to_string).collect()
}

/// True if a component of the path is a well-known place for secrets. The path has to be free of
/// `..`, because `.claude/worktrees/../settings.json` is not in a worktree.
pub(crate) fn is_secret(path: &Path, kind: Kind) -> bool {
    let names: Vec<String> = path
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let mut rest = names.as_slice();
    let mut parent = String::new();
    while let Some((name, below)) = rest.split_first() {
        if let Some(inside) = checkout(name, below, kind) {
            parent.clear();
            rest = inside;
            continue;
        }
        let folded = fold(name).into_owned();
        if DENIED.iter().any(|rule| rule.matches(&parent, &folded)) {
            return true;
        }
        parent = folded;
        rest = below;
    }
    false
}

/// For `.claude/worktrees/<name>/...`, the part from `<name>` on. A file has to lie inside of
/// `<name>`, not beside it. Spelled exactly: an exception is not guessed at.
fn checkout<'a>(name: &str, below: &'a [String], kind: Kind) -> Option<&'a [String]> {
    let (folder, inside) = below.split_first()?;
    let is_parent = |parent: &&str| parent.split_once('/') == Some((name, folder));
    let needed = if kind == Kind::File { 2 } else { 1 };
    (WORKTREE_PARENTS.iter().any(is_parent) && inside.len() >= needed).then_some(inside)
}

/// Folds names the way file systems that ignore case compare them, so that `.ENV`, `.ſsh` (long s)
/// and `.s\u{200c}sh` (invisible joiner) cannot stand in for a denied name.
fn fold(name: &str) -> Cow<'_, str> {
    if name.is_ascii() {
        return if name.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Owned(name.to_ascii_lowercase())
        } else {
            Cow::Borrowed(name)
        };
    }
    let visible = name.chars().filter(|c| !is_invisible(*c));
    let upper = visible.flat_map(char::to_uppercase);
    Cow::Owned(upper.flat_map(char::to_lowercase).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> bool {
        is_secret(Path::new(path), Kind::File)
    }

    #[test]
    fn secrets_in_any_case_and_any_place() {
        for path in [
            ".env",
            "/a/.env.local",
            "/a/.ENV",
            "/a/.env.html",
            "/a/prod.env",
            "/h/.SSH/config",
            "/h/.\u{17f}sh/a.html",
            "/h/.s\u{200c}sh/a.html",
            "/h/.\u{212a}ube/a.html",
            "/h/.aws/a.html",
            "/h/.gnupg/a.html",
            "/h/.kube/config",
            "/h/.docker/config.json",
            "/h/.netrc",
            "/h/_netrc",
            "/h/.pgpass",
            "/h/.vault-token",
            "/h/.config/gh/hosts.yml",
            "/h/.config/GH/Hosts.yml",
            "/h/.config/gcloud/a.html",
            "/h/Library/Keychains/a.html",
            "/h/login.keychain-db",
            "/h/id_ed25519.pub",
            "/a/x.PEM",
            "/a/x.key",
            "/a/x.key/page.html",
            "/a/AuthKey.p8",
            "/a/Auth.json",
            "/a/credentials.json",
            "/a/secrets.json",
            "/a/application_default_credentials.json",
            "/a/service-account-prod.json",
            "/a/terraform.tfstate",
            "/a/terraform.tfstate.backup",
            "/a/prod.tfvars",
            "/a/prod.auto.tfvars.json",
            "/etc/passwd",
            "/private/etc/passwd",
            "/h/.zsh_history",
            "/h/.claude.json",
            "/h/.claude.json.backup",
            "/h/.claude/settings.json",
            "/h/.Codex/config.toml",
            "/h/.gemini/oauth_creds.json",
            "/repo/.git/a.html",
            "/h/Library/Caches/cdppool/state.json",
            "/h/.cache/cdppool/profile/a.html",
        ] {
            assert!(file(path), "{path}");
        }
    }

    #[test]
    fn ordinary_files() {
        for path in [
            "/a/index.html",
            "/a/env.html",
            "/a/environment/ssh.html",
            "/a/keys/home.png",
            "/a/keyboard.svg",
            "/a/claude.png",
            "/a/.github/logo.svg",
            "/a/author.json",
            "/a/passwd.html",
            "/a/order_history.html",
            "/etc/ansible/hosts.yml",
            "/a/gh/shot.png",
            "/a/cdppool/README.html",
        ] {
            assert!(!file(path), "{path}");
        }
    }

    #[test]
    fn only_what_lies_in_a_worktree_is_an_exception() {
        for home in [".claude", ".codex", ".gemini"] {
            for inside in ["w/page.html", "w/a/b/page.html"] {
                let path = format!("/h/{home}/worktrees/{inside}");
                assert!(!file(&path), "{path}");
            }
            for denied in [
                "worktrees",
                "worktrees/stray.html",
                "Worktrees/w/page.html",
                "worktrees-old/w/page.html",
                "sessions/w/page.html",
                "worktrees/w/.env",
                "worktrees/w/.ssh/a.html",
                "worktrees/w/.claude/a.html",
                "worktrees/w/auth.json",
                "worktrees/.env/page.html",
            ] {
                let path = format!("/h/{home}/{denied}");
                assert!(file(&path), "{path}");
            }
            // The checkout itself is a folder to work in. The one that holds all of them is not.
            let folder = |path: String| is_secret(Path::new(&path), Kind::Folder);
            assert!(!folder(format!("/h/{home}/worktrees/w")));
            assert!(folder(format!("/h/{home}/worktrees")));
            assert!(folder(format!("/h/{home}")));
        }
        assert!(file("/h/.ssh/worktrees/w/page.html"));
        assert!(!file("/h/.claude/worktrees/w/.claude/worktrees/v/a.html"));
    }

    #[test]
    fn rules_are_written_folded() {
        for rule in DENIED {
            let shown = rule.to_string();
            assert_eq!(fold(&shown), shown, "a rule in capitals would never match");
        }
    }
}
