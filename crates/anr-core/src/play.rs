//! Starts a game through its launcher, watches the first seconds, and explains a failure from what can be observed.
use crate::compat;
use crate::engine::{Engine, NO_START, OnProgress, Outcome, Progress};
use crate::error::{Error, Result};
use crate::launchers;
use crate::model::{Game, LauncherEntry, LauncherKind};
use crate::optiscaler::{self, AnrInstall, Detected};
use crate::platform::{self, DLL_OVERRIDES};
use crate::process::{self, Process};
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

/// How long to wait and watch.
#[derive(Debug, Clone, Copy)]
pub struct Watch {
    /// For the launcher to start the game. Steam may have to start itself and set up Proton first.
    pub start: Duration,
    /// For the game to keep running before it counts as started.
    pub steady: Duration,
    /// Between two looks at the running processes.
    pub interval: Duration,
}

impl Default for Watch {
    fn default() -> Self {
        Self { start: Duration::from_secs(240), steady: Duration::from_secs(40), interval: Duration::from_millis(500) }
    }
}

/// A command that runs a program of the system. The AppImage's own environment (see `packaging/appimage/AppRun`) is
/// taken out, because the program would load files that are not meant for it.
pub(crate) fn host_command(command: &[impl AsRef<OsStr>]) -> tokio::process::Command {
    let mut child = tokio::process::Command::new(&command[0]);
    child.args(&command[1..]);
    if let Some(data_dirs) = std::env::var_os("ANR_MANAGER_HOST_DATA_DIRS") {
        for name in [
            "GSK_RENDERER",
            "GDK_DISABLE",
            "GIO_MODULE_DIR",
            "GIO_LAUNCH_DESKTOP",
            "GDK_PIXBUF_MODULE_FILE",
            "ANR_MANAGER_HOST_DATA_DIRS",
        ] {
            child.env_remove(name);
        }
        child.env("XDG_DATA_DIRS", data_dirs);
    }
    let null = std::process::Stdio::null;
    child.stdin(null()).stdout(null()).stderr(null());
    platform::detach(&mut child);
    child
}

/// The entry through which a game can be started. Only Steam's way was tested.
pub fn playable(game: &Game) -> Option<&LauncherEntry> {
    game.launchers.iter().find(|e| e.kind == LauncherKind::Steam && game.executable.is_some())
}

/// Whether a process has loaded a file whose path contains `part`. `None` if that cannot be seen.
fn has_loaded(proc: &Path, process: &Process, part: &str) -> Option<bool> {
    Some(platform::loaded_files(proc, process.pid)?.contains(&part.to_lowercase()))
}

impl Engine {
    /// Starts a game and watches it. Fails with the reason if it does not start or ends at once.
    pub async fn play(&self, game: &Game, watch: Watch, progress: OnProgress<'_>) -> Result<Outcome> {
        let result = self.try_play(game, watch, progress).await;
        self.log(&game.name, "Play", &result);
        result
    }

    async fn try_play(&self, game: &Game, watch: Watch, progress: OnProgress<'_>) -> Result<Outcome> {
        let game = &self.refreshed(game);
        let (Some(entry), Some(dir)) = (playable(game), game.exe_dir()) else {
            return Err(Error::Refused("only Steam games can be started from here. Use the game's launcher".into()));
        };
        let command = launchers::steam::play_command(game, &entry.app_id)?;
        self.check_running(&dir)?;
        let install = match optiscaler::detect(&dir)? {
            Detected::Anr(install) => Some(install),
            _ => None,
        };
        if let Some(install) = &install {
            self.check_anr_start(game, install)?;
        }
        progress(Progress::Step("Asking Steam to start the game"));
        tracing::info!(?command, "starting the game");
        let mut child = host_command(&command)
            .spawn()
            .map_err(|e| Error::Refused(format!("Steam could not be started ({e}). Start the game in Steam")))?;

        // The request may live as long as Steam does; its exit code says nothing about the game.
        tokio::spawn(async move {
            if let Err(e) = child.wait().await {
                tracing::warn!("cannot follow the request to Steam: {e}");
            }
        });
        self.watch_start(game, &dir, install.as_ref(), watch, progress).await
    }

