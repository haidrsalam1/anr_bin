//! User settings, stored as TOML.
use crate::error::{Error, Result};
use crate::fsutil;
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Which releases are offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Releases not marked as pre-release on GitHub.
    #[default]
    Stable,
    /// Pre-releases too.
    Beta,
}

/// Colour scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// Follow the desktop.
    #[default]
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

/// How much is logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// Problems only.
    Warn,
    /// Operations and file changes.
    #[default]
    Info,
    /// Everything.
    Debug,
}

/// A game folder added by hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualGame {
    /// Shown name.
    pub name: String,
    /// Folder of the game.
    pub path: PathBuf,
}

/// All settings. Missing keys take their defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Look for games when the app starts.
    pub auto_discovery: bool,
    /// Check for a new ANR release when the app starts.
    pub check_updates: bool,
    /// Additional Steam folders or libraries.
    pub extra_steam_dirs: Vec<PathBuf>,
    /// Where packages are kept; the cache directory if unset.
    pub download_dir: Option<PathBuf>,
    /// Where recovery points are kept; the data directory if unset.
    pub backup_dir: Option<PathBuf>,
    /// Release channel.
    pub channel: Channel,
    /// Log level.
    pub log_level: LogLevel,
    /// Colour scheme.
    pub appearance: Appearance,
    /// Games added by hand.
    pub manual_games: Vec<ManualGame>,
    /// Executables chosen by the user, by game id.
    pub executables: BTreeMap<String, PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_discovery: true,
            check_updates: true,
            extra_steam_dirs: vec![],
            download_dir: None,
            backup_dir: None,
            channel: Channel::default(),
            log_level: LogLevel::default(),
            appearance: Appearance::default(),
            manual_games: vec![],
            executables: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Loads the settings; defaults if there is no file yet.
    pub fn load(paths: &Paths) -> Result<Self> {
        let file = paths.settings_file();
        if !file.exists() {
            return Ok(Self::default());
        }
        toml::from_str(&fsutil::read_text(&file)?).map_err(|e| Error::format(&file, e))
    }

    /// Saves the settings.
    pub fn save(&self, paths: &Paths) -> Result<()> {
        let file = paths.settings_file();
        let text = toml::to_string_pretty(self).map_err(|e| Error::format(&file, e))?;
        fsutil::write_atomic(&file, text.as_bytes())
    }

    /// Effective download directory.
    pub fn downloads(&self, paths: &Paths) -> PathBuf {
        self.download_dir.clone().unwrap_or_else(|| paths.app_cache().join("downloads"))
    }

    /// Effective directory of recovery points.
    pub fn backups(&self, paths: &Paths) -> PathBuf {
        self.backup_dir.clone().unwrap_or_else(|| paths.app_data().join("backups"))
    }
}
