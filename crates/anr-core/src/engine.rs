//! Installs, updates, removes and restores ANR as transactions.
//!
//! Each operation makes a recovery point and writes a journal before its first change. A failure undoes everything; a
//! journal that is still there at the next start belongs to an operation that was cut off, and is undone then.
use crate::backup::{Backup, Backups, Details, Extras, LaunchState};
use crate::compat;
use crate::error::{Error, IoContext, Result};
use crate::fsutil;
use crate::gpu::{self, Support};
use crate::installer::{self, Script};
use crate::launchers::{self, ConfigChange, LauncherAdapter};
use crate::model::{Game, LauncherEntry, LauncherKind};
use crate::optiscaler::{self, AnrInstall, Detected};
use crate::overrides;
use crate::package::{Kind, Package};
use crate::paths::Paths;
use crate::platform::{self, DLL_OVERRIDES};
use crate::play;
use crate::process;
use crate::releases::{self, DownloadProgress, Release, ReleaseClient};
use crate::settings::Settings;
use crate::state::{self, InstallRecord, State};
use serde::{Deserialize, Serialize};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Who changes the launch settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaunchSetup {
    /// The app; the launchers must be closed.
    #[default]
    Automatic,
    /// The user, with the instructions in the result.
    ByHand,
}

/// Choices for an installation.
#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    /// Launch settings.
    pub launch: LaunchSetup,
    /// Name OptiScaler loads as, one of [`optiscaler::PROXIES`]. `None` leaves the choice to the official installer.
    pub proxy: Option<String>,
}

/// Progress of an operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// A step begins.
    Step(&'static str),
    /// The package is being fetched.
    Download(String, DownloadProgress),
}

/// Receives progress; called from worker threads.
pub type OnProgress<'a> = &'a (dyn Fn(Progress) + Send + Sync);

/// A successful operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// One sentence.
    pub summary: String,
    /// What the user still has to do or should know.
    pub notes: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    game: String,
    operation: String,
    backup: Uuid,
    changes: Vec<(LauncherEntry, ConfigChange)>,
}

/// What to do about a game that OptiScaler does not work in.
pub const NO_START: &str = "If the game no longer starts, reinstall ANR with another name under \"Load as\", such as \
                            version.dll, or remove it";

/// Without it, a game starts without OptiScaler and ANR.
const VC_REDIST: &str = "the Microsoft Visual C++ 2015-2022 Redistributable (x64). Install it from \
                         https://aka.ms/vs/17/release/vc_redist.x64.exe";

/// Performs all operations.
pub struct Engine {
    paths: Paths,
    settings: Settings,
    client: ReleaseClient,
    adapters: Vec<Box<dyn LauncherAdapter>>,
    backups: Backups,
}

struct Checked {
    dir: PathBuf,
    detected: Detected,
    /// What is left of an installation by this app, if another program deleted a part of it.
    remains: Option<InstallRecord>,
}

fn by_hand(entry: &LauncherEntry, dll: &str, add: bool) -> String {
    let place = match entry.kind {
        LauncherKind::Steam => "In Steam: Properties > Launch Options",
        LauncherKind::Lutris => "In Lutris: Configure > Runner options > DLL overrides",
        LauncherKind::Heroic => "In Heroic: Settings > Advanced > Environment variables",
        LauncherKind::Bottles => "In Bottles: the program's launch options > environment variables",
        LauncherKind::Manual => "In your launcher",
    };
    let line = match entry.kind {
        LauncherKind::Steam if add => overrides::launch_line(dll),
        // The rest of the line may hold the user's own options.
        LauncherKind::Steam => overrides::launch_prefix(dll),
        LauncherKind::Lutris => format!("{dll} = {}", overrides::MODE),
        _ => overrides::launch_prefix(dll).replace('"', ""),
    };
    if add { format!("{place}, set: {line}") } else { format!("{place}, remove: {line}") }
}

fn dll_of(install: &AnrInstall) -> Option<&str> {
    install.proxy.as_deref().map(|p| p.trim_end_matches(".dll"))
}

impl Engine {
    /// An engine for these settings.
    pub fn new(paths: Paths, settings: Settings, client: ReleaseClient) -> Self {
        let adapters = launchers::adapters(&paths, &settings);
        let backups = Backups::new(settings.backups(&paths));
        Self { paths, settings, client, adapters, backups }
    }

    /// The launcher adapters.
    pub fn adapters(&self) -> &[Box<dyn LauncherAdapter>] {
        &self.adapters
    }

    pub(crate) fn paths(&self) -> &Paths {
        &self.paths
    }

    /// Published releases.
    pub async fn releases(&self, refresh: bool) -> Result<Vec<Release>> {
        self.client.releases(&self.paths.app_cache().join("releases.json"), refresh).await
    }

    /// Newest release of the chosen channel.
    pub async fn latest(&self, refresh: bool) -> Result<Release> {
        let list = self.releases(refresh).await?;
        releases::latest(&list, self.settings.channel)
            .cloned()
            .ok_or_else(|| Error::Release("there is no complete ANR FG release".into()))
    }

    /// Recovery points of a game, newest first.
    pub fn recovery_points(&self, game: &Game) -> Vec<Backup> {
        game.exe_dir().map(|d| self.backups.list(&d)).unwrap_or_default()
    }

    // Checks

