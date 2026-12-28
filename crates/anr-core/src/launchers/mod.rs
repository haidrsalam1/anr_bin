//! One adapter per launcher behind a common interface.
#[cfg(not(windows))]
pub mod bottles;
#[cfg(not(windows))]
pub mod heroic;
#[cfg(not(windows))]
pub mod lutris;
pub mod steam;

use crate::error::{Error, Result};
use crate::fsutil;
use crate::model::{CompatTool, LauncherEntry, LauncherKind};
use crate::overrides;
use crate::paths::Paths;
use crate::platform::{canonicalize, same_path};
use crate::settings::Settings;
use std::path::{Path, PathBuf};

/// A game as one launcher describes it.
#[derive(Debug, Clone)]
pub struct FoundGame {
    /// Name.
    pub name: String,
    /// Installation directory.
    pub install_dir: PathBuf,
    /// Executable the launcher starts, if it says so.
    pub executable: Option<PathBuf>,
    /// Launch settings.
    pub entry: LauncherEntry,
    /// Cover image.
    pub cover: Option<PathBuf>,
}

/// Games found by one adapter, and what went wrong on the way.
#[derive(Debug, Default)]
pub struct Found {
    /// Games.
    pub games: Vec<FoundGame>,
    /// Problems worth showing: unreadable files, missing directories.
    pub warnings: Vec<String>,
}

impl Found {
    fn warn(&mut self, error: impl ToString) {
        let message = error.to_string();
        tracing::warn!("{message}");
        self.warnings.push(message);
    }
}

/// What the app needs from a launcher.
///
/// The three configuration methods are pure: they take the current text of the entry's config file and return the
/// wanted text. Reading, writing and checking are shared by all launchers, see [`plan`], [`commit`] and [`revert`].
pub trait LauncherAdapter: Send + Sync {
    /// Which launcher this is.
    fn kind(&self) -> LauncherKind;
    /// Data directories of installed copies (native and Flatpak).
    fn detect(&self) -> Vec<PathBuf>;
    /// Installed Windows games.
    fn discover(&self) -> Found;
    /// Installed Wine and Proton versions.
    fn tools(&self) -> Vec<CompatTool>;
    /// Names of the launcher's processes.
    fn process_names(&self) -> &'static [&'static str];
    /// The game's own `WINEDLLOVERRIDES` value.
    fn current(&self, file: &Path, text: &str, app_id: &str) -> Result<Option<String>>;
    /// Config text with `dll` loaded native first.
    fn with_override(&self, file: &Path, text: &str, app_id: &str, dll: &str) -> Result<String>;
    /// Config text without that override.
    fn without_override(&self, file: &Path, text: &str, app_id: &str, dll: &str) -> Result<String>;
}

/// All adapters. On Windows only Steam; other games can be added by hand.
pub fn adapters(paths: &Paths, settings: &Settings) -> Vec<Box<dyn LauncherAdapter>> {
    vec![
        Box::new(steam::Steam::new(paths.clone(), settings.extra_steam_dirs.clone())),
        #[cfg(not(windows))]
        Box::new(lutris::Lutris::new(paths.clone())),
        #[cfg(not(windows))]
        Box::new(heroic::Heroic::new(paths.clone())),
        #[cfg(not(windows))]
        Box::new(bottles::Bottles::new(paths.clone())),
    ]
}

/// A config file before and after a change, for undoing it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConfigChange {
    /// The file.
    pub file: PathBuf,
    /// Its text before; `None` if it did not exist.
    pub before: Option<String>,
    /// Its text after.
    pub after: String,
}

fn load(entry: &LauncherEntry) -> Result<(PathBuf, Option<String>)> {
    if let Some(reason) = &entry.limitation {
        return Err(Error::ConfigUnsupported(reason.clone()));
    }
    let file = entry
        .config_file
        .clone()
        .ok_or_else(|| Error::ConfigUnsupported(format!("{} has no settings file for this game", entry.kind)))?;
    let text = if file.exists() { Some(fsutil::read_text(&file)?) } else { None };
    Ok((file, text))
}

/// Load order of `dll` in the game's launch settings.
pub fn override_mode(adapter: &dyn LauncherAdapter, entry: &LauncherEntry, dll: &str) -> Result<Option<String>> {
    let (file, text) = load(entry)?;
    let value = adapter.current(&file, &text.unwrap_or_default(), &entry.app_id)?;
    Ok(value.and_then(|v| overrides::mode_of(&v, dll)))
}

/// Computes the change that adds or removes the override, without writing. `None` if nothing needs to change.
pub fn plan(
    adapter: &dyn LauncherAdapter,
    entry: &LauncherEntry,
    dll: &str,
    add: bool,
) -> Result<Option<ConfigChange>> {
    let (file, before) = load(entry)?;
    let text = before.clone().unwrap_or_default();
    let after = if add {
        adapter.with_override(&file, &text, &entry.app_id, dll)?
    } else {
        adapter.without_override(&file, &text, &entry.app_id, dll)?
    };
    if after == text {
        return Ok(None);
    }
    let mode = adapter.current(&file, &after, &entry.app_id)?.and_then(|v| overrides::mode_of(&v, dll));
    if mode.is_some_and(|m| overrides::is_native_first(&m)) != add {
        return Err(Error::Verification(format!("{} would not accept the launch setting", entry.kind)));
    }
    Ok(Some(ConfigChange { file, before, after }))
}

/// Writes a planned change and reads it back.
pub fn commit(change: &ConfigChange) -> Result<()> {
    let current = if change.file.exists() { Some(fsutil::read_text(&change.file)?) } else { None };
    if current != change.before {
        return Err(Error::Verification(format!("{} changed in the meantime", change.file.display())));
    }
    fsutil::write_atomic(&change.file, change.after.as_bytes())?;
    if fsutil::read_text(&change.file)? != change.after {
        return Err(Error::Verification(format!("{} was not written correctly", change.file.display())));
    }
    Ok(())
}

/// Undoes a change. Returns whether the file was still as we left it; if not, it is not touched.
pub fn revert(change: &ConfigChange) -> Result<bool> {
    let current = if change.file.exists() { Some(fsutil::read_text(&change.file)?) } else { None };
    if current == change.before {
        return Ok(true);
    }
    if current.as_ref() != Some(&change.after) {
        return Ok(false);
    }
    match &change.before {
        Some(text) => fsutil::write_atomic(&change.file, text.as_bytes())?,
        None => fsutil::remove_file(&change.file)?,
    }
    Ok(true)
}

/// Directories among `candidates` that exist, resolved and without repeats.
fn existing_dirs(candidates: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec![];
    for dir in candidates.into_iter().filter_map(|c| canonicalize(&c).ok()).filter(|d| d.is_dir()) {
        if !dirs.iter().any(|d| same_path(d, &dir)) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Subdirectories of `dir`, sorted; none if it cannot be read.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<_> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs
}

/// A tool for each subdirectory of `dir`.
#[cfg(not(windows))]
fn tools_in(dir: &Path, only: Option<crate::model::ToolKind>) -> Vec<CompatTool> {
    subdirs(dir)
        .into_iter()
        .filter_map(|path| {
            let mut tool = CompatTool::from_name(&path.file_name()?.to_string_lossy(), Some(path.clone()));
            if let Some(kind) = only {
                tool.kind = kind;
            }
            Some(tool)
        })
        .collect()
}
