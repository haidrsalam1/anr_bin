//! Log files, one per day, kept for two weeks.
use crate::error::{Error, Result};
use crate::fsutil;
use crate::paths::Paths;
use crate::settings::LogLevel;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

/// Starts logging to the app's log directory. Keep the guard until the app ends.
pub fn init(paths: &Paths, level: LogLevel) -> Result<WorkerGuard> {
    let dir = paths.logs();
    fsutil::create_dir(&dir)?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("anr-manager")
        .filename_suffix("log")
        .max_log_files(14)
        .build(&dir)
        .map_err(|e| Error::format(&dir, e))?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let level = match level {
        LogLevel::Warn => "warn",
        LogLevel::Info => "warn,anr_core=info,anr_bin=info,fs=info",
        LogLevel::Debug => "info,anr_core=debug,anr_bin=debug,fs=debug",
    };
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(level))
        .with_ansi(false)
        .with_writer(writer)
        .try_init()
        .map_err(|e| Error::format(&dir, e))?;
    Ok(guard)
}
