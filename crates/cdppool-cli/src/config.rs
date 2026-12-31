//! Layered settings: defaults, the user's file, the repository's files, then flags.
//!
//! A repository arrives with a `git clone`, so its files are not trusted. They can set the size of
//! the window and make limits stricter. They cannot let a page out of this computer, choose the
//! program that is executed, or move the state: see [`Trusted`](crate::layer::Trusted).

#![forbid(unsafe_code)]

use crate::{
    args::Options,
    exit::{Failure, Result},
    layer::{Layer, broken},
    values::{self, Wrong},
};
use cdppool_core::{Launch, MAX_PIXELS, View, open_regular, shown};
use std::{
    env,
    fmt::Display,
    fs::File,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

const REPO_FILE: &str = ".cdppool.toml";
const TIMEOUT: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(5 * 60);

/// Where a value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Default,
    User,
    Repo,
    Flag,
}

impl Source {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::User => "user",
            Self::Repo => "repo",
            Self::Flag => "flag",
        }
    }
}

/// A value that remembers which layer set it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Setting<T> {
    pub(crate) value: T,
    pub(crate) source: Source,
}

impl<T> Setting<T> {
    const fn new(value: T) -> Self {
        Self {
            value,
            source: Source::Default,
        }
    }

    fn set(&mut self, value: impl Into<Option<T>>, source: Source) {
        if let Some(value) = value.into() {
            *self = Self { value, source };
        }
    }
}

/// The settings in effect.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub(crate) width: Setting<u32>,
    pub(crate) height: Setting<u32>,
    pub(crate) scale: Setting<f64>,
    pub(crate) timeout: Setting<Duration>,
    pub(crate) idle: Setting<Duration>,
    /// In device pixels.
    pub(crate) max_page_height: Setting<u32>,
    pub(crate) allow_remote: Setting<bool>,
    pub(crate) sandbox: Setting<bool>,
    /// `None` looks for one.
    pub(crate) browser: Setting<Option<PathBuf>>,
    pub(crate) state_dir: Setting<PathBuf>,
    /// Files that were read.
    pub(crate) user_file: Option<PathBuf>,
    pub(crate) repo_files: Vec<PathBuf>,
    /// What a repository asked for and did not get.
    pub(crate) ignored: Vec<String>,
}

impl Config {
    fn defaults(state_dir: PathBuf) -> Self {
        let view = View::default();
        Self {
            width: Setting::new(view.width),
            height: Setting::new(view.height),
            scale: Setting::new(view.scale),
            timeout: Setting::new(TIMEOUT),
            idle: Setting::new(IDLE),
            max_page_height: Setting::new(MAX_PIXELS),
            allow_remote: Setting::new(false),
            sandbox: Setting::new(true),
            browser: Setting::new(None),
            state_dir: Setting::new(state_dir),
            user_file: None,
            repo_files: Vec::new(),
            ignored: Vec::new(),
        }
    }

    /// Everything but the files of a repository. Enough to find the pool.
    pub(crate) fn of_user(options: &Options) -> Result<Self> {
        Self::load(options, None)
    }

    /// Reads all layers for a folder, which has to be absolute and without links.
    pub(crate) fn load(options: &Options, root: Option<&Path>) -> Result<Self> {
        let mut config = Self::defaults(default_state_dir().unwrap_or_default());
        if let Some((path, file)) = user_file()? {
            config.apply(Layer::read(file, &path, true)?, Source::User, &path)?;
            config.user_file = Some(path);
        }
        for folder in root.map(repo_folders).unwrap_or_default() {
            let path = folder.join(REPO_FILE);
            // A broken link or a folder with this name must not pass for "no file".
            if let Some(file) = open_regular(&path).map_err(|e| Failure::config(e.to_string()))? {
                config.apply(Layer::read(file, &path, false)?, Source::Repo, &path)?;
                config.repo_files.push(path);
            }
        }
        config.apply_flags(options);
        if config.state_dir.value.as_os_str().is_empty() {
            let what = "there is no home folder for the state. Set HOME, or use --state-dir";
            return Err(Failure::config(what));
        }
        Ok(config)
    }

