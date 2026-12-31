#![forbid(unsafe_code)]

use super::*;
use std::{
    fs,
    os::unix::fs::{MetadataExt, symlink},
};

fn lab() -> (tempfile::TempDir, Workspace) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("work");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir_all(scratch.path().join("pool")).unwrap();
    let workspace = Workspace::open(Some(&root), &scratch.path().join("pool")).unwrap();
    (scratch, workspace)
}

fn code<T: std::fmt::Debug>(result: Result<T>) -> &'static str {
    result.unwrap_err().code()
}

#[test]
fn pages_by_path_and_by_url() {
    let (_scratch, workspace) = lab();
    let root = workspace.root().to_owned();
    fs::write(root.join("sub/a b.html"), "x").unwrap();
    symlink("sub/a b.html", root.join("link.html")).unwrap();
    let real = format!("{}/sub/a%20b.html", url::file_url(&root));
    let absolute = root.join("sub/a b.html").display().to_string();
    for input in [
        "sub/a b.html",
        "sub/../sub/a b.html",
        "link.html",
        &absolute,
        &real,
    ] {
        let page = workspace.page(input, false).unwrap();
        assert_eq!(page.url(), real, "{input}");
        assert_eq!(page.rules.folder, Some(root.join("sub")), "{input}");
    }
    let page = workspace.page(&format!("{real}?q#f"), false).unwrap();
    assert_eq!(page.url(), format!("{real}?q#f"));
    let page = workspace.page("http://localhost:3000/a", false).unwrap();
    assert_eq!(page.rules.folder, None);
}

#[test]
fn pages_that_are_not_opened() {
    let (scratch, workspace) = lab();
    let root = workspace.root().to_owned();
    fs::create_dir(root.join(".ssh")).unwrap();
    for name in ["notes.txt", ".env.html", ".ssh/x.html"] {
        fs::write(root.join(name), "x").unwrap();
    }
    fs::write(scratch.path().join("outside.html"), "x").unwrap();
    fs::write(scratch.path().join("pool/x.html"), "x").unwrap();
    symlink(".env.html", root.join("alias.html")).unwrap();
    symlink("../outside.html", root.join("escape.html")).unwrap();
    for (input, want) in [
        ("notes.txt", "invalid"),
        ("missing.html", "invalid"),
        ("sub", "invalid"),
        ("", "invalid"),
        ("example.com", "invalid"),
        ("file://server/x.html", "invalid"),
        (".env.html", "refused"),
        (".ssh/x.html", "refused"),
        (".ssh/missing.html", "refused"),
        ("alias.html", "refused"),
        ("escape.html", "refused"),
        ("../outside.html", "refused"),
        ("../pool/x.html", "refused"),
        ("https://example.com", "refused"),
        ("chrome://settings", "refused"),
        ("http://a@localhost", "refused"),
    ] {
        assert_eq!(code(workspace.page(input, false)), want, "{input}");
    }
    let url = format!("{}/%2Eenv.html", url::file_url(&root));
    assert_eq!(code(workspace.page(&url, true)), "refused");
}

#[test]
fn a_folder_of_secrets_is_no_workspace() {
    let (scratch, _) = lab();
    let pool = scratch.path().join("pool");
    for name in [".ssh", ".claude/worktrees", ".codex/worktrees/w"] {
        fs::create_dir_all(scratch.path().join(name)).unwrap();
    }
    let open = |name: &str| Workspace::open(Some(&scratch.path().join(name)), &pool);
    assert_eq!(code(open(".ssh")), "refused");
    assert_eq!(code(open(".claude/worktrees")), "refused");
    assert_eq!(code(open("pool")), "refused");
    assert_eq!(code(open("missing")), "io");
    assert!(open(".codex/worktrees/w").is_ok());
}

#[test]
fn places_for_screenshots() {
    let (scratch, workspace) = lab();
    let root = workspace.root().to_owned();
    fs::create_dir(root.join(".ssh")).unwrap();
    fs::create_dir(root.join("folder.png")).unwrap();
    fs::write(root.join("victim.png"), "precious").unwrap();
    symlink("victim.png", root.join("link.png")).unwrap();
    symlink("nowhere", root.join("dangling.png")).unwrap();
    symlink(".ssh", root.join("alias")).unwrap();
    symlink("..", root.join("up")).unwrap();
    let outside = scratch.path().join("x.png").display().to_string();
    for (path, want) in [
        ("link.png", "refused"),
        ("dangling.png", "refused"),
        ("folder.png", "refused"),
        (".ssh/x.png", "refused"),
        ("alias/x.png", "refused"),
        ("up/x.png", "refused"),
        ("../x.png", "refused"),
        ("../pool/x.png", "refused"),
        (&outside, "refused"),
        (".env.png", "refused"),
        ("missing/x.png", "io"),
        ("main.rs", "invalid"),
        ("png", "invalid"),
        ("..", "invalid"),
    ] {
        assert_eq!(code(workspace.output(Path::new(path))), want, "{path}");
    }
    assert_eq!(fs::read(root.join("victim.png")).unwrap(), b"precious");
}

#[test]
fn screenshots_are_private_and_complete() {
    let (_scratch, workspace) = lab();
    let output = workspace.output(Path::new("sub/x.PNG")).unwrap();
    output.write(b"one").unwrap();
    output.write(b"two").unwrap();
    let path = workspace.root().join("sub/x.PNG");
    assert_eq!(output.path(), path);
    assert_eq!(fs::read(&path).unwrap(), b"two");
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn what_changes_after_the_check_does_no_harm() {
    let (scratch, workspace) = lab();
    let root = workspace.root();
    let output = workspace.output(Path::new("sub/x.png")).unwrap();
    fs::write(root.join("sub/.taken"), "precious").unwrap();
    assert!(output.write_via(".taken", b"new").is_err());
    assert_eq!(fs::read(root.join("sub/.taken")).unwrap(), b"precious");
    // The name becomes a link.
    fs::write(root.join("victim"), "precious").unwrap();
    symlink("../victim", root.join("sub/x.png")).unwrap();
    assert_eq!(code(output.write(b"new")), "refused");
    assert_eq!(fs::read(root.join("victim")).unwrap(), b"precious");
    assert_eq!(fs::read_dir(root.join("sub")).unwrap().count(), 2);
    // The folder becomes a link.
    let output = workspace.output(Path::new("sub/y.png")).unwrap();
    fs::rename(root.join("sub"), root.join("moved")).unwrap();
    symlink(scratch.path().join("pool"), root.join("sub")).unwrap();
    output.write(b"new").unwrap();
    assert_eq!(
        fs::read_dir(scratch.path().join("pool")).unwrap().count(),
        0
    );
    assert!(root.join("moved/y.png").exists());
}