    /// Waits for the game to appear and to keep running, without starting anything.
    pub async fn watch_start(
        &self,
        game: &Game,
        dir: &Path,
        install: Option<&AnrInstall>,
        watch: Watch,
        progress: OnProgress<'_>,
    ) -> Result<Outcome> {
        let clock = tokio::time::Instant::now();
        let mut launching = false;
        let first = loop {
            let processes = process::list(&self.paths().proc);
            if let Some(process) = process::game_process(&processes, dir) {
                break process.clone();
            }
            // Steam's helpers name the executable before the game itself runs.
            let helpers = process::running_game(&processes, dir).is_some();
            if launching && !helpers {
                return Err(self.failed(game, install, None));
            }
            launching |= helpers;
            if clock.elapsed() > watch.start {
                return Err(Error::Refused(
                    "Steam did not start the game in time. Look at Steam: it may be updating the game or asking \
                     something"
                        .into(),
                ));
            }
            tokio::time::sleep(watch.interval).await;
        };

        progress(Progress::Step("Watching whether the game keeps running"));
        let clock = tokio::time::Instant::now();
        let (mut loaded, mut visible) = (false, false);
        let mut last = first;
        while clock.elapsed() < watch.steady {
            // A game may replace its first process, for example after a splash screen.
            match process::game_process(&process::list(&self.paths().proc), dir) {
                Some(process) => last = process.clone(),
                None => return Err(self.failed(game, install, Some((clock.elapsed(), loaded)))),
            }
            if let Some(install) = install.filter(|_| !loaded) {
                let now = self.is_loaded(dir, install, &last);
                loaded = now == Some(true);
                visible |= now.is_some();
            }
            tokio::time::sleep(watch.interval).await;
        }
        let Some(install) = install else {
            return Ok(Outcome { summary: "The game runs, without ANR".into(), notes: vec![] });
        };
        if cfg!(windows) && !loaded && !visible {
            let note = "Windows does not show which files the game has loaded, for example because it runs as \
                        administrator. In the game, the Insert key opens OptiScaler's menu if it is loaded";
            return Ok(Outcome { summary: "The game runs".into(), notes: vec![note.into()] });
        }
        if !loaded {
            let reason = "the game runs, but it did not load ANR's OptiScaler. Close the game and reinstall ANR";
            return Err(Error::Refused(reason.into()));
        }
        let provider = install.provider.file_name().unwrap_or_default().to_string_lossy();
        let notes = if has_loaded(&self.paths().proc, &last, &provider) == Some(true) {
            vec!["Choose DLSS as frame generation in the game's settings, if you have not done so yet".into()]
        } else {
            vec![
                "ANR itself is loaded when the game uses DLSS frame generation. Turn it on in the game's settings"
                    .into(),
            ]
        };
        Ok(Outcome { summary: "The game runs with ANR's OptiScaler".into(), notes })
    }

    /// The game with the Proton version that is set now; the user may have changed it since the last search.
    fn refreshed(&self, game: &Game) -> Game {
        let mut game = game.clone();
        for entry in game.launchers.iter_mut().filter(|e| e.kind == LauncherKind::Steam) {
            let found =
                self.adapters().iter().filter(|a| a.kind() == LauncherKind::Steam).flat_map(|a| a.discover().games);
            if let Some(now) = found.map(|g| g.entry).find(|e| e.app_id == entry.app_id) {
                entry.tool = now.tool;
            }
        }
        game
    }

    /// Refuses to start a game that would run without its ANR.
    fn check_anr_start(&self, game: &Game, install: &AnrInstall) -> Result<()> {
        let problems = self.launch_problems(game, install);
        if problems.is_empty() {
            return Ok(());
        }
        Err(Error::Refused(format!("the game would run without ANR: {}. Reinstall ANR first", problems.join("; "))))
    }

    fn is_loaded(&self, dir: &Path, install: &AnrInstall, process: &Process) -> Option<bool> {
        let folder = dir.file_name().unwrap_or_default().to_string_lossy();
        // With the Addon package OptiScaler has the name that the user gave it.
        let name = install.proxy.as_deref().or_else(|| optiscaler::active(dir));
        match name {
            Some(name) => has_loaded(&self.paths().proc, process, &format!("/{folder}/{name}")),
            None => Some(false),
        }
    }

    /// Describes a start that failed. `ran` is how long the game ran and whether it had loaded OptiScaler.
    fn failed(&self, game: &Game, install: Option<&AnrInstall>, ran: Option<(Duration, bool)>) -> Error {
        // If Steam chooses the version, the prefix names the new one only after the start.
        let game = &self.refreshed(game);
        if let (Some(build), Some(_)) = (compat::crashing_proton(game), install) {
            return Error::CrashingProton { build: build.into(), replacement: self.other_proton() };
        }
        let what = match ran {
            None => "The game ended before its window appeared".to_owned(),
            Some((time, _)) => format!("The game ended {} seconds after its start", time.as_secs().max(1)),
        };
        let tool = game.launchers.iter().find_map(|l| l.tool.as_ref()).map_or("unknown", |t| t.name.as_str());
        let why = match (install, ran) {
            (None, _) => "ANR is not installed, so the cause is somewhere else".into(),
            (Some(_), Some((_, true))) => {
                let proton = if DLL_OVERRIDES { ". Another Proton version can help, too" } else { "" };
                format!("It had loaded ANR's OptiScaler, so a conflict with it is likely. {NO_START}{proton}")
            }
            (Some(_), _) => "It had not loaded ANR's OptiScaler yet, so ANR is probably not the cause. Remove ANR and \
                             try again to be sure"
                .into(),
        };
        let tool = if DLL_OVERRIDES { format!("\n\nProton: {tool}") } else { String::new() };
        Error::GameEnded(format!("{what}. {why}.{tool}"))
    }
}