    fn lock(&self) -> Result<File> {
        fsutil::create_dir(&self.paths.app_data())?;
        let path = self.paths.app_data().join("lock");
        let file = File::options().create(true).truncate(false).write(true).open(&path).ctx("cannot create", &path)?;
        // A program that is being started holds a copy of every open file for a moment, and with it a lock that was
        // just given up. So one failed attempt does not mean that another operation runs.
        for _ in 0..20 {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(25)),
                Err(TryLockError::Error(e)) => return Err(e).ctx("cannot lock", &path),
            }
        }
        Err(Error::Refused("another anr_bin operation is in progress".into()))
    }

    fn check_game(&self, game: &Game) -> Result<Checked> {
        let dir =
            game.exe_dir().ok_or_else(|| Error::Refused("choose the executable that runs this game first".into()))?;
        installer::check_path(&dir)?;
        // The scripts delete below this folder, so it must never be a general place.
        if self.paths.home.starts_with(&dir) {
            return Err(Error::Refused(format!("{} is not a game folder", dir.display())));
        }
        if !game.executable.as_ref().is_some_and(|e| e.is_file()) {
            return Err(Error::Refused("the game's executable no longer exists. Search for games again".into()));
        }
        self.check_running(&dir)?;
        let detected = optiscaler::detect(&dir)?;
        let remains = self.remains(&dir, &detected)?;
        Ok(Checked { dir, detected, remains })
    }

    /// The record of an installation by this app that is not whole any more: ANR is not found, but its OptiScaler is
    /// still there, unchanged. Needs the recovery point from before ANR, because files of the user may have been lost.
    fn remains(&self, dir: &Path, detected: &Detected) -> Result<Option<InstallRecord>> {
        if !matches!(detected, Detected::Unclear(_) | Detected::OptiScaler(_)) {
            return Ok(None);
        }
        let state = State::load(&self.paths)?;
        let Some(record) = state.installs.get(dir).filter(|r| r.kind == Kind::Full) else { return Ok(None) };
        let Some(name) = optiscaler::active(dir) else { return Ok(None) };
        let ours = match record.files.get(Path::new(name)) {
            Some(hash) => fsutil::sha256_file(&dir.join(name))? == *hash,
            None => false,
        };
        let original = record.original.is_some_and(|id| self.backups.load(id).is_ok());
        Ok((ours && original).then(|| record.clone()))
    }

    /// Whether [`Engine::install`] can repair what another program left of ANR.
    pub fn damaged(&self, dir: &Path) -> bool {
        let remains = optiscaler::detect(dir).and_then(|detected| self.remains(dir, &detected));
        remains.inspect_err(|e| tracing::warn!("{e}")).is_ok_and(|r| r.is_some())
    }

    pub(crate) fn check_running(&self, dir: &Path) -> Result<()> {
        match process::running_game(&process::list(&self.paths.proc), dir) {
            Some(name) => Err(Error::GameRunning(name)),
            None => Ok(()),
        }
    }

    /// The adapter that changes a launcher's settings. `None` where the game needs no launch setting.
    fn adapter(&self, kind: LauncherKind) -> Option<&dyn LauncherAdapter> {
        self.adapters.iter().find(|a| DLL_OVERRIDES && a.kind() == kind).map(|a| &**a)
    }

    /// Fails while a launcher runs whose settings have to change. A launcher that is already set up may stay open.
    fn launchers_ready(&self, changes: &[(LauncherEntry, ConfigChange)]) -> Result<()> {
        let processes = process::list(&self.paths.proc);
        for (entry, _) in changes {
            if let Some(adapter) = self.adapter(entry.kind)
                && process::is_running(&processes, adapter.process_names())
            {
                return Err(Error::LauncherRunning(entry.kind));
            }
        }
        Ok(())
    }

    /// Asks Steam to close and waits until it has. `game` tells which copy of Steam is meant.
    pub async fn close_steam(&self, game: &Game, progress: OnProgress<'_>) -> Result<()> {
        let names = self.adapter(LauncherKind::Steam).map(|a| a.process_names()).unwrap_or_default();
        let running = |list: &[process::Process]| process::is_running(list, names);
        let processes = process::list(&self.paths.proc);
        if !running(&processes) {
            return Ok(());
        }
        if process::steam_game_running(&processes) {
            return Err(Error::Refused("a Steam game is running. Close it first; Steam was left open".into()));
        }
        progress(Progress::Step("Closing Steam"));
        let command = launchers::steam::quit_command(game);
        tracing::info!(?command, "closing Steam");
        // It only passes the request on to the running Steam. Its exit code says nothing about the result.
        let mut child = play::host_command(command)
            .spawn()
            .map_err(|e| Error::Refused(format!("Steam could not be asked to close ({e}). Close it yourself")))?;
        for _ in 0..60 {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            if let Err(e) = child.try_wait() {
                tracing::warn!("cannot follow the request to Steam: {e}");
            }
            if !running(&process::list(&self.paths.proc)) {
                return Ok(());
            }
        }
        Err(Error::LauncherRunning(LauncherKind::Steam))
    }

    /// Changes that make every launcher load `dll`, or stop doing so. Launchers without an adapter are left out.
    fn plan(&self, entries: &[&LauncherEntry], dll: &str, add: bool) -> Result<Vec<(LauncherEntry, ConfigChange)>> {
        let mut changes = vec![];
        for entry in entries {
            if let Some(adapter) = self.adapter(entry.kind)
                && let Some(change) = launchers::plan(adapter, entry, dll, add)?
            {
                changes.push(((*entry).clone(), change));
            }
        }
        Ok(changes)
    }

    fn launch_states(&self, game: &Game, dlls: &[&str]) -> Vec<LaunchState> {
        let mut states = vec![];
        for entry in &game.launchers {
            let Some(adapter) = self.adapter(entry.kind) else { continue };
            for dll in dlls {
                // Settings we cannot read are not changed either.
                let Ok(mode) = launchers::override_mode(adapter, entry, dll) else { continue };
                states.push(LaunchState {
                    kind: entry.kind,
                    app_id: entry.app_id.clone(),
                    dll: (*dll).into(),
                    active: mode.is_some_and(|m| overrides::is_native_first(&m)),
                });
            }
        }
        states
    }

    // Transactions

    fn journal_file(&self, backup: Uuid) -> PathBuf {
        self.paths.app_data().join("transactions").join(format!("{backup}.json"))
    }

    fn write_journal(&self, journal: &Journal) -> Result<()> {
        let file = self.journal_file(journal.backup);
        let text = serde_json::to_vec(journal).map_err(|e| Error::format(&file, e))?;
        fsutil::write_atomic(&file, &text)
    }

    fn begin(&self, game: &Game, checked: &Checked, operation: &str) -> Result<(Backup, Journal)> {
        let state = State::load(&self.paths)?;
        let hash = match &checked.detected {
            Detected::Anr(anr) => anr.provider_sha256.as_deref(),
            _ => None,
        };
        let installed = matches!(checked.detected, Detected::Anr(_));
        let recorded = installed || checked.remains.is_some();
        let dlls = optiscaler::PROXIES.map(|p| p.trim_end_matches(".dll"));
        let backup = self.backups.create(Details {
            reason: format!("Before {}", operation.to_lowercase()),
            game: game.name.clone(),
            dir: checked.dir.clone(),
            version: state.version(&checked.dir, hash).filter(|_| installed).map(Into::into),
            record: state.installs.get(&checked.dir).filter(|_| recorded).cloned(),
            launch: self.launch_states(game, &dlls),
        })?;
        let journal =
            Journal { game: game.name.clone(), operation: operation.into(), backup: backup.id, changes: vec![] };
        self.write_journal(&journal)?;
        Ok((backup, journal))
    }

    /// Plans and commits one launcher after the other.
    fn configure(
        &self,
        journal: &mut Journal,
        entries: &[&LauncherEntry],
        dll: &str,
        add: bool,
    ) -> Result<Vec<LauncherEntry>> {
        let mut changed = vec![];
        for entry in entries {
            let changes = self.plan(&[*entry], dll, add)?;
            self.launchers_ready(&changes)?;
            for (entry, change) in changes {
                journal.changes.push((entry.clone(), change.clone()));
                self.write_journal(journal)?;
                launchers::commit(&change)?;
                changed.push(entry);
            }
        }
        Ok(changed)
    }

    /// Puts only our setting back, in a file that another program has changed since.
    fn reset_launch(&self, entry: &LauncherEntry, backup: &Backup) -> Result<()> {
        let Some(adapter) = self.adapter(entry.kind) else { return Ok(()) };
        let states = backup.details.launch.iter().filter(|s| s.kind == entry.kind && s.app_id == entry.app_id);
        for state in states {
            if let Some(change) = launchers::plan(adapter, entry, &state.dll, state.active)? {
                launchers::commit(&change)?;
            }
        }
        Ok(())
    }

    /// Undoes an operation completely.
    fn roll_back(&self, journal: &Journal) -> Result<()> {
        let backup = self.backups.load(journal.backup)?;
        let mut problems = vec![];
        for (entry, change) in journal.changes.iter().rev() {
            let result = launchers::revert(change)
                .and_then(|reverted| if reverted { Ok(()) } else { self.reset_launch(entry, &backup) });
            problems.extend(result.err().map(|e| e.to_string()));
        }
        self.backups.restore(&backup, Extras::All)?;
        let mut state = State::load(&self.paths)?;
        match &backup.details.record {
            Some(record) => state.installs.insert(backup.details.dir.clone(), record.clone()),
            None => state.installs.remove(&backup.details.dir),
        };
        state.save(&self.paths)?;
        if !problems.is_empty() {
            return Err(Error::Verification(problems.join("; ")));
        }
        fsutil::remove_file(&self.journal_file(journal.backup))
    }

    /// Ends a transaction: removes the journal, or undoes everything after a failure.
    fn finish<T>(&self, journal: &Journal, result: Result<T>) -> Result<T> {
        match result {
            Ok(value) => {
                fsutil::remove_file(&self.journal_file(journal.backup))?;
                Ok(value)
            }
            Err(cause) => {
                tracing::error!(%cause, "rolling back");
                match self.roll_back(journal) {
                    Ok(()) => Err(cause),
                    Err(rollback) => Err(Error::RollbackFailed {
                        cause: cause.to_string(),
                        rollback: rollback.to_string(),
                        backup: self.backups.path(journal.backup),
                    }),
                }
            }
        }
    }

    pub(crate) fn log(&self, game: &str, operation: &str, result: &Result<Outcome>) {
        let entry = result.as_ref().map(|o| o.summary.as_str());
        if let Err(e) = state::record(&self.paths, game, operation, entry) {
            tracing::error!("the activity log cannot be written: {e}");
        }
    }

    /// Undoes operations that were cut off, for example by a power failure. Returns a line for each.
    pub fn recover(&self) -> Result<Vec<String>> {
        let _lock = self.lock()?;
        let dir = self.paths.app_data().join("transactions");
        let mut messages = vec![];
        for file in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if file.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let journal: Journal =
                serde_json::from_str(&fsutil::read_text(&file)?).map_err(|e| Error::format(&file, e))?;
            let backup = self.backups.load(journal.backup)?;
            let result = self.check_running(&backup.details.dir).and_then(|()| self.roll_back(&journal));
            let result = result.map(|()| Outcome {
                summary: format!("{} of ANR was interrupted and has been undone", journal.operation),
                notes: vec![],
            });
            self.log(&journal.game, "Recovery", &result);
            messages.push(match result {
                Ok(outcome) => format!("{}: {}", journal.game, outcome.summary),
                Err(e) => format!("{}: an interrupted operation could not be undone: {e}", journal.game),
            });
        }
        Ok(messages)
    }

    // Packages

    async fn package(&self, release: &Release, kind: Kind, progress: OnProgress<'_>) -> Result<Package> {
        let name = release.package(kind).map(|a| a.name.clone()).unwrap_or_default();
        let report = |p| progress(Progress::Download(name.clone(), p));
        let archive = self.client.download(release, kind, &self.settings.downloads(&self.paths), &report).await?;
        let package = self.open(&archive, kind)?;
        let mut state = State::load(&self.paths)?;
        state.versions.insert(package.provider_sha256.clone(), package.version.clone());
        state.packages.insert(name, fsutil::sha256_file(&archive)?);
        state.save(&self.paths)?;
        Ok(package)
    }

    /// Downloads and verifies a package without installing it.
    pub async fn fetch(&self, release: &Release, kind: Kind, progress: OnProgress<'_>) -> Result<()> {
        let _lock = self.lock()?;
        self.package(release, kind, progress).await.map(drop)
    }

    fn open(&self, archive: &Path, kind: Kind) -> Result<Package> {
        Package::open(archive, kind, &self.paths.app_cache().join("extracted"))
    }

    /// A package with the uninstaller: the installed version if possible, else the newest. Works offline with a
    /// package that was verified before.
    async fn removal_package(&self, kind: Kind, version: Option<&str>, progress: OnProgress<'_>) -> Result<Package> {
        let state = State::load(&self.paths)?;
        let mut stored: Vec<_> = state
            .packages
            .iter()
            .filter(|(name, _)| name.ends_with(&format!("-{}.zip", kind.as_str())))
            .map(|(name, hash)| (self.settings.downloads(&self.paths).join(name), hash))
            .filter(|(file, hash)| file.is_file() && fsutil::sha256_file(file).is_ok_and(|h| h == **hash))
            .collect();
        stored.sort_by_key(|(file, _)| {
            let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            (version.is_some_and(|v| name.contains(&format!("-{v}-"))), name)
        });
        if let Some((file, _)) = stored.last() {
            return self.open(file, kind);
        }
        let list = self.releases(false).await?;
        let same = list.iter().find(|r| Some(r.version()) == version && r.package(kind).is_some());
        let release = same
            .or_else(|| releases::latest(&list, self.settings.channel))
            .ok_or_else(|| Error::Release("there is no complete ANR FG release".into()))?;
        self.package(release, kind, progress).await
    }

    // Install and update

    /// Installs `release`, or updates an existing installation to it.
    pub async fn install(
        &self,
        game: &Game,
        release: &Release,
        options: &InstallOptions,
        progress: OnProgress<'_>,
    ) -> Result<Outcome> {
        let update = game.exe_dir().is_some_and(|d| matches!(optiscaler::detect(&d), Ok(Detected::Anr(_))));
        let operation = if update { "Update" } else { "Install" };
        let result = self.try_install(game, release, options, progress, operation).await;
        self.log(&game.name, operation, &result);
        result
    }

    async fn try_install(
        &self,
        game: &Game,
        release: &Release,
        options: &InstallOptions,
        progress: OnProgress<'_>,
        operation: &str,
    ) -> Result<Outcome> {
        let _lock = self.lock()?;
        progress(Progress::Step("Checking the game"));
        let checked = self.check_game(game)?;
        let cards = gpu::detect(&self.paths);
        if cards.first().is_some_and(|g| g.support == Support::NotListed) {
            return Err(Error::Refused(format!("ANR does not support this graphics card ({})", cards[0].model)));
        }
        let (kind, old) = match &checked.detected {
            _ if checked.remains.is_some() => (Kind::Full, None),
            Detected::Nothing => (Kind::Full, None),
            Detected::OptiScaler(_) => (Kind::Addon, None),
            Detected::Anr(install) => (install.kind, Some(install.clone())),
            Detected::Unclear(reason) => return Err(Error::Refused(format!("not safe to install: {reason}"))),
        };
        if let Some(dir) = compat::anr_elsewhere(game).filter(|_| old.is_none()) {
            return Err(Error::Refused(format!("ANR is already installed in {}", dir.display())));
        }
        // A repair keeps the name that was in use, because the game is known to start with it.
        let used = checked.remains.as_ref().and_then(|_| optiscaler::active(&checked.dir));
        let proxy = options.proxy.as_deref().or(used).filter(|_| kind == Kind::Full);
        let old_proxy = old.as_ref().and_then(|o| o.proxy.as_deref());
        // An update keeps the name that is in use, unless another one is asked for.
        let switch = proxy.is_some() && old_proxy.is_some() && proxy != old_proxy;
        if kind == Kind::Full && (old.is_none() || switch) && (used.is_none() || proxy != used) {
            check_proxy_free(&checked.dir, proxy)?;
        }
        let automatic = options.launch == LaunchSetup::Automatic && kind == Kind::Full;
        let entries: Vec<_> = game.launchers.iter().filter(|e| e.kind != LauncherKind::Manual).collect();
        let wanted = proxy.or(old_proxy).unwrap_or("dxgi.dll").trim_end_matches(".dll");
        let ready = || -> Result<()> {
            if !automatic {
                return Ok(());
            }
            // Finds settings we cannot change before anything is changed.
            self.launchers_ready(&self.plan(&entries, wanted, true)?)?;
            if let (true, Some(old)) = (switch, &old) {
                let ours = self.ours(game, &checked.dir, old)?;
                self.launchers_ready(&self.plan(&ours, dll_of(old).unwrap_or_default(), false)?)?;
            }
            Ok(())
        };
        ready()?;
        let package = self.package(release, kind, progress).await?;

        // The download may have taken a while.
        self.check_running(&checked.dir)?;
        ready()?;
        progress(Progress::Step("Creating a recovery point"));
        let (backup, mut journal) = self.begin(game, &checked, operation)?;
        let result = async {
            let mut notes = vec![];
            if let Some(record) = &checked.remains {
                progress(Progress::Step("Clearing what is left of the damaged installation"));
                let original = record.original.ok_or_else(|| Error::Backup("it is not recorded".into()))?;
                self.backups.restore(&self.backups.load(original)?, Extras::OnlyAnr(Some(record)))?;
                if let Some(name) = used.filter(|name| Some(*name) != proxy) {
                    let before = record.configured.clone();
                    let entries: Vec<_> = game
                        .launchers
                        .iter()
                        .filter(|e| automatic && before.contains(&(e.kind, e.app_id.clone())))
                        .collect();
                    self.configure(&mut journal, &entries, name.trim_end_matches(".dll"), false)?;
                }
                notes.push("Another program had deleted a part of ANR. The installation was repaired".into());
            }
            if let (true, Some(old)) = (switch, &old) {
                notes = self.take_out(game, &checked.dir, &package, old, automatic, &mut journal, progress).await?;
            }
            // The installer keeps the name of an installation it finds.
            let proxy = proxy.filter(|_| old.is_none() || switch);
            let outcome = self
                .apply(game, &checked.dir, &package, proxy, old.as_ref(), automatic, &backup, &mut journal, progress)
                .await?;
            notes.extend(outcome.notes);
            Ok(Outcome { notes, ..outcome })
        }
        .await;
        self.finish(&journal, result)
    }

    /// Launchers whose setting for `install` was made for ANR. If the user's own DLL had that name, it needs the
    /// setting.
    fn ours<'g>(&self, game: &'g Game, dir: &Path, install: &AnrInstall) -> Result<Vec<&'g LauncherEntry>> {
        let state = State::load(&self.paths)?;
        let ours = |e: &&LauncherEntry| match state.installs.get(dir) {
            Some(record) => record.configured.contains(&(e.kind, e.app_id.clone())),
            None => !install.had_proxy,
        };
        Ok(game.launchers.iter().filter(|_| DLL_OVERRIDES).filter(ours).collect())
    }

    /// Takes the installed ANR out, so that it can be installed under another name. The official installer always
    /// keeps the first name.
    #[expect(clippy::too_many_arguments, reason = "the state of one transaction, used once")]
    async fn take_out(
        &self,
        game: &Game,
        dir: &Path,
        package: &Package,
        old: &AnrInstall,
        automatic: bool,
        journal: &mut Journal,
        progress: OnProgress<'_>,
    ) -> Result<Vec<String>> {
        let foreign = foreign_files(dir, old)?;
        if !foreign.is_empty() {
            return Err(Error::Refused(format!(
                "the OptiScaler folder has {} files that are not ANR's, such as {}. Remove ANR first, then install it \
                 under the other name",
                foreign.len(),
                foreign[0].display()
            )));
        }
        progress(Progress::Step("Taking out the old name"));
        installer::run(package, Script::Uninstall, dir, None).await?;
        verify_removed(dir, old)?;
        let Some(dll) = dll_of(old) else { return Ok(vec![]) };
        let ours = self.ours(game, dir, old)?;
        let (managed, by_user): (Vec<_>, Vec<_>) =
            ours.into_iter().partition(|e| automatic && e.kind != LauncherKind::Manual);
        self.configure(journal, &managed, dll, false)?;
        Ok(by_user.into_iter().map(|e| by_hand(e, dll, false)).collect())
    }

    #[expect(clippy::too_many_arguments, reason = "the state of one transaction, used once")]
    async fn apply(
        &self,
        game: &Game,
        dir: &Path,
        package: &Package,
        proxy: Option<&str>,
        old: Option<&AnrInstall>,
        automatic: bool,
        backup: &Backup,
        journal: &mut Journal,
        progress: OnProgress<'_>,
    ) -> Result<Outcome> {
        progress(Progress::Step("Running the official installer"));
        let output = installer::run(package, Script::Install, dir, proxy).await?;
        progress(Progress::Step("Verifying the files"));
        let (install, files) = installer::verify(package, dir, &output)?;

        let mut notes = vec![];
        let previous = backup.details.record.as_ref();
        let mut configured = previous.map(|r| r.configured.clone()).unwrap_or_default();
        if let Some(dll) = dll_of(&install) {
            let mut entries: Vec<_> = game.launchers.iter().collect();
            if automatic {
                progress(Progress::Step("Setting up the launcher"));
                entries.retain(|e| e.kind != LauncherKind::Manual);
                let changed = self.configure(journal, &entries, dll, true)?;
                configured.extend(changed.into_iter().map(|e| (e.kind, e.app_id)));
                self.check_launch(&entries, dll)?;
                entries = game.launchers.iter().filter(|e| e.kind == LauncherKind::Manual).collect();
            }
            // An installation made by hand came with a launch option for ANR, unless the DLL was the user's.
            if old.is_some_and(|o| !o.had_proxy) && previous.is_none() {
                configured.extend(game.launchers.iter().map(|e| (e.kind, e.app_id.clone())));
            }
            notes.extend(entries.iter().filter(|_| DLL_OVERRIDES).map(|e| by_hand(e, dll, true)));
        } else if let Some(name) = optiscaler::active(dir).filter(|_| DLL_OVERRIDES) {
            let dll = name.trim_end_matches(".dll");
            let missing: Vec<_> = game
                .launchers
                .iter()
                .filter(|e| self.check_launch(&[*e], dll).is_err() || self.adapter(e.kind).is_none())
                .collect();
            if missing.is_empty() {
                notes.push(format!("OptiScaler loads as {name}, with the launch setting you already use for it"));
            } else {
                notes.push(format!(
                    "Your OptiScaler is {name}, but no launch setting for it was found. If it does not load in the game:"
                ));
                notes.extend(missing.into_iter().map(|e| by_hand(e, dll, true)));
            }
        }
        configured.sort();
        configured.dedup();
        if old.is_some() && package.kind == Kind::Full {
            notes.push(format!(
                "The official installer replaced OptiScaler.ini. Your previous one is in the recovery point {}",
                backup.id
            ));
        }
        notes.push("Turn on DLSS frame generation in the game's settings. ANR takes its place".into());
        if package.kind == Kind::Full {
            notes.push(NO_START.into());
        }
        if !platform::missing_runtime().is_empty() {
            notes.insert(0, format!("OptiScaler needs a part of Windows that this PC lacks: {VC_REDIST}"));
        }

        let mut state = State::load(&self.paths)?;
        let original = match (old, previous) {
            (None, None) => Some(backup.id),
            _ => previous.and_then(|r| r.original),
        };
        let record = InstallRecord {
            game: game.name.clone(),
            kind: package.kind,
            version: package.version.clone(),
            installed: chrono::Utc::now(),
            original,
            configured,
            files,
        };
        state.installs.insert(dir.into(), record);
        state.save(&self.paths)?;
        Ok(Outcome {
            summary: format!("ANR FG {} ({}) is installed and verified", package.version, package.kind),
            notes,
        })
    }

    fn check_launch(&self, entries: &[&LauncherEntry], dll: &str) -> Result<()> {
        for entry in entries {
            let Some(adapter) = self.adapter(entry.kind) else { continue };
            let mode = launchers::override_mode(adapter, entry, dll)?;
            if !mode.is_some_and(|m| overrides::is_native_first(&m)) {
                return Err(Error::Verification(format!(
                    "{} does not load {dll}.dll from the game's folder",
                    entry.kind
                )));
            }
        }
        Ok(())
    }

    /// Launchers that do not load the installed ANR: the game runs, but without it. Reads only the settings.
    pub fn launch_problems(&self, game: &Game, install: &AnrInstall) -> Vec<String> {
        let (Kind::Full, Some(dll)) = (install.kind, dll_of(install)) else { return vec![] };
        // What would stop an installation, such as a starter that deletes ANR, is the more useful reason.
        let problem = |e: &LauncherEntry| self.plan(&[e], dll, true).err().or(self.check_launch(&[e], dll).err());
        game.launchers.iter().filter_map(problem).map(|e| e.to_string()).collect()
    }

    // Proton

    /// An installed Proton version for games whose own one crashes with ANR, by Steam's name for it.
    pub fn other_proton(&self) -> Option<String> {
        let tools = self.adapter(LauncherKind::Steam)?.tools();
        compat::replacement(&tools).map(launchers::steam::config_name)
    }

    /// Makes Steam run one game with another Proton version. `None` leaves the choice to Steam. Other games keep
    /// theirs. The choice from before is remembered, see [`State::protons`].
    pub fn choose_proton(&self, game: &Game, name: Option<&str>) -> Result<Outcome> {
        let result = self.try_choose_proton(game, name);
        self.log(&game.name, "Proton", &result);
        result
    }

    fn try_choose_proton(&self, game: &Game, name: Option<&str>) -> Result<Outcome> {
        let _lock = self.lock()?;
        let entry = game.launchers.iter().find(|e| e.kind == LauncherKind::Steam);
        let entry = entry.ok_or_else(|| Error::Refused("this is not a Steam game".into()))?;
        let (change, old) = launchers::steam::plan_tool(entry, name)?;
        self.launchers_ready(&[(entry.clone(), change.clone())])?;
        let mut state = State::load(&self.paths)?;
        // The first choice is the user's; later ones may be ours.
        if state.protons.get(&entry.app_id).is_some_and(|first| first.as_deref() == name) {
            state.protons.remove(&entry.app_id);
        } else {
            state.protons.entry(entry.app_id.clone()).or_insert(old);
        }
        launchers::commit(&change)?;
        if let Err(cause) = state.save(&self.paths) {
            launchers::revert(&change)?;
            return Err(cause);
        }
        let name = name.unwrap_or("the version that Steam chooses");
        Ok(Outcome { summary: format!("Steam now runs this game with {name}"), notes: vec![] })
    }

    // Verify

    /// Checks an installation. Returns the problems found; none means it is intact.
    pub fn verify(&self, game: &Game) -> Result<Vec<String>> {
        let dir = game.exe_dir().ok_or_else(|| Error::Refused("the game's executable is not known".into()))?;
        let Detected::Anr(install) = optiscaler::detect(&dir)? else {
            return Ok(vec!["ANR is not installed".into()]);
        };
        let mut problems = vec![];
        if install.provider_sha256.is_none() {
            problems.push("ANR's main DLL is missing".into());
        }
        let state = State::load(&self.paths)?;
        for (file, hash) in state.installs.get(&dir).into_iter().flat_map(|r| &r.files) {
            // Settings are there to be changed.
            if file.extension().is_some_and(|e| e == "ini") {
                continue;
            }
            match fsutil::sha256_file(&dir.join(file)) {
                Ok(actual) if actual == *hash => {}
                Ok(_) => problems.push(format!("{} was changed", file.display())),
                Err(_) => problems.push(format!("{} is missing", file.display())),
            }
        }
        match (install.kind, install.proxy.as_deref()) {
            (Kind::Addon, _) => problems.extend(installer::check_addon_settings(&dir).err().map(|e| e.to_string())),
            (Kind::Full, Some(proxy)) => {
                if !optiscaler::is_optiscaler(&dir.join(proxy))? {
                    problems.push(format!("{proxy} is not OptiScaler any more"));
                }
                problems.extend(self.launch_problems(game, &install));
            }
            (Kind::Full, None) => {}
        }
        let result = if problems.is_empty() {
            Ok(Outcome { summary: "The installation is intact".into(), notes: vec![] })
        } else {
            Err(Error::Verification(problems.join("; ")))
        };
        self.log(&game.name, "Verify", &result);
        Ok(problems)
    }

    // Remove

    /// Removes ANR with the official uninstaller. Falls back to the recovery point if that fails.
    pub async fn remove(&self, game: &Game, launch: LaunchSetup, progress: OnProgress<'_>) -> Result<Outcome> {
        let result = self.try_remove(game, launch, progress).await;
        self.log(&game.name, "Remove", &result);
        result
    }

    async fn try_remove(&self, game: &Game, launch: LaunchSetup, progress: OnProgress<'_>) -> Result<Outcome> {
        let _lock = self.lock()?;
        progress(Progress::Step("Checking the game"));
        let checked = self.check_game(game)?;
        let Detected::Anr(install) = checked.detected.clone() else {
            return Err(Error::Refused("ANR is not installed in this game".into()));
        };
        let state = State::load(&self.paths)?;
        let record = state.installs.get(&checked.dir).cloned();
        let entries = self.ours(game, &checked.dir, &install)?;
        let dll = dll_of(&install);
        let automatic = launch == LaunchSetup::Automatic && dll.is_some() && !entries.is_empty();
        let managed: Vec<_> = entries.iter().copied().filter(|e| e.limitation.is_none()).collect();
        let ready = || match dll {
            Some(dll) if automatic => self.launchers_ready(&self.plan(&managed, dll, false)?),
            _ => Ok(()),
        };
        ready()?;
        let version = state.version(&checked.dir, install.provider_sha256.as_deref());
        let package = self.removal_package(install.kind, version, progress).await;

        self.check_running(&checked.dir)?;
        ready()?;
        progress(Progress::Step("Creating a recovery point"));
        let (backup, mut journal) = self.begin(game, &checked, "Remove")?;
        let result = async {
            progress(Progress::Step("Running the official uninstaller"));
            let mut notes = vec![];
            let removed = match &package {
                Ok(package) => {
                    let foreign = foreign_files(&checked.dir, &install)?;
                    installer::run(package, Script::Uninstall, &checked.dir, None).await.and_then(|_| {
                        if !foreign.is_empty() {
                            notes.push(format!(
                                "The official uninstaller deletes the whole OptiScaler folder. {} other files from it are in the recovery point {}",
                                foreign.len(), backup.id
                            ));
                        }
                        verify_removed(&checked.dir, &install)
                    })
                }
                Err(e) => Err(Error::Refused(format!("the official uninstaller is not available: {e}"))),
            };
            if let Err(cause) = removed {
                // Without a recovery point from before ANR there is nothing to fall back to.
                let Some(original) = record.as_ref().and_then(|r| r.original) else { return Err(cause) };
                tracing::warn!(%cause, "using the recovery point instead of the official uninstaller");
                progress(Progress::Step("Restoring the original files"));
                self.backups.restore(&backup, Extras::All)?;
                let kept = self.backups.restore(&self.backups.load(original)?, Extras::OnlyAnr(record.as_ref()))?;
                if matches!(optiscaler::detect(&checked.dir)?, Detected::Anr(_)) {
                    return Err(cause);
                }
                notes.push(format!("The original files were restored from the recovery point, because: {cause}"));
                notes.extend(kept_note(&kept));
            }
            if let Some(dll) = dll {
                if automatic {
                    progress(Progress::Step("Cleaning up the launcher"));
                    self.configure(&mut journal, &managed, dll, false)?;
                }
                let left = entries.iter().filter(|e| !automatic || e.limitation.is_some());
                notes.extend(left.map(|e| by_hand(e, dll, false)));
                if !notes.is_empty() && !automatic {
                    notes.push("Without ANR's files this setting does no harm, so there is no hurry".into());
                }
            }
            let mut state = State::load(&self.paths)?;
            state.installs.remove(&checked.dir);
            state.save(&self.paths)?;
            if game.launchers.iter().any(|e| e.kind == LauncherKind::Steam && state.protons.contains_key(&e.app_id)) {
                notes.push(
                    "The Proton version that was chosen for ANR is still set. You can put the old one back on the \
                     game's page"
                        .into(),
                );
            }
            Ok(Outcome { summary: "ANR FG was removed and the original files are back".into(), notes })
        }
        .await;
        self.finish(&journal, result)
    }

    // Restore

    /// Puts a game back to a recovery point. The current state is saved as a new one first.
    pub fn restore(&self, game: &Game, id: Uuid, launch: LaunchSetup) -> Result<Outcome> {
        let result = self.try_restore(game, id, launch);
        self.log(&game.name, "Restore", &result);
        result
    }

    fn try_restore(&self, game: &Game, id: Uuid, launch: LaunchSetup) -> Result<Outcome> {
        let _lock = self.lock()?;
        let checked = self.check_game(game)?;
        let target = self.backups.load(id)?;
        if target.details.dir != checked.dir {
            return Err(Error::Backup("it belongs to another game".into()));
        }
        // What differs now from then.
        let dlls = optiscaler::PROXIES.map(|p| p.trim_end_matches(".dll"));
        let now = self.launch_states(game, &dlls);
        let wanted: Vec<_> = target.details.launch.iter().filter(|s| !now.contains(s)).cloned().collect();
        let entry_of = |s: &LaunchState| game.launchers.iter().find(|e| e.kind == s.kind && e.app_id == s.app_id);
        let automatic = launch == LaunchSetup::Automatic;
        if automatic {
            for state in &wanted {
                let Some(entry) = entry_of(state) else { continue };
                self.launchers_ready(&self.plan(&[entry], &state.dll, state.active)?)?;
            }
        }
        let current = State::load(&self.paths)?.installs.get(&checked.dir).cloned();
        let (_, mut journal) = self.begin(game, &checked, "Restore")?;
        let result = (|| {
            let kept = self.backups.restore(&target, Extras::OnlyAnr(current.as_ref()))?;
            let mut notes: Vec<_> = kept_note(&kept).into_iter().collect();
            for state in &wanted {
                let Some(entry) = entry_of(state) else { continue };
                if automatic {
                    self.configure(&mut journal, &[entry], &state.dll, state.active)?;
                } else {
                    notes.push(by_hand(entry, &state.dll, state.active));
                }
            }
            let mut state = State::load(&self.paths)?;
            match &target.details.record {
                Some(record) => state.installs.insert(checked.dir.clone(), record.clone()),
                None => state.installs.remove(&checked.dir),
            };
            state.save(&self.paths)?;
            let time = target.created.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M");
            Ok(Outcome { summary: format!("Restored the state of {time}"), notes })
        })();
        self.finish(&journal, result)
    }
}

