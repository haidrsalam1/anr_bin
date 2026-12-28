//! Runs ANR's official scripts and checks what they did.
use crate::error::{Error, Result};
use crate::fsutil;
use crate::optiscaler::{self, AnrInstall, Detected, INI, PROXIES};
use crate::overrides;
use crate::package::{Kind, PROVIDER_DIR, PROVIDER_INI, Package};
use crate::platform;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use walkdir::WalkDir;

const TIMEOUT: Duration = Duration::from_secs(300);

/// An official script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    /// `install.sh` or `install.ps1`.
    Install,
    /// `uninstall.sh` or `uninstall.ps1`.
    Uninstall,
}

impl Script {
    fn name(self) -> &'static str {
        platform::script(self == Self::Install)
    }
}

/// Characters in a folder name that the scripts cannot handle. `install.sh` writes the path into JSON without escaping
/// it; `install.ps1` takes brackets for a pattern and removes quotes.
const REFUSED: &[char] = if cfg!(windows) { &['"', '[', ']', '*', '?', '`'] } else { &['"', '\\', '|'] };

/// Refuses folders the scripts cannot handle.
pub fn check_path(dir: &Path) -> Result<()> {
    let text = dir.to_str().ok_or_else(|| Error::Refused("the game's folder name is not valid text".into()))?;
    if !dir.is_absolute() || text.contains(REFUSED) || text.contains(char::is_control) {
        return Err(Error::Refused(format!("ANR's installer cannot handle this folder name: {text}")));
    }
    if !dir.is_dir() {
        return Err(Error::Refused(format!("{text} does not exist")));
    }
    Ok(())
}

/// Runs a script of the package on `dir` and returns what it printed.
pub async fn run(package: &Package, script: Script, dir: &Path, proxy: Option<&str>) -> Result<String> {
    check_path(dir)?;
    if proxy.is_some_and(|p| !PROXIES.contains(&p)) {
        return Err(Error::Refused("unknown DLL name".into()));
    }
    let name = script.name();
    let mut command = platform::script_command(&package.root().join(name));
    command.arg(dir).args(proxy).current_dir(package.root()).stdin(Stdio::null()).kill_on_drop(true);
    tracing::info!(script = name, dir = %dir.display(), proxy, version = package.version, "running official script");
    let failed = |status: String, output: String| Error::Installer { script: name, status, output };
    let result = tokio::time::timeout(TIMEOUT, command.output())
        .await
        .map_err(|_| failed("timeout".into(), "it did not finish within 5 minutes".into()))?
        .map_err(|e| failed("not started".into(), e.to_string()))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    let (out, err) = (text(&result.stdout), text(&result.stderr));
    tracing::info!(script = name, status = %result.status, stdout = out, stderr = err, "official script finished");
    if !result.status.success() {
        let output = [out, err].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
        return Err(failed(result.status.to_string(), output));
    }
    Ok(out)
}

/// DLL (without extension) that the installer says OptiScaler loads as. On Linux it is in the launch option.
pub fn printed_dll(output: &str) -> Option<&'static str> {
    let printed = |dll: &&str| {
        if cfg!(windows) {
            output.contains(&format!("OptiScaler as {dll}.dll"))
        } else {
            output.contains(&overrides::launch_line(dll))
        }
    };
    PROXIES.iter().map(|p| p.trim_end_matches(".dll")).find(printed)
}

/// Compares the folder with the package and returns the installation and its files with their SHA-256.
pub fn verify(package: &Package, dir: &Path, output: &str) -> Result<(AnrInstall, BTreeMap<PathBuf, String>)> {
    let wrong = |reason: String| Error::Verification(reason);
    let Detected::Anr(install) = optiscaler::detect(dir)? else {
        return Err(wrong("ANR was not found after its installer had finished".into()));
    };
    if install.kind != package.kind {
        return Err(wrong(format!("found the {} package instead of {}", install.kind, package.kind)));
    }
    let base = match package.kind {
        Kind::Full => {
            let printed = printed_dll(output)
                .ok_or_else(|| wrong(format!("the installer printed no known launch option: {output}")))?;
            if install.proxy.as_deref() != Some(&format!("{printed}.dll")) {
                return Err(wrong("the installer's record and its launch option differ".into()));
            }
            package.root().join("game")
        }
        Kind::Addon => {
            check_addon_settings(dir)?;
            package.provider()
        }
    };
    let mut files = BTreeMap::new();
    for entry in WalkDir::new(&base) {
        let entry = entry.map_err(|e| Error::Package(e.to_string()))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry.path().strip_prefix(&base).map_err(|e| Error::Package(e.to_string()))?;
        let target = match package.kind {
            Kind::Full if relative == Path::new("dxgi.dll") => dir.join(install.proxy.as_deref().unwrap_or(PROXIES[0])),
            Kind::Full => dir.join(relative),
            Kind::Addon => install.provider.join(relative),
        };
        if !target.is_file() {
            return Err(wrong(format!("{} is missing", target.display())));
        }
        let hash = fsutil::sha256_file(&target)?;
        // The installer keeps the user's copy of ANR's own settings.
        if hash != fsutil::sha256_file(entry.path())? && !target.ends_with(PROVIDER_INI) {
            return Err(wrong(format!("{} differs from the package", target.display())));
        }
        files.insert(target.strip_prefix(dir).unwrap_or(&target).into(), hash);
    }
    if files.is_empty() {
        return Err(wrong("the package has no files".into()));
    }
    Ok((install, files))
}

/// The settings that make OptiScaler use ANR.
pub fn check_addon_settings(dir: &Path) -> Result<()> {
    let file = dir.join(INI);
    let bytes = std::fs::read(&file).map_err(|e| Error::Verification(format!("{}: {e}", file.display())))?;
    let text = String::from_utf8_lossy(&bytes);
    for (key, wanted) in [("FGInput", "nvngxfg"), ("FGNvngxReplacement", PROVIDER_DIR)] {
        let value = optiscaler::ini_value(&text, "FrameGen", key).unwrap_or("");
        if value != wanted {
            return Err(Error::Verification(format!("{INI} has {key}={value} instead of {wanted}")));
        }
    }
    Ok(())
}
