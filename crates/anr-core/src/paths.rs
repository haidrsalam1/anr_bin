//! Every filesystem root the core uses, so that tests can redirect all of them.
use std::path::{Path, PathBuf};

/// Also the folder name in older versions, so it stays when the app is renamed.
const APP: &str = "anr-manager";

/// Roots of the user's and the system's files.
#[derive(Debug, Clone)]
pub struct Paths {
    /// Home directory.
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`, on Windows `%APPDATA%`.
    pub config_home: PathBuf,
    /// `$XDG_DATA_HOME`, on Windows `%LOCALAPPDATA%`.
    pub data_home: PathBuf,
    /// `$XDG_CACHE_HOME`.
    pub cache_home: PathBuf,
    /// `/proc`.
    pub proc: PathBuf,
    /// `/sys`.
    pub sys: PathBuf,
    /// `/usr/share`.
    pub usr_share: PathBuf,
}

impl Paths {
    /// The real locations, from the environment. `None` without a home directory.
    pub fn from_env() -> Option<Self> {
        let home = std::env::home_dir().filter(|h| h.is_absolute())?;
        Some(Self::from_home(home))
    }

    #[cfg(windows)]
    fn from_home(home: PathBuf) -> Self {
        let folder = |var: &str, default: &str| {
            let path = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute());
            path.unwrap_or_else(|| home.join(default))
        };
        let local = folder("LOCALAPPDATA", "AppData\\Local");
        // The last three are only read on Linux.
        Self {
            config_home: folder("APPDATA", "AppData\\Roaming"),
            cache_home: local.join(APP).join("cache"),
            data_home: local,
            home,
            proc: PathBuf::new(),
            sys: PathBuf::new(),
            usr_share: PathBuf::new(),
        }
    }

    #[cfg(not(windows))]
    fn from_home(home: PathBuf) -> Self {
        let xdg = |var: &str, default: &str| {
            std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(default))
        };
        Self {
            config_home: xdg("XDG_CONFIG_HOME", ".config"),
            data_home: xdg("XDG_DATA_HOME", ".local/share"),
            cache_home: xdg("XDG_CACHE_HOME", ".cache"),
            home,
            proc: "/proc".into(),
            sys: "/sys".into(),
            usr_share: "/usr/share".into(),
        }
    }

    /// All roots inside `root`, for tests.
    pub fn isolated(root: &Path) -> Self {
        let home = root.join("home");
        Self {
            config_home: home.join(".config"),
            data_home: home.join(".local/share"),
            cache_home: home.join(".cache"),
            home,
            proc: root.join("proc"),
            sys: root.join("sys"),
            usr_share: root.join("usr/share"),
        }
    }

    /// Settings file.
    pub fn settings_file(&self) -> PathBuf {
        self.config_home.join(APP).join("settings.toml")
    }
    /// The app's data directory.
    pub fn app_data(&self) -> PathBuf {
        self.data_home.join(APP)
    }
    /// The app's cache directory.
    pub fn app_cache(&self) -> PathBuf {
        self.cache_home.join(APP)
    }
    /// Log directory.
    pub fn logs(&self) -> PathBuf {
        self.app_data().join("logs")
    }
    /// `path` with a leading `~` replaced by the home directory.
    pub fn expand(&self, path: &str) -> PathBuf {
        match path.strip_prefix('~') {
            Some("") => self.home.clone(),
            Some(rest) if rest.starts_with(['/', std::path::MAIN_SEPARATOR]) => self.home.join(&rest[1..]),
            _ => path.into(),
        }
    }
}
