//! Finds running games and launchers.
use crate::platform;
use std::path::{Path, PathBuf};

/// A running process of any user.
#[derive(Debug, Clone)]
pub struct Process {
    /// Process id.
    pub pid: u32,
    /// Short name.
    pub name: String,
    /// Command line.
    pub args: Vec<String>,
}

/// Lists all processes except this one. `proc` is only used on Linux.
pub fn list(proc: &Path) -> Vec<Process> {
    let mut all = platform::processes(proc);
    all.retain(|p| p.pid != std::process::id());
    all
}

/// Whether a program that is named with its full Windows path is in another folder than `dir`.
fn is_elsewhere(program: &str, dir: &Path) -> bool {
    let parent = Path::new(program).parent().filter(|p| cfg!(windows) && p.is_absolute());
    parent.is_some_and(|p| platform::canonicalize(p).is_ok_and(|p| !platform::same_path(&p, dir)))
}

/// Executable of the folder `dir` that is running, if any. Wine passes Windows or Unix paths on the command line.
pub fn running_game(processes: &[Process], dir: &Path) -> Option<String> {
    let names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_lowercase())
        .filter(|n| n.ends_with(".exe"))
        .collect();
    processes.iter().flat_map(|p| &p.args).filter(|arg| !is_elsewhere(arg, dir)).find_map(|arg| {
        let arg = arg.to_lowercase();
        let base = arg.rsplit(['/', '\\']).next().unwrap_or(&arg);
        names.iter().find(|n| base == **n || base.starts_with(&format!("{n} "))).cloned()
    })
}

/// The process of the game itself, not of the helpers that Steam and Proton start before it.
pub fn game_process<'a>(processes: &'a [Process], dir: &Path) -> Option<&'a Process> {
    processes.iter().find(|p| {
        let own = Process { args: p.args.first().cloned().into_iter().collect(), ..(*p).clone() };
        running_game(&[own], dir).is_some()
    })
}

/// Whether one of the programs is running, by name or as a script given to an interpreter.
pub fn is_running(processes: &[Process], names: &[&str]) -> bool {
    let base = |text: &str| PathBuf::from(text).file_name().map(|n| n.to_string_lossy().to_lowercase());
    processes.iter().any(|p| {
        let shown =
            [Some(p.name.to_lowercase()), p.args.first().and_then(|a| base(a)), p.args.get(1).and_then(|a| base(a))];
        shown.iter().flatten().any(|n| names.contains(&n.as_str()))
    })
}

/// Whether Steam is running a game. It starts every game through its `reaper` with these arguments.
pub fn steam_game_running(processes: &[Process]) -> bool {
    processes.iter().any(|p| {
        p.args.iter().any(|a| a == "SteamLaunch")
            && p.args.iter().any(|a| a.strip_prefix("AppId=").is_some_and(|id| id != "0"))
    })
}
