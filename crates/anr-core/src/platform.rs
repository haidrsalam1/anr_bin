//! Everything that differs between Linux and Windows.
use crate::process::Process;
use std::path::{Path, PathBuf};

/// Whether a launch setting has to tell the game to load a DLL from its own folder. Wine and Proton need one; Windows
/// always looks there first.
pub const DLL_OVERRIDES: bool = cfg!(not(windows));

/// Name of an official script.
pub const fn script(install: bool) -> &'static str {
    match (cfg!(windows), install) {
        (true, true) => "install.ps1",
        (true, false) => "uninstall.ps1",
        (false, true) => "install.sh",
        (false, false) => "uninstall.sh",
    }
}

/// The path without links. On Windows without the `\\?\` prefix, which many programs do not understand.
pub fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    dunce::canonicalize(path)
}

/// Whether two paths name the same place. Windows ignores the case of letters.
pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b || (cfg!(windows) && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
}

#[cfg(not(windows))]
mod system {
    use super::*;
    use std::fs::{Metadata, Permissions};
    use std::io::Result;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    pub use std::os::unix::fs::symlink;

    /// Whether the process has root privileges, which the app never needs.
    pub fn is_root() -> bool {
        std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
    }

    /// Permission bits.
    pub fn mode(meta: &Metadata) -> u32 {
        meta.permissions().mode() & 0o7777
    }

    /// Sets permission bits.
    pub fn set_mode(path: &Path, mode: u32) -> Result<()> {
        std::fs::set_permissions(path, Permissions::from_mode(mode))
    }

    /// Runs an official script.
    pub fn script_command(script: &Path) -> tokio::process::Command {
        let mut command = tokio::process::Command::new("sh");
        command.arg(script).env_clear().env("PATH", "/usr/local/bin:/usr/bin:/bin").env("LC_ALL", "C");
        command
    }

    /// Puts a program in a group of its own, so that it is not closed together with this app.
    pub fn detach(command: &mut tokio::process::Command) {
        command.process_group(0);
    }

    /// All processes, from `/proc`.
    pub fn processes(proc: &Path) -> Vec<Process> {
        let entries = std::fs::read_dir(proc).into_iter().flatten().flatten();
        entries
            .filter_map(|entry| {
                let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
                // A process that ends meanwhile is not running.
                let args = std::fs::read(entry.path().join("cmdline")).ok()?;
                let name = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
                let args = args.split(|b| *b == 0).filter(|a| !a.is_empty());
                let args = args.map(|a| String::from_utf8_lossy(a).into()).collect();
                Some(Process { pid, name: name.trim().into(), args })
            })
            .collect()
    }

    /// Paths of the files that a process has loaded, one per line, in lower case with `/`. `None` if it cannot be read.
    pub fn loaded_files(proc: &Path, pid: u32) -> Option<String> {
        let maps = std::fs::read(proc.join(format!("{pid}/maps"))).ok()?;
        Some(String::from_utf8_lossy(&maps).to_lowercase())
    }

    /// Runtime files of Visual C++ that OptiScaler needs and that are missing. Wine brings its own.
    pub fn missing_runtime() -> Vec<&'static str> {
        vec![]
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use crate::gpu::Gpu;
    use std::fs::Metadata;
    use std::io::Result;
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// Always `false`: Windows asks before a program gets more rights.
    pub fn is_root() -> bool {
        false
    }

    /// Unix permission bits that say the same as the read-only attribute.
    pub fn mode(meta: &Metadata) -> u32 {
        match (meta.is_dir(), meta.permissions().readonly()) {
            (true, _) => 0o755,
            (false, true) => 0o444,
            (false, false) => 0o644,
        }
    }

    /// Sets the read-only attribute of a file from Unix permission bits. For folders it has no such meaning.
    pub fn set_mode(path: &Path, mode: u32) -> Result<()> {
        let mut permissions = std::fs::metadata(path)?.permissions();
        let readonly = mode & 0o200 == 0;
        if path.is_dir() || permissions.readonly() == readonly {
            return Ok(());
        }
        permissions.set_readonly(readonly);
        std::fs::set_permissions(path, permissions)
    }

