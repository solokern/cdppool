//! What an open page may load. Every request passes here, redirects and scripts included.

#![forbid(unsafe_code)]

use super::{
    Kind, is_secret, normal,
    url::{self, Denied},
};
use crate::text::shown;
use std::path::{Path, PathBuf};

/// Documents that a browser shows, and that can therefore leak into a picture.
const DOCUMENTS: [&str; 4] = ["html", "htm", "xhtml", "svg"];

/// What a request is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// The page itself, including redirects and scripted navigation.
    Page,
    /// A document inside of a frame.
    Frame,
    /// Everything else: scripts, styles, images, data.
    Part,
}

/// The rules for one page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rules {
    pub(super) allow_remote: bool,
    /// The only folder that the page may read files from. `None` for pages from a web server,
    /// which may read none.
    pub(super) folder: Option<PathBuf>,
    /// The state of the pool, wherever that is.
    pub(super) private: PathBuf,
}

impl Rules {
    pub(crate) const fn allow_remote(&self) -> bool {
        self.allow_remote
    }

    /// A page from a file has moved on to a web server, which has no business in its folder.
    pub(crate) fn forget_folder(&mut self) {
        self.folder = None;
    }

    /// True for a file that the page could read if there was one.
    pub(crate) fn is_missing(&self, url: &str) -> bool {
        let path = Some(url).filter(|url| url::scheme(url) == "file");
        let path = path.and_then(url::file_path).map(|path| normal(&path));
        let is_below = |path: &PathBuf| self.folder.as_ref().is_some_and(|f| path.starts_with(f));
        path.filter(is_below)
            .is_some_and(|path| path.symlink_metadata().is_err())
    }

    /// Says why a request is refused.
    pub(crate) fn check(
        &self,
        url: &str,
        purpose: Purpose,
        is_redirect: bool,
    ) -> Result<(), String> {
        match url::scheme(url).as_str() {
            "file" => {
                // Only a web server can redirect, and none may point to a file on this computer.
                let folder = self.folder.as_deref().filter(|_| !is_redirect);
                let folder = folder.ok_or("content from the web cannot open local files")?;
                let path = url::file_path(url).ok_or("this is not a plain local path")?;
                let real = resolve(&path, purpose != Purpose::Part, &self.private)?;
                if real.starts_with(folder) {
                    Ok(())
                } else {
                    Err(format!(
                        "a page can only read files below {}",
                        shown(folder)
                    ))
                }
            }
            // What the page already has. Nothing is fetched.
            "data" | "blob" | "about" if purpose != Purpose::Page => Ok(()),
            _ => url::check_web(url, self.allow_remote).map_err(|denied| match denied {
                Denied::Remote(host) => {
                    format!("{host} is not on this computer. Add --allow-remote to load it")
                }
                Denied::Never(why) => why,
            }),
        }
    }
}

