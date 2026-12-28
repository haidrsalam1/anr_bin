//! Discovery, installation and recovery logic of anr_bin. Contains no user interface.
pub mod backup;
pub mod compat;
pub mod discovery;
pub mod engine;
pub mod error;
pub mod exe;
pub mod fsutil;
pub mod gpu;
pub mod installer;
pub mod launchers;
pub mod logging;
pub mod model;
pub mod optiscaler;
pub mod overrides;
pub mod package;
pub mod paths;
pub mod process;
pub mod releases;
pub mod settings;
pub mod state;
pub mod vdf;
pub mod yaml_edit;

pub use error::{Error, Result};

/// Whether the process has root privileges, which the app never needs.
pub fn is_root() -> bool {
    std::fs::metadata("/proc/self").is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) == 0)
}
