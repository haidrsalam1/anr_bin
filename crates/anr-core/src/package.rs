//! ANR packages: safe extraction and validation.
use crate::error::{Error, IoContext, Result};
use crate::fsutil;
use crate::platform;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

const MAX_ENTRIES: usize = 5_000;
const MAX_UNPACKED: u64 = 1 << 30;
/// Folder of ANR FG inside OptiScaler's `custom` folder.
pub const PROVIDER_DIR: &str = "Apex Neural Rendering FG";
/// The provider DLL below [`PROVIDER_DIR`].
pub const PROVIDER_DLL: &str = "dlssg/nvngx_dlssg.dll";
/// ANR's own settings below [`PROVIDER_DIR`]; the installer keeps the user's copy.
pub const PROVIDER_INI: &str = "dlssg/nr_fg.ini";

/// The two package kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// With OptiScaler, for games without it.
    Full,
    /// For games that already use OptiScaler.
    Addon,
}

impl Kind {
    /// Name in file names and manifests.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Addon => "addon",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Full => "Full",
            Self::Addon => "Addon",
        })
    }
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    kind: Kind,
    signing: Signing,
}

#[derive(Deserialize)]
struct Signing {
    files: BTreeMap<String, String>,
}

/// An extracted, validated package. The directory is deleted when this is dropped.
#[derive(Debug)]
pub struct Package {
    dir: tempfile::TempDir,
    /// Kind.
    pub kind: Kind,
    /// Version, such as `V.B20`.
    pub version: String,
    /// SHA-256 of the provider DLL, which identifies the version later.
    pub provider_sha256: String,
}

impl Package {
    /// Extracts `archive` below `temp` and checks that it is the `expected` kind of package.
    pub fn open(archive: &Path, expected: Kind, temp: &Path) -> Result<Self> {
        fsutil::create_dir(temp)?;
        let dir =
            tempfile::Builder::new().prefix("package-").tempdir_in(temp).ctx("cannot create a folder in", temp)?;
        extract(archive, dir.path())?;
        let manifest_file = dir.path().join("nr_fg_package.json");
        let manifest: Manifest = serde_json::from_str(&fsutil::read_text(&manifest_file)?)
            .map_err(|e| Error::Package(format!("unreadable manifest: {e}")))?;
        if manifest.kind != expected {
            return Err(Error::Package(format!("this is the {} package, not {expected}", manifest.kind)));
        }
        for script in [platform::script(true), platform::script(false)] {
            if !dir.path().join(script).is_file() {
                return Err(Error::Package(format!("{script} is missing")));
            }
        }
        for (name, expected) in &manifest.signing.files {
            let path =
                safe_path(name).ok_or_else(|| Error::Package(format!("unsafe path {name:?} in the manifest")))?;
            if !fsutil::sha256_file(&dir.path().join(path))?.eq_ignore_ascii_case(expected) {
                return Err(Error::Package(format!("{name} does not match the manifest")));
            }
        }
        let mut package = Self { dir, kind: manifest.kind, version: manifest.version, provider_sha256: String::new() };
        package.provider_sha256 = fsutil::sha256_file(&package.provider().join(PROVIDER_DLL))?;
        Ok(package)
    }

    /// Where the package was extracted.
    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    /// The ANR FG folder inside the package.
    pub fn provider(&self) -> PathBuf {
        match self.kind {
            Kind::Full => self.root().join("game/OptiScaler/custom").join(PROVIDER_DIR),
            Kind::Addon => self.root().join(PROVIDER_DIR),
        }
    }
}

/// A relative path without any way out of its folder.
fn safe_path(name: &str) -> Option<PathBuf> {
    if name.contains(['\\', '\0', ':']) {
        return None;
    }
    let path = PathBuf::from(name);
    let safe = !name.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)));
    safe.then_some(path)
}

fn extract(archive: &Path, dir: &Path) -> Result<()> {
    let bad = |e: zip::result::ZipError| Error::Package(e.to_string());
    let file = fs::File::open(archive).ctx("cannot open", archive)?;
    let mut zip = zip::ZipArchive::new(file).map_err(bad)?;
    if zip.len() > MAX_ENTRIES {
        return Err(Error::Package("too many files".into()));
    }
    let mut seen = HashSet::new();
    let mut left = MAX_UNPACKED;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(bad)?;
        let name = entry.name().map_err(bad)?.into_owned();
        let path = safe_path(&name).ok_or_else(|| Error::Package(format!("unsafe path {name:?}")))?;
        if entry.is_symlink() {
            return Err(Error::Package(format!("{name:?} is a link")));
        }
        if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
            return Err(Error::Package(format!("{name:?} occurs twice")));
        }
        let target = dir.join(path);
        if entry.is_dir() {
            fsutil::create_dir(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fsutil::create_dir(parent)?;
        }
        let mut out = fs::File::create_new(&target).ctx("cannot create", &target)?;
        // The size in the header may be wrong, so the real size is limited.
        let written = io::copy(&mut io::Read::take(&mut entry, left + 1), &mut out).ctx("cannot extract", &target)?;
        left = left.checked_sub(written).ok_or_else(|| Error::Package("unpacked size is too large".into()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn zip(files: &[(&str, &str)]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        for (name, content) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        file
    }

    fn open(files: &[(&str, &str)], kind: Kind) -> Result<Package> {
        let temp = tempfile::tempdir().unwrap();
        Package::open(zip(files).path(), kind, temp.path())
    }

    #[test]
    fn accepts_a_valid_package_and_refuses_the_wrong_kind() {
        let hash = fsutil::sha256_bytes(b"dll");
        let dll = format!("{PROVIDER_DIR}/{PROVIDER_DLL}");
        let manifest =
            format!(r#"{{"version": "V.B1", "kind": "addon", "signing": {{"files": {{"{dll}": "{hash}"}}}}}}"#);
        let mut files = vec![
            ("nr_fg_package.json", manifest.as_str()),
            (platform::script(true), ""),
            (platform::script(false), ""),
            (&dll, "dll"),
        ];
        assert_eq!(open(&files, Kind::Addon).unwrap().provider_sha256, hash);
        assert!(open(&files, Kind::Full).is_err());
        files[3].1 = "changed";
        assert!(open(&files, Kind::Addon).unwrap_err().to_string().contains("does not match"));
        assert!(open(&files[..1], Kind::Addon).is_err());
    }

    #[test]
    fn refuses_paths_that_leave_the_folder() {
        for name in ["../x", "/etc/x", "a/../../x", "a\\..\\x", "C:x"] {
            let temp = tempfile::tempdir().unwrap();
            assert!(extract(zip(&[(name, "x")]).path(), temp.path()).is_err(), "{name}");
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn refuses_links_and_case_duplicates_and_garbage() {
        let temp = tempfile::tempdir().unwrap();
        assert!(extract(zip(&[("A", "x"), ("a", "y")]).path(), temp.path()).is_err());
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut writer = zip::ZipWriter::new(file.reopen().unwrap());
        writer.add_symlink("link", "/etc", SimpleFileOptions::default()).unwrap();
        writer.finish().unwrap();
        assert!(extract(file.path(), temp.path()).is_err());
        let garbage = tempfile::NamedTempFile::new().unwrap();
        fs::write(garbage.path(), "no zip").unwrap();
        assert!(extract(garbage.path(), temp.path()).is_err());
    }
}
