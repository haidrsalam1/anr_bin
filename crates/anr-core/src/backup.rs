//! Recovery points: read-only copies of everything ANR's scripts may change.
use crate::error::{Error, IoContext, Result};
use crate::fsutil;
use crate::model::LauncherKind;
use crate::package::PROVIDER_DIR;
use crate::platform::{self, symlink};
use crate::state::InstallRecord;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;
use walkdir::WalkDir;

/// Everything the official scripts write or delete, relative to the executable's folder.
const SCOPE: [&str; 9] = [
    "dxgi.dll",
    "winmm.dll",
    "version.dll",
    "OptiScaler.ini",
    "OptiScaler.ini.nrfg",
    "OptiScaler.log",
    "OptiScaler",
    "custom/Apex Neural Rendering FG",
    "custom/nrfg",
];

/// Something that existed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Node {
    Directory { mode: u32 },
    File { mode: u32, sha256: String, stored: String },
    Link { target: PathBuf },
}

/// Whether a launcher loaded ANR's DLL when the recovery point was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchState {
    /// Launcher.
    pub kind: LauncherKind,
    /// The launcher's id of the game.
    pub app_id: String,
    /// DLL without extension.
    pub dll: String,
    /// Whether it was loaded native first.
    pub active: bool,
}

/// What a recovery point is for.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Details {
    /// Why it was made, such as "Before install".
    pub reason: String,
    /// Game name.
    pub game: String,
    /// Folder of the executable.
    pub dir: PathBuf,
    /// ANR version at that time, if installed and known.
    pub version: Option<String>,
    /// The app's record at that time.
    pub record: Option<InstallRecord>,
    /// Launch settings.
    pub launch: Vec<LaunchState>,
}

/// A recovery point.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Backup {
    /// Identifier.
    pub id: Uuid,
    /// When it was made.
    pub created: chrono::DateTime<chrono::Utc>,
    /// Purpose.
    pub details: Details,
    nodes: Vec<(PathBuf, Node)>,
}

/// Which files that were not there before may be deleted when restoring.
#[derive(Clone, Copy)]
pub enum Extras<'a> {
    /// All: undoing an operation that just failed, so nothing else can have made them.
    All,
    /// Only ANR's own: files of this record, ANR's folder and logs.
    OnlyAnr(Option<&'a InstallRecord>),
}

/// Stores recovery points below one directory.
#[derive(Debug, Clone)]
pub struct Backups {
    root: PathBuf,
}

fn chmod(path: &Path, mode: u32) -> Result<()> {
    platform::set_mode(path, mode).ctx("cannot set permissions of", path)
}

/// Existing entries in the scope, parents first, with paths relative to `dir`.
fn entries(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = vec![];
    for name in SCOPE {
        let path = dir.join(name);
        if !fsutil::exists(&path) {
            continue;
        }
        if let Some(parent) = Path::new(name).parent().filter(|p| !p.as_os_str().is_empty())
            && !found.contains(&parent.to_path_buf())
        {
            found.push(parent.into());
        }
        for entry in WalkDir::new(&path).follow_links(false).follow_root_links(false) {
            let entry = entry.map_err(|e| Error::Backup(e.to_string()))?;
            let relative = entry.path().strip_prefix(dir).map_err(|e| Error::Backup(e.to_string()))?;
            found.push(relative.into());
        }
    }
    // `custom` matters even if it holds nothing of ours: it must survive.
    let custom = PathBuf::from("custom");
    if dir.join(&custom).is_dir() && !found.contains(&custom) {
        found.push(custom);
    }
    Ok(found)
}

impl Backups {
    /// Uses `root` as storage.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Folder of a recovery point.
    pub fn path(&self, id: Uuid) -> PathBuf {
        self.root.join(id.to_string())
    }

    /// Saves the current state of the folder. The recovery point appears only once it is complete.
    pub fn create(&self, details: Details) -> Result<Backup> {
        fsutil::create_dir(&self.root)?;
        chmod(&self.root, 0o700)?;
        let id = Uuid::new_v4();
        let temp = tempfile::Builder::new()
            .prefix(".incomplete-")
            .tempdir_in(&self.root)
            .ctx("cannot create a folder in", &self.root)?;
        let dir = details.dir.clone();
        let mut nodes = vec![];
        for (index, relative) in entries(&dir)?.into_iter().enumerate() {
            let path = dir.join(&relative);
            let meta = path.symlink_metadata().ctx("cannot read", &path)?;
            let mode = platform::mode(&meta);
            let node = if meta.is_symlink() {
                Node::Link { target: fs::read_link(&path).ctx("cannot read", &path)? }
            } else if meta.is_dir() {
                Node::Directory { mode }
            } else if meta.is_file() {
                let stored = format!("{index:05}");
                let copy = temp.path().join(&stored);
                let sha256 = fsutil::sha256_file(&path)?;
                fs::copy(&path, &copy).ctx("cannot back up", &path)?;
                if fsutil::sha256_file(&copy)? != sha256 {
                    return Err(Error::Backup(format!("the copy of {} differs from it", path.display())));
                }
                chmod(&copy, 0o400)?;
                Node::File { mode, sha256, stored }
            } else {
                return Err(Error::Backup(format!("{} is not a regular file", path.display())));
            };
            nodes.push((relative, node));
        }
        let backup = Backup { id, created: chrono::Utc::now(), details, nodes };
        let manifest = temp.path().join("backup.json");
        let text = serde_json::to_vec_pretty(&backup).map_err(|e| Error::Backup(e.to_string()))?;
        fsutil::write_atomic(&manifest, &text)?;
        chmod(&manifest, 0o400)?;
        let target = self.path(id);
        fs::rename(temp.path(), &target).ctx("cannot store", &target)?;
        // Moved away; there is nothing left to delete.
        let _ = temp.keep();
        tracing::info!(id = %id, dir = %dir.display(), files = backup.nodes.len(), "created recovery point");
        Ok(backup)
    }

