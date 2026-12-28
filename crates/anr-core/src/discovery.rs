//! Combines the launchers' games into one list without duplicates, and caches it.
use crate::error::{Error, Result};
use crate::exe;
use crate::fsutil;
use crate::launchers::{Found, FoundGame, LauncherAdapter};
use crate::model::{Game, LauncherEntry, LauncherKind};
use crate::paths::Paths;
use crate::platform::{DLL_OVERRIDES, canonicalize, same_path};
use crate::settings::{ManualGame, Settings};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The outcome of a search.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Library {
    /// Games, sorted by name.
    pub games: Vec<Game>,
    /// Problems met on the way.
    pub warnings: Vec<String>,
}

/// Searches all launchers and the games added by hand.
pub fn discover(adapters: &[Box<dyn LauncherAdapter>], settings: &Settings) -> Library {
    let mut library = Library::default();
    let manual = Found { games: settings.manual_games.iter().map(manual_game).collect(), warnings: vec![] };
    for found in adapters.iter().map(|a| a.discover()).chain([manual]) {
        library.warnings.extend(found.warnings);
        for game in found.games {
            add(&mut library.games, game, settings);
        }
    }
    library.games.sort_by_key(|g| g.name.to_lowercase());
    tracing::info!(games = library.games.len(), warnings = library.warnings.len(), "discovery finished");
    library
}

fn manual_game(game: &ManualGame) -> FoundGame {
    FoundGame {
        name: game.name.clone(),
        install_dir: game.path.clone(),
        executable: None,
        cover: None,
        entry: LauncherEntry {
            kind: LauncherKind::Manual,
            app_id: fsutil::sha256_bytes(game.path.as_os_str().as_encoded_bytes())[..16].into(),
            config_file: None,
            prefix: None,
            tool: None,
            limitation: DLL_OVERRIDES
                .then(|| "this game was added by hand; set the launch option in your launcher".into()),
        },
    }
}

fn add(games: &mut Vec<Game>, found: FoundGame, settings: &Settings) {
    let install_dir = canonicalize(&found.install_dir).unwrap_or(found.install_dir);
    let id = format!("{}:{}", found.entry.kind, found.entry.app_id).to_lowercase();
    let ranking = exe::rank(&install_dir, &found.name, found.executable.as_deref());
    let chosen = settings.executables.get(&id).filter(|e| e.is_file()).cloned();
    let executable = chosen.or(ranking.selected).map(|e| canonicalize(&e).unwrap_or(e));
    let folder = executable.as_ref().and_then(|e| e.parent());
    // The same files known to several launchers are one game.
    let same = games.iter_mut().find(|g| match (g.exe_dir(), folder) {
        (Some(a), Some(b)) => same_path(&a, b),
        _ => same_path(&g.install_dir, &install_dir),
    });
    match same {
        Some(game) => {
            let known = game.launchers.iter().any(|l| l.kind == found.entry.kind && l.app_id == found.entry.app_id);
            // Where a launcher knows the game, an entry by hand adds nothing.
            if !known && found.entry.kind != LauncherKind::Manual {
                game.launchers.push(found.entry);
            }
            game.cover = game.cover.take().or(found.cover);
        }
        None => games.push(Game {
            id,
            name: found.name,
            install_dir,
            executable,
            candidates: ranking.candidates,
            launchers: vec![found.entry],
            cover: found.cover,
        }),
    }
}

/// Checks a folder to be added by hand.
pub fn check_manual(path: PathBuf) -> Result<ManualGame> {
    let path = canonicalize(&path).map_err(|_| Error::Refused(format!("{} does not exist", path.display())))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if name.is_empty() || exe::rank(&path, &name, None).candidates.is_empty() {
        return Err(Error::Refused(format!("no Windows game was found in {}", path.display())));
    }
    Ok(ManualGame { name, path })
}

fn cache_file(paths: &Paths) -> PathBuf {
    paths.app_cache().join("library.json")
}

/// The result of the last search, without games whose folder is gone. `None` without a usable cache.
pub fn load_cache(paths: &Paths) -> Option<Library> {
    let text = std::fs::read_to_string(cache_file(paths)).ok()?;
    let mut library: Library =
        serde_json::from_str(&text).inspect_err(|e| tracing::warn!("library cache ignored: {e}")).ok()?;
    library.games.retain(|g| g.install_dir.is_dir());
    Some(library)
}

/// Stores the result of a search.
pub fn save_cache(paths: &Paths, library: &Library) -> Result<()> {
    let file = cache_file(paths);
    let text = serde_json::to_vec(library).map_err(|e| Error::format(&file, e))?;
    fsutil::write_atomic(&file, &text)
}
