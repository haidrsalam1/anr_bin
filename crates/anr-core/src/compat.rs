//! The compatibility report of a game.
use crate::error::Result;
use crate::fsutil;
use crate::gpu::{Gpu, Support};
use crate::model::{CompatTool, Game, LauncherKind, ToolKind};
use crate::optiscaler::{self, Detected};
use crate::package::Kind;
use crate::platform::DLL_OVERRIDES;
use std::fmt;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// State of a check or of the whole game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Fits what ANR documents.
    Compatible,
    /// Expected to work with the listed limits.
    Partial,
    /// Cannot be determined.
    Unknown,
    /// Will not work.
    Unsupported,
    /// ANR is installed.
    Installed,
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Compatible => "Compatible",
            Self::Partial => "Partially compatible",
            Self::Unknown => "Unknown",
            Self::Unsupported => "Unsupported",
            Self::Installed => "Already installed",
        })
    }
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// Result.
    pub state: State,
    /// Explanation.
    pub text: String,
}

impl Check {
    fn new(state: State, text: impl Into<String>) -> Self {
        Self { state, text: text.into() }
    }
}

/// Everything known about running ANR with a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Overall state.
    pub state: State,
    /// Graphics card.
    pub gpu: Check,
    /// Launcher integration.
    pub launcher: Check,
    /// Wine or Proton.
    pub tool: Check,
    /// OptiScaler and ANR files.
    pub optiscaler: Check,
    /// Rendering API.
    pub api: Check,
    /// Package that fits, if it is clear.
    pub package: Option<Kind>,
    /// Whether an installation can be started.
    pub ready: Check,
    /// Known limits, in words.
    pub limitations: Vec<String>,
    /// What is in the executable's folder.
    pub detected: Option<Detected>,
}

/// Notable files of a game.
#[derive(Default)]
struct Files {
    frame_generation: bool,
    anti_cheat: Option<&'static str>,
}

fn scan(dir: &Path) -> Files {
    let mut files = Files::default();
    for entry in WalkDir::new(dir).max_depth(8).into_iter().filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        // ANR's own provider has the same name as NVIDIA's.
        let ours = entry.path().components().any(|c| c.as_os_str() == crate::package::PROVIDER_DIR);
        files.frame_generation |= matches!(name.as_str(), "nvngx_dlssg.dll" | "sl.dlss_g.dll") && !ours;
        if name.starts_with("easyanticheat") || name == "start_protected_game.exe" {
            files.anti_cheat = Some("Easy Anti-Cheat");
        } else if name.starts_with("battleye") || name.starts_with("beclient") {
            files.anti_cheat = Some("BattlEye");
        }
    }
    files
}

fn api(exe: &Path) -> Result<Check> {
    let names = ["d3d12.dll", "vulkan-1.dll", "dxgi.dll", "d3d11.dll"];
    let found = fsutil::contains_text(exe, &names)?;
    let agility = exe.parent().is_some_and(|d| fsutil::find_ci(d, "D3D12").is_some_and(|p| p.is_dir()));
    Ok(match found.as_slice() {
        [true, vulkan, ..] => Check::new(
            State::Compatible,
            if *vulkan { "The game names DirectX 12 and Vulkan" } else { "The game names DirectX 12" },
        ),
        _ if agility => Check::new(State::Compatible, "The game ships the DirectX 12 runtime"),
        [_, true, false, false] => Check::new(State::Compatible, "The game names Vulkan only"),
        [_, _, _, true] => {
            Check::new(State::Unknown, "The game names DirectX 11, not 12. ANR needs DirectX 12 or Vulkan")
        }
        _ => Check::new(State::Unknown, "Cannot be determined before the game runs"),
    })
}

/// Folder other than the chosen one that already holds ANR.
pub fn anr_elsewhere(game: &Game) -> Option<PathBuf> {
    let chosen = game.exe_dir();
    let mut dirs: Vec<_> = game.candidates.iter().filter_map(|c| c.parent()).map(Path::to_path_buf).collect();
    dirs.dedup();
    dirs.into_iter().find(|d| Some(d) != chosen.as_ref() && matches!(optiscaler::detect(d), Ok(Detected::Anr(_))))
}

