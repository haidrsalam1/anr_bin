//! Games and the launchers that start them.
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// A supported launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LauncherKind {
    /// Steam.
    Steam,
    /// Lutris.
    Lutris,
    /// Heroic Games Launcher.
    Heroic,
    /// Bottles.
    Bottles,
    /// A folder added by hand; the user sets the launch option.
    Manual,
}

impl fmt::Display for LauncherKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Steam => "Steam",
            Self::Lutris => "Lutris",
            Self::Heroic => "Heroic",
            Self::Bottles => "Bottles",
            Self::Manual => "Added by hand",
        })
    }
}

/// Kind of compatibility layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolKind {
    /// Valve's Proton or a derivative.
    Proton,
    /// Plain Wine.
    Wine,
}

/// A Wine or Proton version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatTool {
    /// Name as the launcher shows it.
    pub name: String,
    /// Proton or Wine.
    pub kind: ToolKind,
    /// Its directory or binary, if known.
    pub path: Option<PathBuf>,
}

impl CompatTool {
    /// A tool whose kind follows from its name.
    pub fn from_name(name: &str, path: Option<PathBuf>) -> Self {
        let lower = name.to_lowercase();
        let kind = if lower.contains("proton") || lower.contains("umu") { ToolKind::Proton } else { ToolKind::Wine };
        Self { name: name.into(), kind, path }
    }
}

/// How one launcher knows a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherEntry {
    /// The launcher.
    pub kind: LauncherKind,
    /// The launcher's id of the game.
    pub app_id: String,
    /// The file that holds the game's launch settings, if there is one.
    pub config_file: Option<PathBuf>,
    /// Wine prefix.
    pub prefix: Option<PathBuf>,
    /// Selected compatibility tool, if known.
    pub tool: Option<CompatTool>,
    /// What stands in the way of automatic configuration, if anything.
    pub limitation: Option<String>,
}

/// An installed game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    /// Stable id: launcher and the launcher's id.
    pub id: String,
    /// Name.
    pub name: String,
    /// Installation directory.
    pub install_dir: PathBuf,
    /// The executable that renders the game, if it could be determined.
    pub executable: Option<PathBuf>,
    /// All plausible executables, best first.
    pub candidates: Vec<PathBuf>,
    /// Launchers with this game, at least one.
    pub launchers: Vec<LauncherEntry>,
    /// Cover image.
    pub cover: Option<PathBuf>,
}

impl Game {
    /// Folder of the executable, where ANR goes.
    pub fn exe_dir(&self) -> Option<PathBuf> {
        self.executable.as_ref()?.parent().map(Into::into)
    }

    /// Names of the launchers, for display.
    pub fn launcher_names(&self) -> String {
        self.launchers.iter().map(|l| l.kind.to_string()).collect::<Vec<_>>().join(", ")
    }
}