/// Follows links and `..`, and returns the real path of a file that may be read. A document also
/// has to be one by its name.
pub(super) fn resolve(path: &Path, is_document: bool, private: &Path) -> Result<PathBuf, String> {
    const SECRET: &str = "this is a well-known place for secrets";
    if is_secret(&normal(path), Kind::File) {
        return Err(SECRET.to_owned());
    }
    let real = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", shown(path)))?;
    if is_secret(&real, Kind::File) || real.starts_with(private) {
        return Err(SECRET.to_owned());
    }
    if !real.is_file() {
        return Err(format!("{} is not a regular file", shown(path)));
    }
    let extension = real
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    if is_document && !extension.is_some_and(|e| DOCUMENTS.contains(&e.as_str())) {
        return Err("only .html, .htm, .xhtml and .svg files can be shown".to_owned());
    }
    Ok(real)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    const ALL: [Purpose; 3] = [Purpose::Page, Purpose::Frame, Purpose::Part];

    fn rules(folder: Option<&Path>, allow_remote: bool) -> Rules {
        Rules {
            allow_remote,
            folder: folder.map(|f| f.canonicalize().unwrap()),
            private: "/nowhere".into(),
        }
    }

    #[test]
    fn files_stay_below_the_folder_of_the_page() {
        let scratch = tempfile::tempdir().unwrap();
        let (top, site) = (scratch.path(), scratch.path().join("site"));
        fs::create_dir_all(site.join("sub")).unwrap();
        for name in [
            "outside.js",
            "outside.html",
            "site/page.html",
            "site/notes.txt",
        ] {
            fs::write(top.join(name), "x").unwrap();
        }
        for name in [
            "site/sub/ok.js",
            "site/sub/ok.html",
            "site/prod.env",
            "site/.env.html",
        ] {
            fs::write(top.join(name), "x").unwrap();
        }
        symlink("../outside.js", site.join("escape.js")).unwrap();
        symlink("../outside.html", site.join("escape.html")).unwrap();
        symlink("..", site.join("up")).unwrap();
        symlink(".env.html", site.join("alias.html")).unwrap();

        for allow_remote in [false, true] {
            let rules = rules(Some(&site), allow_remote);
            let allowed = |name: &str, purpose| {
                let url = format!("{}/{name}", url::file_url(&site));
                rules.check(&url, purpose, false).is_ok()
            };
            for name in ["sub/ok.js", "sub/ok.html", "notes.txt", "sub/../notes.txt"] {
                assert!(allowed(name, Purpose::Part), "{name}");
            }
            for name in [
                "../outside.js",
                "%2E%2E/outside.js",
                "escape.js",
                "up/outside.js",
                "prod.env",
                "%2eenv.html",
                "alias.html",
                "missing.js",
                "sub",
                "",
            ] {
                assert!(!allowed(name, Purpose::Part), "{name}");
            }
            for purpose in [Purpose::Page, Purpose::Frame] {
                assert!(allowed("sub/ok.html", purpose));
                for name in [
                    "notes.txt",
                    "sub/",
                    "../outside.html",
                    "escape.html",
                    "prod.env",
                ] {
                    assert!(!allowed(name, purpose), "{name}");
                }
            }
        }
        // A web server cannot send anybody to a file, whatever page asked for it.
        let page = url::file_url(&site.join("page.html"));
        for purpose in ALL {
            assert!(
                rules(Some(&site), true)
                    .check(&page, purpose, false)
                    .is_ok()
            );
            assert!(
                rules(Some(&site), true)
                    .check(&page, purpose, true)
                    .is_err()
            );
            assert!(rules(None, true).check(&page, purpose, false).is_err());
        }
    }

    #[test]
    fn only_files_below_the_folder_can_be_missing() {
        let scratch = tempfile::tempdir().unwrap();
        fs::write(scratch.path().join("a.js"), "x").unwrap();
        let folder = url::file_url(&scratch.path().canonicalize().unwrap());
        let is_missing = |folder, url: &str| rules(folder, true).is_missing(url);
        let site = Some(scratch.path());
        assert!(is_missing(site, &format!("{folder}/b.js")));
        assert!(!is_missing(None, &format!("{folder}/b.js")));
        for url in [
            &format!("{folder}/a.js"),
            &format!("{folder}/../b.js"),
            "file:///b.js",
            "http://localhost/b.js",
        ] {
            assert!(!is_missing(site, url), "{url}");
        }
    }

    #[test]
    fn the_state_of_the_pool_is_private_wherever_it_is() {
        let scratch = tempfile::tempdir().unwrap();
        let site = scratch.path().canonicalize().unwrap();
        fs::create_dir(site.join("pool")).unwrap();
        fs::write(site.join("pool/state.json"), "x").unwrap();
        let mut rules = rules(Some(&site), false);
        let url = url::file_url(&site.join("pool/state.json"));
        assert!(rules.check(&url, Purpose::Part, false).is_ok());
        rules.private = site.join("pool");
        assert!(rules.check(&url, Purpose::Part, false).is_err());
    }

    #[test]
    fn requests_of_a_local_page_stay_on_this_computer() {
        let (local, remote) = (rules(None, false), rules(None, true));
        for purpose in ALL {
            assert!(
                local
                    .check("http://127.0.0.1:3000/a", purpose, false)
                    .is_ok()
            );
            for url in [
                "https://example.com/a.js",
                "http://0.0.0.0:3000/",
                "http://10.0.0.1/",
            ] {
                let why = local.check(url, purpose, true).unwrap_err();
                assert!(why.contains("--allow-remote"), "{why}");
                assert!(remote.check(url, purpose, true).is_ok());
            }
            for url in ["chrome://settings", "ftp://localhost/", "nonsense"] {
                assert!(remote.check(url, purpose, false).is_err(), "{url}");
            }
        }
        for url in [
            "data:text/plain,a b",
            "blob:http://localhost/1",
            "about:srcdoc",
        ] {
            assert!(local.check(url, Purpose::Frame, false).is_ok(), "{url}");
            assert!(remote.check(url, Purpose::Page, false).is_err(), "{url}");
        }
    }
}