impl Report {
    /// Says that a part of ANR was deleted and that installing repairs it, see [`crate::engine::Engine::damaged`].
    pub fn mark_damaged(&mut self) {
        self.state = State::Partial;
        self.package = Some(Kind::Full);
        self.optiscaler = Check::new(State::Partial, "A part of ANR was deleted by another program");
        self.ready = Check::new(
            State::Compatible,
            if DLL_OVERRIDES {
                "ANR is damaged: another program deleted a part of it, so it does not work. Install repairs it. \
                 GOverlay's bgmod does this if the game is started through it"
            } else {
                "ANR is damaged: another program deleted a part of it, so it does not work. Install repairs it"
            },
        );
    }
}

fn launcher(game: &Game) -> Check {
    if !DLL_OVERRIDES {
        return Check::new(State::Compatible, format!("{}. No launch setting is needed", game.launcher_names()));
    }
    let limits: Vec<_> = game.launchers.iter().filter_map(|l| l.limitation.clone()).collect();
    if !limits.is_empty() {
        return Check::new(State::Partial, format!("{}: {}", game.launcher_names(), limits.join("; ")));
    }
    if game.launchers.iter().all(|l| l.kind == LauncherKind::Steam) {
        return Check::new(State::Compatible, "Steam launch options, as ANR documents");
    }
    let text = format!("{}: the launch setting is set automatically; ANR documents only Steam", game.launcher_names());
    Check::new(State::Partial, text)
}

/// Proton builds in which the OptiScaler of ANR is known to crash, as named in their `version` file.
///
/// Found with Dying Light 2 and ANR FG V.B20 as version.dll: in every run of this build, code of `nvapi64.dll` ran after
/// OptiScaler had freed the library. The same files started with Proton Hotfix and GE-Proton 11-12, 11-18 and 11-19.
const CRASHING_BUILDS: [&str; 1] = ["experimental-11.0-20261221"];

/// The known crashing build that a game uses, if any.
pub fn crashing_proton(game: &Game) -> Option<&'static str> {
    game.launchers.iter().filter_map(|l| l.tool.as_ref()).find_map(crashing_build)
}

/// An installed version in which ANR was seen to start, for games on a crashing build.
pub fn replacement(tools: &[CompatTool]) -> Option<&CompatTool> {
    let find = |wanted: fn(&str) -> bool| tools.iter().find(|t| wanted(&t.name) && crashing_build(t).is_none());
    find(|name| name == "Proton Hotfix").or_else(|| find(|name| name.starts_with("GE-Proton11-")))
}

/// The known crashing build that a tool is, read from its files because Steam updates Proton in place.
fn crashing_build(tool: &CompatTool) -> Option<&'static str> {
    let path = tool.path.as_ref()?;
    let version = [Some(path.as_path()), path.parent()]
        .into_iter()
        .flatten()
        .find_map(|dir| std::fs::read_to_string(dir.join("version")).ok())?;
    CRASHING_BUILDS.into_iter().find(|build| version.contains(build))
}

fn tool(game: &Game) -> Check {
    if !DLL_OVERRIDES {
        return Check::new(State::Compatible, "Windows runs the game itself");
    }
    let tools: Vec<_> = game.launchers.iter().filter_map(|l| l.tool.as_ref()).collect();
    let names = tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ");
    if tools.is_empty() {
        Check::new(State::Unknown, "No Wine or Proton version is recorded for this game")
    } else if let Some(build) = tools.iter().find_map(|t| crashing_build(t)) {
        Check::new(State::Partial, format!("{names}. ANR can crash a game at the start with this build ({build})"))
    } else if tools.iter().all(|t| t.kind == ToolKind::Proton) {
        Check::new(State::Compatible, names)
    } else {
        Check::new(State::Partial, format!("{names}. ANR documents Proton, not plain Wine"))
    }
}