    /// Loads one recovery point.
    pub fn load(&self, id: Uuid) -> Result<Backup> {
        let file = self.path(id).join("backup.json");
        serde_json::from_str(&fsutil::read_text(&file)?).map_err(|e| Error::format(&file, e))
    }

    /// Recovery points of a folder, newest first. Damaged ones are logged and left out.
    pub fn list(&self, dir: &Path) -> Vec<Backup> {
        let mut found: Vec<Backup> = fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Uuid::parse_str(e.file_name().to_str()?).ok())
            .filter_map(|id| self.load(id).inspect_err(|e| tracing::warn!("{e}")).ok())
            .filter(|b| b.details.dir == dir)
            .collect();
        found.sort_by_key(|b| std::cmp::Reverse(b.created));
        found
    }

    /// Checks the stored files, then puts the folder back. Returns files that were kept because they are not ANR's.
    pub fn restore(&self, backup: &Backup, extras: Extras<'_>) -> Result<Vec<PathBuf>> {
        let dir = &backup.details.dir;
        if !dir.is_dir() {
            return Err(Error::Backup(format!("{} does not exist", dir.display())));
        }
        let store = self.path(backup.id);
        for (path, node) in &backup.nodes {
            if !path.components().all(|c| matches!(c, Component::Normal(_))) {
                return Err(Error::Backup(format!("invalid path {}", path.display())));
            }
            if let Node::File { sha256, stored, .. } = node
                && fsutil::sha256_file(&store.join(stored))? != *sha256
            {
                return Err(Error::Backup(format!("the saved copy of {} is damaged", path.display())));
            }
        }
        let kept = self.remove_extras(backup, extras)?;
        for (relative, node) in &backup.nodes {
            restore_node(&dir.join(relative), node, &store)?;
        }
        // Permissions of directories last, as they may forbid writing.
        for (relative, node) in backup.nodes.iter().rev() {
            if let Node::Directory { mode } = node {
                chmod(&dir.join(relative), *mode)?;
            }
        }
        tracing::info!(id = %backup.id, dir = %dir.display(), "restored recovery point");
        Ok(kept)
    }

    fn remove_extras(&self, backup: &Backup, extras: Extras<'_>) -> Result<Vec<PathBuf>> {
        let dir = &backup.details.dir;
        let mut kept = vec![];
        for relative in entries(dir)?.into_iter().rev() {
            let path = dir.join(&relative);
            let is_dir = path.is_dir() && !path.is_symlink();
            match backup.nodes.iter().find(|(p, _)| *p == relative) {
                // Same type: will be overwritten.
                Some((_, node)) if matches!(node, Node::Directory { .. }) == is_dir => continue,
                Some(_) if !is_dir => fsutil::remove_file(&path)?,
                _ if is_dir => match fs::remove_dir(&path) {
                    Ok(()) => tracing::info!(target: "fs", path = %path.display(), "removed directory"),
                    // It holds files that are kept.
                    Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
                    Err(e) => return Err(e).ctx("cannot remove", &path),
                },
                _ if is_anr(&relative, extras) => fsutil::remove_file(&path)?,
                _ => kept.push(relative),
            }
        }
        Ok(kept)
    }
}

fn is_anr(relative: &Path, extras: Extras<'_>) -> bool {
    let Extras::OnlyAnr(record) = extras else { return true };
    let mut parts = relative.components().map(|c| c.as_os_str());
    record.is_some_and(|r| r.files.contains_key(relative))
        || parts.any(|p| p == PROVIDER_DIR || p == "nr_fg_backup" || p == "nr_fg_install.json" || p == "OptiScaler.log")
}