    fn apply(&mut self, layer: Layer, source: Source, path: &Path) -> Result<()> {
        let merge = Merge { source, path };
        merge.free("width", layer.width, &mut self.width, values::edge)?;
        merge.free("height", layer.height, &mut self.height, values::edge)?;
        merge.free("scale", layer.scale, &mut self.scale, values::scale)?;
        let ignored = [
            merge.strict("timeout", layer.timeout, &mut self.timeout, values::timeout)?,
            merge.strict(
                "idle_minutes",
                layer.idle_minutes,
                &mut self.idle,
                values::idle,
            )?,
            merge.strict(
                "max_page_height",
                layer.max_page_height,
                &mut self.max_page_height,
                values::page_height,
            )?,
        ];
        self.ignored.extend(ignored.into_iter().flatten());
        // These are never set in the file of a repository. See `Layer::read`.
        let trusted = layer.trusted;
        self.allow_remote.set(trusted.allow_remote, source);
        self.sandbox.set(trusted.sandbox, source);
        self.browser
            .set(trusted.browser.map(|path| Some(path.into())), source);
        self.state_dir
            .set(trusted.state_dir.map(PathBuf::from), source);
        Ok(())
    }

    fn apply_flags(&mut self, options: &Options) {
        let source = Source::Flag;
        self.width.set(options.width, source);
        self.height.set(options.height, source);
        self.scale.set(options.scale, source);
        self.timeout.set(options.timeout, source);
        self.idle.set(options.idle, source);
        self.allow_remote.set(options.allow_remote, source);
        self.sandbox.set(options.sandbox, source);
        self.browser.set(options.browser.clone().map(Some), source);
        self.state_dir.set(options.state_dir.clone(), source);
    }

    pub(crate) fn view(&self, options: &Options) -> View {
        View {
            width: self.width.value,
            height: self.height.value,
            scale: self.scale.value,
            dark: options.dark,
            wait: options.wait,
        }
    }

    pub(crate) fn launch(&self) -> Result<Launch> {
        let daemon = env::current_exe();
        let daemon = daemon.map_err(|e| Failure::usage(format!("cannot find cdppool: {e}")))?;
        Ok(Launch {
            state_dir: self.state_dir.value.clone(),
            daemon,
            browser: self.browser.value.clone(),
            idle: self.idle.value,
            sandbox: self.sandbox.value,
        })
    }
}

/// Merges the values of one file.
struct Merge<'a> {
    source: Source,
    path: &'a Path,
}

impl Merge<'_> {
    fn free<V, T>(
        &self,
        key: &str,
        given: Option<V>,
        setting: &mut Setting<T>,
        check: impl Fn(V) -> Result<T, Wrong>,
    ) -> Result<()> {
        setting.set(self.checked(key, given, check)?, self.source);
        Ok(())
    }

    /// For values where lower means stricter. Returns what a repository tried to raise.
    fn strict<V: Copy + Display, T: PartialOrd>(
        &self,
        key: &str,
        given: Option<V>,
        setting: &mut Setting<T>,
        check: impl Fn(V) -> Result<T, Wrong>,
    ) -> Result<Option<String>> {
        let (Some(value), Some(given)) = (self.checked(key, given, check)?, given) else {
            return Ok(None);
        };
        if self.source == Source::Repo && value > setting.value {
            let path = shown(self.path);
            return Ok(Some(format!(
                "{key} = {given} in {path}: a repository can only lower it"
            )));
        }
        setting.set(value, self.source);
        Ok(None)
    }

    fn checked<V, T>(
        &self,
        key: &str,
        given: Option<V>,
        check: impl Fn(V) -> Result<T, Wrong>,
    ) -> Result<Option<T>> {
        let value = given.map(check).transpose();
        value.map_err(|wrong| broken(self.path, &format!("{key} {wrong}")))
    }
}

fn absolute(variable: &str) -> Option<PathBuf> {
    let path = env::var_os(variable).map(PathBuf::from);
    path.filter(|path| path.is_absolute())
}

fn default_state_dir() -> Option<PathBuf> {
    let home = absolute("HOME");
    let caches = if cfg!(target_os = "macos") {
        home?.join("Library/Caches")
    } else {
        absolute("XDG_CACHE_HOME").or_else(|| Some(home?.join(".cache")))?
    };
    Some(caches.join("cdppool"))
}

