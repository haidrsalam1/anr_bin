//! anr_bin: installs and manages Apex Neural Rendering frame generation for PC games.
#![cfg_attr(windows, windows_subsystem = "windows")]
mod app;
#[cfg(not(windows))]
mod cli;
mod dialogs;
mod pages;
mod widgets;

use anr_core::{logging, paths::Paths, settings::Settings};
use relm4::RelmApp;
use std::process::ExitCode;

/// Application id, also the name of the desktop entry and icon.
const APP_ID: &str = "io.github.anr_manager.AnrManager";

/// Measuring needs MangoHud and the sensors of Linux.
#[cfg(windows)]
mod cli {
    use anr_core::{paths::Paths, settings::Settings};

    pub const HELP: &str = "anr_bin: install and manage ANR frame generation. Without arguments the window opens.\n\n  \
                            --version, --help";

    pub fn run(args: &[String], _: &Paths, _: &Settings) -> Option<Result<(), String>> {
        let option = args.first().filter(|a| a.starts_with('-'))?;
        Some(Err(format!("unknown option {option}. See: anr_bin --help")))
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match args.first().map(String::as_str) {
        Some("--version") => {
            println!("anr_bin {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!("{}", cli::HELP);
            return ExitCode::SUCCESS;
        }
        _ => {}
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

    if let Some(result) = cli::run(&args, &paths, &settings) {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }

    // Operations run on worker threads and may block on files.
    let _ = relm4::RELM_THREADS.set(4);
    let app = RelmApp::new(APP_ID).with_args(vec![]);
    relm4::set_global_css(widgets::CSS);
    app.run::<app::App>((paths, settings, problem));
    ExitCode::SUCCESS
}
