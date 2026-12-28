//! anr_bin: installs and manages Apex Neural Rendering frame generation for PC games.
mod app;
mod dialogs;
mod pages;
mod widgets;

use anr_core::{logging, paths::Paths, settings::Settings};
use relm4::RelmApp;
use std::process::ExitCode;

/// Application id, also the name of the desktop entry and icon.
const APP_ID: &str = "io.github.anr_manager.AnrManager";

fn main() -> ExitCode {
    if std::env::args().any(|a| a == "--version") {
        println!("anr_bin {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if anr_core::is_root() {
        eprintln!("anr_bin must not run as root. Start it as the user who owns the games.");
        return ExitCode::FAILURE;
    }
    let Some(paths) = Paths::from_env() else {
        eprintln!("The home directory is not known (HOME is not set).");
        return ExitCode::FAILURE;
    };
    // Damaged settings are shown in the window and are not overwritten until the user changes something.
    let (settings, problem) = match Settings::load(&paths) {
        Ok(settings) => (settings, None),
        Err(e) => (Settings::default(), Some(e.to_string())),
    };
    let log = logging::init(&paths, settings.log_level);
    if let Err(e) = &log {
        eprintln!("No log file: {e}");
    }
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "started");

    // Operations run on worker threads and may block on files.
    let _ = relm4::RELM_THREADS.set(4);
    let app = RelmApp::new(APP_ID).with_args(vec![]);
    relm4::set_global_css(widgets::CSS);
    app.run::<app::App>((paths, settings, problem));
    ExitCode::SUCCESS
}