/// The first of these that exists. The user may link it into a repository of dotfiles, so links
/// are fine here.
fn user_file() -> Result<Option<(PathBuf, File)>> {
    let home = absolute("HOME");
    let config = absolute("XDG_CONFIG_HOME").or_else(|| Some(home.as_ref()?.join(".config")));
    let library = home.filter(|_| cfg!(target_os = "macos"));
    let library = library.map(|home| home.join("Library/Application Support"));
    for folder in [config, library].into_iter().flatten() {
        let path = folder.join("cdppool/config.toml");
        match File::open(&path) {
            Ok(file) => return Ok(Some((path, file))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(broken(&path, &e.to_string())),
        }
    }
    Ok(None)
}

/// The folders whose files count, from the top of the repository down to `root`. Outside of a
/// repository, the current folder takes the place of the top, if `root` is below it. Nothing
/// further up counts, so nobody can plant a file in `/tmp`.
fn repo_folders(root: &Path) -> Vec<&Path> {
    let is_top = |folder: &&Path| folder.join(".git").symlink_metadata().is_ok();
    let current = env::current_dir().and_then(|folder| folder.canonicalize());
    let is_current = |folder: &&Path| current.as_ref().is_ok_and(|current| current == folder);
    let top = root.ancestors().find(is_top);
    let top = top
        .or_else(|| root.ancestors().find(is_current))
        .unwrap_or(root);
    let folders = root.ancestors().take_while(|f| f.starts_with(top));
    let mut folders: Vec<&Path> = folders.collect();
    folders.reverse();
    folders
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(config: &mut Config, text: &str, source: Source) -> Result<()> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("x.toml");
        std::fs::write(&path, text).unwrap();
        let file = File::open(&path).unwrap();
        let layer = Layer::read(file, Path::new("x.toml"), source == Source::User)?;
        config.apply(layer, source, Path::new("x.toml"))
    }

    fn defaults() -> Config {
        Config::defaults("/state".into())
    }

    #[test]
    fn later_layers_win() {
        let mut config = defaults();
        apply(
            &mut config,
            "width = 1000\nheight = 900\nscale = 1",
            Source::User,
        )
        .unwrap();
        apply(&mut config, "width = 390\nheight = 844", Source::Repo).unwrap();
        config.apply_flags(&Options {
            height: Some(700),
            ..Options::default()
        });
        assert_eq!(
            (config.width.value, config.width.source),
            (390, Source::Repo)
        );
        assert_eq!(
            (config.height.value, config.height.source),
            (700, Source::Flag)
        );
        assert_eq!(
            (config.scale.value, config.scale.source),
            (1.0, Source::User)
        );
        assert_eq!(config.timeout.source, Source::Default);
    }

    #[test]
    fn a_repository_can_only_lower_limits() {
        let mut config = defaults();
        apply(&mut config, "timeout = 60\nidle_minutes = 2", Source::User).unwrap();
        let repo = "timeout = 61\nidle_minutes = 1.5\nmax_page_height = 4000";
        apply(&mut config, repo, Source::Repo).unwrap();
        assert_eq!(config.timeout.value, Duration::from_secs(60));
        assert_eq!(config.idle.value, Duration::from_secs(90));
        assert_eq!(config.max_page_height.value, 4000);
        let ignored = "timeout = 61 in x.toml: a repository can only lower it";
        assert_eq!(config.ignored, [ignored]);
        // The person at the keyboard decides in the end.
        config.apply_flags(&Options {
            timeout: Some(Duration::from_secs(90)),
            ..Options::default()
        });
        assert_eq!(config.timeout.value, Duration::from_secs(90));
    }

    #[test]
    fn only_the_user_decides_about_trust() {
        let text = "allow_remote = true\nsandbox = false\nbrowser = '/b'\nstate_dir = '/s'";
        let mut config = defaults();
        apply(&mut config, text, Source::User).unwrap();
        assert!(config.allow_remote.value && !config.sandbox.value);
        assert_eq!(config.browser.value, Some("/b".into()));
        assert_eq!(config.state_dir.value, Path::new("/s"));
        let mut config = defaults();
        assert_eq!(apply(&mut config, text, Source::Repo).unwrap_err().exit, 3);
        assert!(!config.allow_remote.value && config.sandbox.value);
    }

    #[test]
    fn values_out_of_range_are_errors() {
        for (text, want) in [
            ("width = 0", "x.toml: width takes a whole number from 16"),
            ("scale = 100", "scale takes a number from 0.25 to 8"),
            ("timeout = nan", "timeout takes seconds"),
            ("idle_minutes = -1", "idle_minutes takes minutes"),
            ("max_page_height = 20000", "from 256 to 16384"),
        ] {
            for source in [Source::User, Source::Repo] {
                let failure = apply(&mut defaults(), text, source).unwrap_err();
                assert_eq!((failure.exit, failure.code), (3, "config"), "{text}");
                assert!(failure.message.contains(want), "{}", failure.message);
            }
        }
    }
}
