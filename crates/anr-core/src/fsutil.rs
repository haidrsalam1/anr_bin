//! Filesystem helpers: atomic writes, hashing and logged removal.
use crate::error::{Error, IoContext, Result};
use crate::platform;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Lower-case hexadecimal form of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 of a byte string.
pub fn sha256_bytes(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// SHA-256 of a file.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).ctx("cannot open", path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let n = file.read(&mut buffer).ctx("cannot read", path)?;
        if n == 0 {
            return Ok(hex(&hasher.finalize()));
        }
        hasher.update(&buffer[..n]);
    }
}

/// Reads a UTF-8 file.
pub fn read_text(path: &Path) -> Result<String> {
    fs::read_to_string(path).ctx("cannot read", path)
}

/// Creates a directory and its parents.
pub fn create_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).ctx("cannot create", path)
}

/// Replaces `path` in one step. Follows a symbolic link to its target and keeps the permissions.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let target: PathBuf = platform::canonicalize(path).unwrap_or_else(|_| path.into());
    let dir = target.parent().ok_or_else(|| Error::format(path, "has no parent directory"))?;
    create_dir(dir)?;
    let mut temp =
        tempfile::Builder::new().prefix(".anr-").tempfile_in(dir).ctx("cannot create a temporary file in", dir)?;
    temp.write_all(data).ctx("cannot write", &target)?;
    if let Ok(meta) = fs::metadata(&target) {
        temp.as_file().set_permissions(meta.permissions()).ctx("cannot set permissions of", &target)?;
    }
    temp.as_file().sync_all().ctx("cannot write", &target)?;
    temp.persist(&target).map_err(|e| e.error).ctx("cannot replace", &target)?;
    tracing::info!(target: "fs", path = %target.display(), bytes = data.len(), "wrote file");
    Ok(())
}

/// Whether anything, including a broken link, is at `path`.
pub fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Removes one file or link and logs it. A missing file is fine.
pub fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {
            tracing::info!(target: "fs", path = %path.display(), "removed file");
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).ctx("cannot remove", path),
    }
}

/// The entry of `dir` whose name equals `name` ignoring case, as Windows would find it.
pub fn find_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.exists() {
        return Some(exact);
    }
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
}

/// Resolves a relative Windows path below `base`, ignoring case. `None` if missing or it leaves `base`.
pub fn resolve_windows(base: &Path, relative: &str) -> Option<PathBuf> {
    let mut path = base.to_path_buf();
    for part in relative.split(['\\', '/']).filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            return None;
        }
        path = find_ci(&path, part)?;
    }
    Some(path)
}

/// Whether the file contains `needle`, as ASCII or UTF-16, ignoring case. `needle` must be lower case.
pub fn contains_text(path: &Path, needles: &[&str]) -> Result<Vec<bool>> {
    let mut file = fs::File::open(path).ctx("cannot open", path)?;
    let longest = needles.iter().map(|n| n.len()).max().unwrap_or(0);
    let mut found = vec![false; needles.len()];
    let mut window: Vec<u8> = Vec::new();
    let mut chunk = vec![0; 1 << 20];
    loop {
        let n = file.read(&mut chunk).ctx("cannot read", path)?;
        if n == 0 || found.iter().all(|f| *f) {
            return Ok(found);
        }
        // Without its zero bytes, UTF-16 text of ASCII characters reads as ASCII.
        window.extend(chunk[..n].iter().filter(|b| **b != 0).map(u8::to_ascii_lowercase));
        for (hit, needle) in found.iter_mut().zip(needles) {
            *hit = *hit || find_bytes(&window, needle.as_bytes());
        }
        let keep = window.len().min(longest.saturating_sub(1));
        window.drain(..window.len() - keep);
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    let Some(first) = needle.first() else { return true };
    let mut from = 0;
    while let Some(at) = haystack[from..].iter().position(|b| b == first) {
        let start = from + at;
        if haystack[start..].starts_with(needle) {
            return true;
        }
        from = start + 1;
    }
    false
}