    /// Creates a link. Windows needs to know what it points to.
    pub fn symlink(target: &Path, link: &Path) -> Result<()> {
        if link.parent().is_some_and(|p| p.join(target).is_dir()) {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }

    fn system_dir() -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32")
    }

    fn powershell() -> std::process::Command {
        let mut command = std::process::Command::new(system_dir().join("WindowsPowerShell\\v1.0\\powershell.exe"));
        // Set by a newer PowerShell, it makes this one load modules that do not fit.
        command.env_remove("PSModulePath").args(["-NoLogo", "-NoProfile", "-NonInteractive"]);
        command
    }

    /// Runs an official script, as `install.cmd` in the package does.
    pub fn script_command(script: &Path) -> tokio::process::Command {
        let mut command = tokio::process::Command::from(powershell());
        command.args(["-ExecutionPolicy", "Bypass", "-File"]).arg(script).creation_flags(CREATE_NO_WINDOW);
        command
    }

    /// Without a console window. A Windows program is not closed together with the one that started it.
    pub fn detach(command: &mut tokio::process::Command) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    /// All processes, with the path of the program as the only argument.
    pub fn processes(_: &Path) -> Vec<Process> {
        let mut system = System::new();
        let kind = ProcessRefreshKind::nothing().with_exe(UpdateKind::Always);
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        let process = |(pid, p): (&sysinfo::Pid, &sysinfo::Process)| {
            let name = p.name().to_string_lossy().into_owned();
            // The path of a protected program is not readable, its name is.
            let program = p.exe().map_or_else(|| name.clone(), |e| e.to_string_lossy().into_owned());
            Process { pid: pid.as_u32(), name, args: vec![program] }
        };
        system.processes().iter().map(process).collect()
    }

    /// Paths of the files that a process has loaded, one per line, in lower case with `/`. `None` if it cannot be read,
    /// for example because the game runs as administrator or protects itself.
    pub fn loaded_files(_: &Path, pid: u32) -> Option<String> {
        use std::os::windows::process::CommandExt;
        let script = format!("(Get-Process -Id {pid} -ErrorAction Stop).Modules | ForEach-Object {{ $_.FileName }}");
        let output = powershell().args(["-Command", &script]).creation_flags(CREATE_NO_WINDOW).output().ok()?;
        let text = String::from_utf8_lossy(&output.stdout).to_lowercase().replace('\\', "/");
        (output.status.success() && !text.trim().is_empty()).then_some(text)
    }

    /// Runtime files of Visual C++ that OptiScaler needs and that are missing, as the official script checks them.
    pub fn missing_runtime() -> Vec<&'static str> {
        let files = ["msvcp140.dll", "msvcp140_atomic_wait.dll", "vcruntime140.dll", "vcruntime140_1.dll"];
        files.into_iter().filter(|f| !system_dir().join(f).is_file()).collect()
    }

    /// Steam's folder according to the registry.
    pub fn steam_dirs() -> Vec<PathBuf> {
        let places = [
            (HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath"),
            (HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\Valve\\Steam", "InstallPath"),
            (HKEY_LOCAL_MACHINE, "SOFTWARE\\Valve\\Steam", "InstallPath"),
        ];
        let read = |(root, key, value)| RegKey::predef(root).open_subkey(key).ok()?.get_value::<String, _>(value).ok();
        places.into_iter().filter_map(read).map(PathBuf::from).collect()
    }

    /// The graphics cards that have a driver, from the registry.
    pub fn gpus() -> Vec<Gpu> {
        // The class of display adapters.
        let class = "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";
        let Ok(class) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(class) else { return vec![] };
        let names: Vec<String> = class.enum_keys().flatten().collect();
        let card = |name: &String| {
            let key = class.open_subkey(name).ok()?;
            let text = |value: &str| key.get_value::<String, _>(value).ok();
            let id = text("MatchingDeviceId").unwrap_or_default();
            Gpu::from_windows(&id, &text("DriverDesc")?, &text("DriverVersion").unwrap_or_default())
        };
        let mut gpus: Vec<Gpu> = vec![];
        for gpu in names.iter().filter_map(card) {
            if !gpus.contains(&gpu) {
                gpus.push(gpu);
            }
        }
        gpus
    }
}

pub use system::*;
