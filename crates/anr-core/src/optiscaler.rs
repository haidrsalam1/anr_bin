//! Detects ANR and OptiScaler in a game's executable folder.
use crate::error::{Error, Result};
use crate::fsutil;
use crate::package::{Kind, PROVIDER_DIR, PROVIDER_DLL};
use std::path::{Path, PathBuf};

/// Names under which the Full installer can load OptiScaler.
pub const PROXIES: [&str; 3] = ["dxgi.dll", "winmm.dll", "version.dll"];
/// Other names OptiScaler documents.
const OTHER_NAMES: [&str; 7] =
    ["dbghelp.dll", "d3d12.dll", "wininet.dll", "winhttp.dll", "nvngx.dll", "optiscaler.asi", "dinput8.dll"];
/// OptiScaler's settings.
pub const INI: &str = "OptiScaler.ini";
/// Record the Full installer leaves.
pub const RECORD: &str = "nr_fg_install.json";

/// An ANR installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnrInstall {
    /// Which package it came from.
    pub kind: Kind,
    /// Name OptiScaler loads as (Full only).
    pub proxy: Option<String>,
    /// Whether the proxy replaced a file of the user, which removal puts back.
    pub had_proxy: bool,
    /// ANR's folder.
    pub provider: PathBuf,
    /// SHA-256 of the provider DLL; `None` if it is missing.
    pub provider_sha256: Option<String>,
}

/// What is in the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detected {
    /// Neither ANR nor OptiScaler.
    Nothing,
    /// ANR.
    Anr(AnrInstall),
    /// An OptiScaler that ANR's Addon can extend, with the name it loads as.
    OptiScaler(String),
    /// Something that must not be touched automatically, and why.
    Unclear(String),
}

/// Value of `key` in `[section]` of an INI text.
pub fn ini_value<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut inside = false;
    text.lines().map(str::trim).find_map(|line| {
        if let Some(name) = line.strip_prefix('[') {
            inside = name.trim_end().trim_end_matches(']').eq_ignore_ascii_case(section);
            return None;
        }
        let (name, value) = line.split_once('=')?;
        (inside && name.trim().eq_ignore_ascii_case(key)).then(|| value.trim())
    })
}

/// Whether the DLL is OptiScaler, whatever its name.
pub fn is_optiscaler(dll: &Path) -> Result<bool> {
    // Other tools mention the project's name once; its own settings file name appears only in OptiScaler.
    Ok(dll.is_file() && fsutil::contains_text(dll, &["optiscaler.ini", "optidllpath"])?.iter().all(|f| *f))
}

/// Folder that holds `custom/` for the Addon, following the installer's rule. Refuses a custom `OptiDllPath`.
pub fn addon_base(dir: &Path) -> Result<PathBuf> {
    let text = String::from_utf8_lossy(&std::fs::read(dir.join(INI)).unwrap_or_default()).into_owned();
    match ini_value(&text, "Libraries", "OptiDllPath").unwrap_or("") {
        value if value.is_empty() || value.eq_ignore_ascii_case("auto") => {}
        value => {
            return Err(Error::Refused(format!(
                "OptiScaler uses its own OptiDllPath ({value}); this is not supported"
            )));
        }
    }
    let sub = dir.join("OptiScaler");
    Ok(if sub.is_dir() { sub } else { dir.into() })
}

fn install(kind: Kind, record: &Path, provider: PathBuf) -> Result<AnrInstall> {
    let text = fsutil::read_text(record)?;
    let field = |name: &str| {
        let doc: Option<serde_json::Value> = serde_json::from_str(&text).ok();
        doc.and_then(|d| d.get(name).cloned())
    };
    let proxy = (kind == Kind::Full)
        .then(|| field("proxy").and_then(|p| p.as_str().map(str::to_owned)).unwrap_or_else(|| PROXIES[0].into()));
    if let Some(proxy) = proxy.as_deref().filter(|p| !PROXIES.contains(p)) {
        return Err(Error::format(record, format!("unknown DLL name {proxy:?}")));
    }
    let had_proxy = proxy.as_ref().is_some_and(|p| field("originals").is_some_and(|o| o.get(p).is_some()));
    let dll = provider.join(PROVIDER_DLL);
    let provider_sha256 = if dll.is_file() { Some(fsutil::sha256_file(&dll)?) } else { None };
    Ok(AnrInstall { kind, proxy, had_proxy, provider, provider_sha256 })
}

