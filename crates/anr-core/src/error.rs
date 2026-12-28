//! The error type shared by every module.
use crate::model::LauncherKind;
use std::path::{Path, PathBuf};

/// Result with the core [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong, worded for the person using the app.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A filesystem operation failed.
    #[error("{action} {path}: {source}")]
    Io {
        /// What was attempted, such as "cannot read".
        action: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The system's reason.
        source: std::io::Error,
    },
    /// A file does not have the format we know.
    #[error("unsupported format in {path}: {reason}")]
    Format {
        /// The file.
        path: PathBuf,
        /// What was unexpected.
        reason: String,
    },
    /// The game is running.
    #[error("the game is running ({0}). Close it and try again; nothing was changed")]
    GameRunning(String),
    /// A launcher that would overwrite our edit is running.
    #[error("{0} is running and would overwrite its settings. Close it and try again; nothing was changed")]
    LauncherRunning(LauncherKind),
    /// The game ended at the start, in a Proton build in which ANR is known to crash.
    #[error(
        "the game ended right after its start. It uses Proton build {build}, in which ANR's OptiScaler is known to \
         crash. Choose another Proton version for this game"
    )]
    CrashingProton {
        /// The build.
        build: String,
        /// An installed version that does not have the problem, by Steam's name for it.
        replacement: Option<String>,
    },
    /// The game ended right after it was started.
    #[error("{0}")]
    GameEnded(String),
    /// The launch configuration cannot be edited safely.
    #[error("cannot change the launch settings automatically: {0}")]
    ConfigUnsupported(String),
    /// The game is not in a state in which the operation is safe.
    #[error("{0}")]
    Refused(String),
    /// A network request failed.
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    /// The server's answer is not usable.
    #[error("release server: {0}")]
    Release(String),
    /// A download does not match its published checksum.
    #[error("checksum mismatch for {file}: expected {expected}, got {actual}. The file was deleted")]
    Checksum {
        /// File name.
        file: String,
        /// Published SHA-256.
        expected: String,
        /// SHA-256 of what was downloaded.
        actual: String,
    },
    /// A package archive is malformed or unsafe.
    #[error("invalid package: {0}")]
    Package(String),
    /// The official script failed.
    #[error("the official ANR {script} failed ({status}): {output}")]
    Installer {
        /// Script name.
        script: &'static str,
        /// Exit status.
        status: String,
        /// Its output.
        output: String,
    },
    /// The result of an operation is not as expected.
    #[error("verification failed: {0}")]
    Verification(String),
    /// An operation failed and so did undoing it.
    #[error("{cause}. Restoring the previous state also failed: {rollback}. Recovery point: {backup}")]
    RollbackFailed {
        /// The first failure.
        cause: String,
        /// Why the rollback failed.
        rollback: String,
        /// Where the saved files are.
        backup: PathBuf,
    },
    /// A recovery point is missing or damaged.
    #[error("recovery point: {0}")]
    Backup(String),
    #[cfg(not(windows))]
    /// The Lutris database cannot be read.
    #[error("Lutris database: {0}")]
    Database(#[from] rusqlite::Error),
}

impl Error {
    /// A [`Error::Format`] for `path`.
    pub fn format(path: &Path, reason: impl ToString) -> Self {
        Self::Format { path: path.into(), reason: reason.to_string() }
    }
}

/// Adds the action and path to an I/O result.
pub trait IoContext<T> {
    /// Wraps the error as [`Error::Io`].
    fn ctx(self, action: &'static str, path: &Path) -> Result<T>;
}

impl<T> IoContext<T> for std::io::Result<T> {
    fn ctx(self, action: &'static str, path: &Path) -> Result<T> {
        self.map_err(|source| Error::Io { action, path: path.into(), source })
    }
}