/// Builds the report. Reads the game's files, so call it off the interface thread.
pub fn report(game: &Game, gpus: &[Gpu]) -> Report {
    let gpu = match gpus.first() {
        None => Check::new(State::Unknown, "No graphics card was recognised"),
        Some(gpu) => {
            let text = format!("{} {}, driver {}", gpu.vendor, gpu.model, gpu.driver);
            match gpu.support {
                Support::Listed => Check::new(State::Compatible, text),
                Support::Unknown => Check::new(State::Unknown, text),
                Support::NotListed => Check::new(State::Unsupported, format!("{text}. Not on ANR's list")),
            }
        }
    };
    let (launcher, tool) = (launcher(game), tool(game));
    let mut limitations = vec![];
    if let Some(build) = crashing_proton(game) {
        limitations.push(format!(
            "This game uses Proton build {build}. With ANR, Dying Light 2 crashed at the start in this build, but not in \
             Proton Hotfix or GE-Proton. If this game does not start, choose one of those in the game's compatibility \
             settings, then search for games again"
        ));
    }
    let files = scan(&game.install_dir);
    if let Some(name) = files.anti_cheat {
        limitations.push(format!(
            "{name} was found. Changing the files of an online game can lead to a ban. Do not install ANR for online play"
        ));
    }
    if !files.frame_generation && !game.candidates.is_empty() {
        limitations.push(
            "No DLSS frame generation files were found. ANR takes the place of DLSS frame generation, so it does nothing in a game without it".into(),
        );
    }
    if !game.candidates.is_empty() && game.executable.is_some() {
        limitations.push("Turn on DLSS frame generation in the game's settings after installing".into());
    }

    let unknown_api = || Check::new(State::Unknown, "Cannot be determined");
    let api = game.executable.as_ref().map_or_else(unknown_api, |exe| api(exe).unwrap_or_else(|_| unknown_api()));
    let detected = game.exe_dir().map(|dir| optiscaler::detect(&dir));
    let (optiscaler, package) = match &detected {
        None => (Check::new(State::Unknown, "The game's executable is not known"), None),
        Some(Err(e)) => (Check::new(State::Unknown, e.to_string()), None),
        Some(Ok(Detected::Nothing)) => (Check::new(State::Compatible, "Not installed"), Some(Kind::Full)),
        Some(Ok(Detected::OptiScaler(name))) => {
            (Check::new(State::Compatible, format!("Installed as {name}; it will be kept")), Some(Kind::Addon))
        }
        Some(Ok(Detected::Anr(anr))) => {
            (Check::new(State::Installed, format!("ANR {} package", anr.kind)), Some(anr.kind))
        }
        Some(Ok(Detected::Unclear(reason))) => (Check::new(State::Unknown, reason.clone()), None),
    };
    let ready =
        if game.candidates.is_empty() && game.executable.is_none() && game.launchers.iter().any(|l| l.tool.is_some()) {
            Check::new(State::Unsupported, "The game's files were not found. Is it still installed?")
        } else if game.candidates.is_empty() && game.executable.is_none() {
            let native = if DLL_OVERRIDES { "; this may be a native Linux game" } else { "" };
            Check::new(State::Unsupported, format!("There is no Windows executable{native}"))
        } else if game.executable.is_none() {
            Check::new(State::Unknown, "Several executables are possible. Choose the one that runs the game")
        } else if gpu.state == State::Unsupported {
            Check::new(State::Unsupported, "ANR does not support this graphics card")
        } else if optiscaler.state == State::Installed {
            Check::new(State::Installed, "ANR is installed")
        } else if let Some(dir) = anr_elsewhere(game) {
            Check::new(
                State::Unknown,
                format!("ANR is already installed in {}. Choose that executable to manage it", dir.display()),
            )
        } else if package.is_none() {
            Check::new(State::Unknown, format!("Not safe to install: {}", optiscaler.text))
        } else {
            Check::new(State::Compatible, "Ready to install")
        };
    let parts = [gpu.state, launcher.state, tool.state, api.state];
    let state = match ready.state {
        State::Compatible if parts.contains(&State::Unknown) => State::Unknown,
        State::Compatible
            if parts.contains(&State::Partial) || !files.frame_generation || files.anti_cheat.is_some() =>
        {
            State::Partial
        }
        other => other,
    };
    let detected = detected.and_then(Result::ok);
    Report { state, gpu, launcher, tool, optiscaler, api, package, ready, limitations, detected }
}
