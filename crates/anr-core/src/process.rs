//! Finds running games and launchers in `/proc`.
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

/// Lists all processes except this one.
pub fn list(proc: &Path) -> Vec<Process> {
    let entries = std::fs::read_dir(proc).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            // A process that ends meanwhile is not running.
            let args = std::fs::read(entry.path().join("cmdline")).ok()?;
            let name = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
            let args = args.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into());
            (pid != std::process::id()).then(|| Process { pid, name: name.trim().into(), args: args.collect() })
        })
        .collect()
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
    processes.iter().flat_map(|p| &p.args).find_map(|arg| {
        let arg = arg.to_lowercase();
        let base = arg.rsplit(['/', '\\']).next().unwrap_or(&arg);
        names.iter().find(|n| base == **n || base.starts_with(&format!("{n} "))).cloned()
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
