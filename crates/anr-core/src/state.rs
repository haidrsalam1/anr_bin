//! What the app remembers: its installs, verified packages and past operations.
use crate::error::{Error, IoContext, Result};
use crate::fsutil;
use crate::model::LauncherKind;
use crate::package::Kind;
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// An installation made by this app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRecord {
    /// Game name at that time.
    pub game: String,
    /// Package.
    pub kind: Kind,
    /// ANR version.
    pub version: String,
    /// Time of the last change.
    pub installed: chrono::DateTime<chrono::Utc>,
    /// Recovery point from before ANR was first installed. `None` if ANR was there before this app.
    pub original: Option<Uuid>,
    /// Launchers whose settings this app changed.
    pub configured: Vec<(LauncherKind, String)>,
    /// Installed files relative to the executable's folder, with their SHA-256.
    pub files: BTreeMap<PathBuf, String>,
}

/// Persistent state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Installs by executable folder.
    pub installs: BTreeMap<PathBuf, InstallRecord>,
    /// ANR versions by the SHA-256 of their provider DLL.
    pub versions: BTreeMap<String, String>,
    /// Verified packages: file name and SHA-256, so that they can be used offline.
    pub packages: BTreeMap<String, String>,
    /// Proton version that Steam games had before this app chose another, by app id. `None`: chosen by Steam.
    pub protons: BTreeMap<String, Option<String>>,
}

fn file(paths: &Paths) -> PathBuf {
    paths.app_data().join("state.json")
}

impl State {
    /// Loads the state; empty if there is none.
    pub fn load(paths: &Paths) -> Result<Self> {
        let file = file(paths);
        if !file.exists() {
            return Ok(Self::default());
        }
        serde_json::from_str(&fsutil::read_text(&file)?).map_err(|e| Error::format(&file, e))
    }

    /// Saves the state.
    pub fn save(&self, paths: &Paths) -> Result<()> {
        let file = file(paths);
        let text = serde_json::to_vec_pretty(self).map_err(|e| Error::format(&file, e))?;
        fsutil::write_atomic(&file, &text)
    }

    /// Installed version in `dir`, from the record or the provider DLL. `None` if it is not known.
    pub fn version(&self, dir: &Path, provider_sha256: Option<&str>) -> Option<&str> {
        let by_file = provider_sha256.and_then(|hash| self.versions.get(hash));
        by_file.or_else(|| Some(&self.installs.get(dir)?.version)).map(String::as_str)
    }
}

/// A finished operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Activity {
    /// When.
    pub time: chrono::DateTime<chrono::Utc>,
    /// Game name.
    pub game: String,
    /// Operation, such as "Install".
    pub operation: String,
    /// Whether it succeeded.
    pub success: bool,
    /// Result or error.
    pub detail: String,
}

fn activity_file(paths: &Paths) -> PathBuf {
    paths.app_data().join("activity.jsonl")
}

/// Appends to the activity log.
pub fn record(paths: &Paths, game: &str, operation: &str, result: Result<&str, &Error>) -> Result<()> {
    let detail = result.map_or_else(ToString::to_string, str::to_owned);
    let success = result.is_ok();
    tracing::info!(game, operation, success, detail);
    let entry = Activity { time: chrono::Utc::now(), game: game.into(), operation: operation.into(), success, detail };
    let file = activity_file(paths);
    fsutil::create_dir(&paths.app_data())?;
    let mut line = serde_json::to_string(&entry).map_err(|e| Error::format(&file, e))?;
    line.push('\n');
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&file).ctx("cannot open", &file)?;
    out.write_all(line.as_bytes()).ctx("cannot write", &file)
}

/// Past operations, newest first.
pub fn activities(paths: &Paths, limit: usize) -> Result<Vec<Activity>> {
    let file = activity_file(paths);
    if !file.exists() {
        return Ok(vec![]);
    }
    let text = fsutil::read_text(&file)?;
    // A line cut off by a crash is skipped.
    Ok(text.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(limit).collect())
}