fn restore_node(path: &Path, node: &Node, store: &Path) -> Result<()> {
    match node {
        Node::Directory { .. } => {
            fsutil::create_dir(path)?;
            // Writable until its content is restored.
            chmod(path, 0o700)
        }
        Node::Link { target } => {
            if fs::read_link(path).ok().as_ref() == Some(target) {
                return Ok(());
            }
            fsutil::remove_file(path)?;
            symlink(target, path).ctx("cannot create the link", path)
        }
        Node::File { mode, sha256, stored } => {
            if path.is_symlink() {
                fsutil::remove_file(path)?;
            }
            if !path.is_file() || fsutil::sha256_file(path)? != *sha256 {
                let parent = path.parent().unwrap_or(path);
                let mut temp = tempfile::NamedTempFile::new_in(parent).ctx("cannot create a file in", parent)?;
                let source = store.join(stored);
                let mut file = fs::File::open(&source).ctx("cannot open", &source)?;
                std::io::copy(&mut file, &mut temp).ctx("cannot restore", path)?;
                if cfg!(windows) && path.is_file() {
                    // Windows does not replace a read-only file.
                    chmod(path, 0o600)?;
                }
                temp.persist(path).map_err(|e| e.error).ctx("cannot restore", path)?;
                tracing::info!(target: "fs", path = %path.display(), "restored file");
            }
            chmod(path, *mode)
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Setup {
        _root: tempfile::TempDir,
        dir: PathBuf,
        backups: Backups,
    }

    fn setup() -> Setup {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("game");
        fs::create_dir_all(dir.join("OptiScaler/sub")).unwrap();
        fs::write(dir.join("dxgi.dll"), "original").unwrap();
        chmod(&dir.join("dxgi.dll"), 0o640).unwrap();
        fs::write(dir.join("OptiScaler/sub/a"), "a").unwrap();
        symlink("sub/a", dir.join("OptiScaler/link")).unwrap();
        fs::write(dir.join("game.exe"), "exe").unwrap();
        let backups = Backups::new(root.path().join("backups"));
        Setup { _root: root, dir, backups }
    }

    fn details(dir: &Path) -> Details {
        Details {
            reason: "Test".into(),
            game: "G".into(),
            dir: dir.into(),
            version: None,
            record: None,
            launch: vec![],
        }
    }

    #[test]
    fn restores_content_permissions_links_and_removes_extras() {
        let s = setup();
        let backup = s.backups.create(details(&s.dir)).unwrap();
        fs::remove_dir_all(s.dir.join("OptiScaler")).unwrap();
        fs::write(s.dir.join("OptiScaler"), "now a file").unwrap();
        fs::write(s.dir.join("dxgi.dll"), "changed").unwrap();
        fs::write(s.dir.join("winmm.dll"), "new").unwrap();
        fs::create_dir_all(s.dir.join("custom").join(PROVIDER_DIR)).unwrap();
        fs::write(s.dir.join("game.exe"), "patched by the user").unwrap();
        assert!(s.backups.restore(&backup, Extras::All).unwrap().is_empty());
        assert_eq!(fs::read(s.dir.join("dxgi.dll")).unwrap(), b"original");
        assert_eq!(s.dir.join("dxgi.dll").metadata().unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(fs::read_link(s.dir.join("OptiScaler/link")).unwrap(), Path::new("sub/a"));
        assert!(!s.dir.join("winmm.dll").exists() && !s.dir.join("custom").exists());
        assert_eq!(fs::read(s.dir.join("game.exe")).unwrap(), b"patched by the user", "outside the scope");
    }

    #[test]
    fn keeps_unrelated_files_when_asked_to() {
        let s = setup();
        let backup = s.backups.create(details(&s.dir)).unwrap();
        fs::write(s.dir.join("version.dll"), "a mod").unwrap();
        fs::write(s.dir.join("OptiScaler.log"), "log").unwrap();
        let kept = s.backups.restore(&backup, Extras::OnlyAnr(None)).unwrap();
        assert_eq!(kept, [PathBuf::from("version.dll")]);
        assert!(!s.dir.join("OptiScaler.log").exists());
    }

    #[test]
    fn damaged_copies_are_detected_before_anything_changes() {
        let s = setup();
        let backup = s.backups.create(details(&s.dir)).unwrap();
        let stored = s.backups.path(backup.id).join("00000");
        assert!(fs::write(&stored, "x").is_err() || unsafe_root(), "copies are read-only");
        fs::remove_file(&stored).unwrap();
        fs::write(&stored, "x").unwrap();
        fs::write(s.dir.join("dxgi.dll"), "changed").unwrap();
        assert!(s.backups.restore(&backup, Extras::All).is_err());
        assert_eq!(fs::read(s.dir.join("dxgi.dll")).unwrap(), b"changed");
    }

    /// Root ignores file permissions.
    fn unsafe_root() -> bool {
        fs::read("/proc/self/uid_map").is_ok() && fs::write("/proc/self/oom_score_adj", "-1").is_ok()
    }

    #[test]
    fn every_recovery_point_is_kept() {
        let s = setup();
        let first = s.backups.create(details(&s.dir)).unwrap();
        fs::write(s.dir.join("dxgi.dll"), "second").unwrap();
        let second = s.backups.create(details(&s.dir)).unwrap();
        let ids: Vec<_> = s.backups.list(&s.dir).iter().map(|b| b.id).collect();
        assert_eq!(ids, [second.id, first.id]);
        s.backups.restore(&first, Extras::All).unwrap();
        assert_eq!(fs::read(s.dir.join("dxgi.dll")).unwrap(), b"original");
    }
}