/// Inspects `dir`.
pub fn detect(dir: &Path) -> Result<Detected> {
    let folder = dir.join("OptiScaler");
    if folder.is_symlink() {
        return Ok(Detected::Unclear("the OptiScaler folder is a link to another place".into()));
    }
    if folder.join(RECORD).exists() {
        let provider = folder.join("custom").join(PROVIDER_DIR);
        return Ok(Detected::Anr(install(Kind::Full, &folder.join(RECORD), provider)?));
    }
    for base in [&folder, dir] {
        for name in [PROVIDER_DIR, "nrfg"] {
            let provider = base.join("custom").join(name);
            if provider.join(RECORD).exists() {
                return Ok(Detected::Anr(install(Kind::Addon, &provider.join(RECORD), provider)?));
            }
        }
    }
    // Windows ignores case, the official scripts do not: they would miss or duplicate such files.
    let names: Vec<String> = std::fs::read_dir(dir)
        .map_err(|source| Error::Io { action: "cannot read", path: dir.into(), source })?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    for wanted in PROXIES.iter().chain([&INI, &"OptiScaler"]) {
        if let Some(name) = names.iter().find(|n| n.eq_ignore_ascii_case(wanted) && n != wanted) {
            return Ok(Detected::Unclear(format!("{name} is spelled differently from {wanted}")));
        }
    }
    let mut loaded = vec![];
    for name in names.iter().filter(|n| PROXIES.iter().chain(&OTHER_NAMES).any(|p| n.eq_ignore_ascii_case(p))) {
        if is_optiscaler(&dir.join(name))? {
            loaded.push(name.clone());
        }
    }
    let ini = dir.join(INI);
    Ok(match (loaded.as_slice(), ini.is_file()) {
        ([], false) if !folder.exists() && !names.iter().any(|n| n.eq_ignore_ascii_case("OptiScaler.dll")) => {
            Detected::Nothing
        }
        ([], _) => Detected::Unclear("there are OptiScaler files, but OptiScaler is not active".into()),
        ([name], true) => {
            let text = String::from_utf8_lossy(&std::fs::read(&ini).unwrap_or_default()).into_owned();
            if ini_value(&text, "FrameGen", "FGNvngxReplacement").is_none() {
                Detected::Unclear("this OptiScaler is too old for ANR's Addon (no FGNvngxReplacement setting)".into())
            } else if let Err(e) = addon_base(dir) {
                Detected::Unclear(e.to_string())
            } else {
                Detected::OptiScaler(name.clone())
            }
        }
        ([_], false) => Detected::Unclear("OptiScaler has no settings file yet; start the game once".into()),
        _ => Detected::Unclear(format!("OptiScaler is present several times: {}", loaded.join(", "))),
    })
}

/// Name under which OptiScaler is loaded from `dir`.
pub fn active(dir: &Path) -> Option<&'static str> {
    PROXIES.into_iter().find(|p| is_optiscaler(&dir.join(p)).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const DLL: &str = "MZ OptiScaler.ini OptiDllPath";
    const CONFIG: &str = "; note\n[FrameGen]\nFGNvngxReplacement=auto\n[Libraries]\nOptiDllPath=auto\n";

    fn detect_in(files: &[(&str, &str)]) -> Detected {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        detect(dir.path()).unwrap()
    }

    #[test]
    fn distinguishes_the_cases() {
        assert_eq!(detect_in(&[("game.exe", ""), ("dxgi.dll", "ReShade")]), Detected::Nothing);
        assert_eq!(detect_in(&[("winmm.dll", DLL), (INI, CONFIG)]), Detected::OptiScaler("winmm.dll".into()));
        let wide: String = DLL.chars().flat_map(|c| [c, '\0']).collect();
        assert_eq!(detect_in(&[("dxgi.dll", &wide), (INI, CONFIG)]), Detected::OptiScaler("dxgi.dll".into()));
    }

    #[test]
    fn unclear_cases_are_not_guessed() {
        let old = CONFIG.replace("FGNvngxReplacement", "Other");
        let custom = CONFIG.replace("OptiDllPath=auto", "OptiDllPath=D:\\x");
        let cases: [&[(&str, &str)]; 8] = [
            &[(INI, CONFIG)],
            &[("OptiScaler/x", "")],
            &[("OptiScaler.dll", DLL), (INI, CONFIG)],
            &[("dxgi.dll", DLL)],
            &[("dxgi.dll", DLL), ("winmm.dll", DLL), (INI, CONFIG)],
            &[("dxgi.dll", DLL), (INI, &old)],
            &[("dxgi.dll", DLL), (INI, &custom)],
            &[("DXGI.dll", "x")],
        ];
        for files in cases {
            assert!(matches!(detect_in(files), Detected::Unclear(_)), "{files:?}");
        }
    }

    #[test]
    fn recognises_both_anr_installations() {
        let record = r#"{"originals": {"dxgi.dll": "ab"}, "proxy": "dxgi.dll"}"#;
        let Detected::Anr(full) = detect_in(&[("OptiScaler/nr_fg_install.json", record)]) else { panic!() };
        assert_eq!((full.kind, full.proxy.as_deref(), full.had_proxy), (Kind::Full, Some("dxgi.dll"), true));
        assert_eq!(full.provider_sha256, None);
        let provider = format!("custom/{PROVIDER_DIR}/{RECORD}");
        let Detected::Anr(addon) = detect_in(&[(&provider, "{}"), (INI, CONFIG)]) else { panic!() };
        assert_eq!((addon.kind, addon.proxy), (Kind::Addon, None));
    }
}
