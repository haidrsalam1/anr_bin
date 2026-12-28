//! Finds the executable that renders a game.
//!
//! Launchers often name a small starter. ANR has to sit beside the program that creates the swapchain, so all
//! executables are ranked. If two folders are equally plausible, nothing is selected and the user chooses.
use crate::platform::canonicalize;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const MAX_DEPTH: usize = 7;
const NOT_GAMES: [&str; 26] = [
    "unins",
    "setup",
    "install",
    "crash",
    "redist",
    "vcredist",
    "vc_red",
    "dotnet",
    "dxsetup",
    "directx",
    "report",
    "launcher",
    "updater",
    "easyanticheat",
    "eac",
    "beservice",
    "battleye",
    "cefprocess",
    "cefsharp",
    "webhelper",
    "subprocess",
    "bgmod",
    "config",
    "benchmark",
    "server",
    "tool",
];
const SKIPPED_DIRS: [&str; 9] = [
    "_commonredist",
    "redist",
    "redistributables",
    "__installer",
    "easyanticheat",
    "battleye",
    "extras",
    "directx",
    "optiscaler",
];

/// The result of ranking.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Ranking {
    /// The executable, if one is clearly the best.
    pub selected: Option<PathBuf>,
    /// All plausible executables, best first.
    pub candidates: Vec<PathBuf>,
}

/// Ranks the executables in `dir`. `hint` is what the launcher starts.
pub fn rank(dir: &Path, name: &str, hint: Option<&Path>) -> Ranking {
    let hint = hint.and_then(|h| canonicalize(h).ok());
    let mut scored: Vec<(i64, PathBuf)> = WalkDir::new(dir)
        .max_depth(MAX_DEPTH)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            let lower = e.file_name().to_string_lossy().to_lowercase();
            e.depth() == 0 || !e.file_type().is_dir() || !SKIPPED_DIRS.contains(&lower.as_str())
        })
        // Unreadable subfolders cannot hold a usable executable.
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) && e.path().is_file())
        .map(|e| (score(dir, e.path(), name, hint.as_deref()), e.into_path()))
        .collect();
    if let Some(hint) = &hint
        && hint.is_file()
        && !scored.iter().any(|(_, p)| canonicalize(p).is_ok_and(|p| p == *hint))
    {
        scored.push((score(dir, hint, name, Some(hint)), hint.clone()));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let selected = scored.first().filter(|(best, path)| {
        let rival = scored.iter().find(|(_, other)| other.parent() != path.parent());
        *best > 0 && rival.is_none_or(|(score, _)| best - score >= 20)
    });
    Ranking {
        selected: selected.map(|(_, p)| p.clone()),
        candidates: scored.iter().filter(|(s, _)| *s > 0).map(|(_, p)| p.clone()).collect(),
    }
}

fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn score(root: &Path, path: &Path, name: &str, hint: Option<&Path>) -> i64 {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    let is_hint = hint.is_some() && canonicalize(path).ok().as_deref() == hint;
    let mut score = 10;
    // The Unreal Engine names the real game like this; the .exe in the root only starts it.
    if stem.ends_with("-win64-shipping") || stem.ends_with("-wingdk-shipping") {
        score += 500;
    }
    if is_hint {
        score += 200;
    } else if NOT_GAMES.iter().any(|word| stem.contains(word)) {
        return -100;
    }
    let (stem, name) = (letters(&stem), letters(name));
    let folder = letters(&root.file_name().unwrap_or_default().to_string_lossy());
    if !stem.is_empty() && [&name, &folder].iter().any(|n| **n == stem) {
        score += 60;
    } else if stem.len() > 2 && [&name, &folder].iter().any(|n| n.contains(&stem) || stem.contains(n.as_str())) {
        score += 40;
    }
    let size = path.metadata().map_or(0, |m| m.len());
    score += match size >> 20 {
        0 => 0,
        1..5 => 10,
        5..30 => 25,
        _ => 45,
    };
    let depth = path.strip_prefix(root).map_or(0, |p| p.components().count()) as i64;
    let parent = path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().to_lowercase();
    if matches!(parent.as_str(), "win64" | "x64" | "bin64" | "bin" | "binaries") {
        score += 10;
    }
    score - depth
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn game(files: &[(&str, u64)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, size) in files {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::File::create(path).unwrap().set_len(*size).unwrap();
        }
        dir
    }

    fn pick(files: &[(&str, u64)], name: &str, hint: Option<&str>) -> Option<String> {
        let dir = game(files);
        let hint = hint.map(|h| dir.path().join(h));
        let selected = rank(dir.path(), name, hint.as_deref()).selected?;
        Some(selected.strip_prefix(dir.path()).unwrap().to_string_lossy().replace('\\', "/"))
    }

    #[test]
    fn prefers_the_unreal_shipping_executable_over_the_starter() {
        let files = [("Sim.exe", 200_000), ("Sim/Binaries/Win64/Sim-Win64-Shipping.exe", 90 << 20)];
        for hint in [None, Some("Sim.exe")] {
            assert_eq!(pick(&files, "Sim", hint).as_deref(), Some("Sim/Binaries/Win64/Sim-Win64-Shipping.exe"));
        }
    }

    #[test]
    fn ignores_helpers() {
        let files = [
            ("unins000.exe", 3 << 20),
            ("CrashReport.exe", 100 << 20),
            ("Game.exe", 2 << 20),
            ("_CommonRedist/vc.exe", 20 << 20),
        ];
        assert_eq!(pick(&files, "Something", None).as_deref(), Some("Game.exe"));
    }

    #[test]
    fn leaves_ambiguous_games_to_the_user() {
        let files = [("a/one.exe", 40 << 20), ("b/two.exe", 40 << 20)];
        assert_eq!(pick(&files, "Third", None), None);
        assert_eq!(pick(&files, "Third", Some("b/two.exe")).as_deref(), Some("b/two.exe"));
        assert_eq!(rank(game(&files).path(), "Third", None).candidates.len(), 2);
    }

    #[test]
    fn no_executable() {
        assert_eq!(rank(game(&[("game.x86_64", 10)]).path(), "G", None), Ranking::default());
    }
}