fn kept_note(kept: &[PathBuf]) -> Option<String> {
    let names = kept.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
    (!kept.is_empty()).then(|| format!("Files that do not belong to ANR were kept: {names}"))
}

/// The Full installer would replace a DLL of that name. It keeps a copy, but the mod would stop working.
fn check_proxy_free(dir: &Path, proxy: Option<&str>) -> Result<()> {
    // Left to itself, the installer picks one of these two.
    let candidates = proxy.map_or(vec!["dxgi.dll", "winmm.dll"], |p| vec![p]);
    match candidates.iter().find(|name| fsutil::exists(&dir.join(name))) {
        Some(name) => Err(Error::Refused(format!(
            "{name} already exists and belongs to another mod, which ANR would replace. Choose another name under \"Load as\""
        ))),
        None => Ok(()),
    }
}

/// Files in the OptiScaler folder that are not ANR's. The official uninstaller deletes them too.
fn foreign_files(dir: &Path, install: &AnrInstall) -> Result<Vec<PathBuf>> {
    if install.kind != Kind::Full {
        return Ok(vec![]);
    }
    let folder = dir.join("OptiScaler");
    let mut found = vec![];
    for entry in walkdir::WalkDir::new(&folder) {
        let entry = entry.map_err(|e| Error::Verification(e.to_string()))?;
        let path = entry.path();
        let own = path.starts_with(&install.provider)
            || path.starts_with(folder.join("nr_fg_backup"))
            || path.file_name().is_some_and(|n| n == optiscaler::RECORD)
            || path.extension().is_some_and(|e| e == "log");
        if !entry.file_type().is_dir() && !own {
            found.push(path.into());
        }
    }
    Ok(found)
}

fn verify_removed(dir: &Path, old: &AnrInstall) -> Result<()> {
    if matches!(optiscaler::detect(dir)?, Detected::Anr(_)) || old.provider.exists() {
        return Err(Error::Verification("ANR is still there after its uninstaller had finished".into()));
    }
    if let Some(proxy) = &old.proxy
        && dir.join(proxy).exists() != old.had_proxy
    {
        let problem = if old.had_proxy { "was not restored" } else { "was not removed" };
        return Err(Error::Verification(format!("{proxy} {problem}")));
    }
    Ok(())
}
