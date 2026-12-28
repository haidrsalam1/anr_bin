//! The whole workflow on mock games: install, update, verify, remove, restore, and every failure in between.
#![cfg(unix)]
mod common;
use anr_core::Error;
use anr_core::engine::{Engine, InstallOptions, LaunchSetup, Outcome};
use anr_core::model::Game;
use anr_core::optiscaler::{self, Detected};
use anr_core::package::Kind;
use anr_core::releases::Release;
use anr_core::state::{self, State};
use common::package::{Extra, INI, OPTISCALER, publish};
use common::server::Server;
use common::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const OPTIONS: &str = "A=1 mangohud %command% -vulkan";

struct Bench {
    world: World,
    server: Server,
    release: Release,
    dir: PathBuf,
}

impl Bench {
    /// A Steam game and a published release.
    async fn new(extra: Extra<'_>) -> Self {
        let world = World::new();
        world.steam(&[], &[("20", OPTIONS)]);
        let dir = world.steam_game("20", "Alpha");
        let server = Server::start().await;
        let release = publish(&server, "V.B1", extra);
        Self { world, server, release, dir }
    }

    fn with_optiscaler(&self) {
        write(&self.dir.join("winmm.dll"), OPTISCALER);
        write(&self.dir.join("OptiScaler.ini"), INI);
        write(&self.dir.join("OptiScaler/user.dll"), "user");
    }

    fn engine(&self) -> Engine {
        Engine::new(self.world.paths.clone(), self.world.settings.clone(), self.server.client())
    }

    fn game(&self) -> Game {
        self.world.game("Alpha")
    }

    async fn install_with(&self, options: InstallOptions) -> anr_core::Result<Outcome> {
        self.engine().install(&self.game(), &self.release, &options, &|_| ()).await
    }

    async fn install(&self) -> anr_core::Result<Outcome> {
        self.install_with(InstallOptions::default()).await
    }

    async fn remove(&self) -> anr_core::Result<Outcome> {
        self.engine().remove(&self.game(), LaunchSetup::Automatic, &|_| ()).await
    }

    fn state(&self) -> State {
        State::load(&self.world.paths).unwrap()
    }

    /// Makes the app forget its installs, as if the user had run the official script.
    fn forget(&self) {
        let mut state = self.state();
        state.installs.clear();
        state.save(&self.world.paths).unwrap();
    }

    /// The game's files and Steam's settings.
    fn everything(&self) -> (std::collections::BTreeMap<PathBuf, Vec<u8>>, String) {
        (snapshot(&self.dir), read(&self.world.local_config()))
    }

    /// Compares without printing megabytes on failure.
    fn assert_same(&self, before: &(std::collections::BTreeMap<PathBuf, Vec<u8>>, String), context: &str) {
        let now = self.everything();
        assert_eq!(now.1, before.1, "{context}: Steam's settings");
        assert_eq!(now.0.keys().collect::<Vec<_>>(), before.0.keys().collect::<Vec<_>>(), "{context}: files");
        for (path, content) in &before.0 {
            assert!(now.0[path] == *content, "{context}: {} differs", path.display());
        }
    }

    fn no_open_transaction(&self) {
        let dir = self.world.paths.app_data().join("transactions");
        assert_eq!(fs::read_dir(dir).map_or(0, |d| d.count()), 0);
    }

    fn kind(&self) -> Option<Kind> {
        match optiscaler::detect(&self.dir).unwrap() {
            Detected::Anr(install) => Some(install.kind),
            _ => None,
        }
    }
}

#[tokio::test]
async fn fresh_install_verify_and_remove() {
    let bench = Bench::new(Extra::default()).await;
    write(&bench.dir.join("mods/unrelated.txt"), "mod");
    let before = bench.everything();
    let outcome = bench.install().await.unwrap();
    assert!(outcome.summary.contains("V.B1 (Full)"), "{outcome:?}");
    assert_eq!(bench.kind(), Some(Kind::Full));
    let config = read(&bench.world.local_config());
    assert!(config.contains(r#""WINEDLLOVERRIDES=\"dxgi=n,b\" A=1 mangohud %command% -vulkan""#));
    assert_eq!(bench.state().installs[&bench.dir].version, "V.B1");
    assert_eq!(bench.engine().verify(&bench.game()).unwrap(), Vec::<String>::new());
    bench.no_open_transaction();

    let outcome = bench.remove().await.unwrap();
    bench.assert_same(&before, "removal must leave no trace");
    assert!(outcome.notes.is_empty(), "{outcome:?}");
    assert!(bench.state().installs.is_empty());
    let log = state::activities(&bench.world.paths, 10).unwrap();
    let operations: Vec<_> = log.iter().map(|a| (a.operation.as_str(), a.success)).collect();
    assert_eq!(operations, [("Remove", true), ("Verify", true), ("Install", true)]);
}

#[tokio::test]
async fn existing_optiscaler_gets_the_addon_and_survives() {
    let bench = Bench::new(Extra::default()).await;
    bench.with_optiscaler();
    let before = bench.everything();
    let outcome = bench.install().await.unwrap();
    assert_eq!(bench.kind(), Some(Kind::Addon));
    assert!(outcome.notes[0].contains("no launch setting for it was found"), "{outcome:?}");
    assert!(outcome.notes[1].contains(r#"WINEDLLOVERRIDES="winmm=n,b""#), "{outcome:?}");
    assert_eq!(read(&bench.world.local_config()), before.1, "settings for the user's OptiScaler are theirs");
    assert_eq!(read(&bench.dir.join("winmm.dll")), OPTISCALER);
    assert!(bench.engine().verify(&bench.game()).unwrap().is_empty());
    bench.remove().await.unwrap();
    bench.assert_same(&before, "after removal");

    let options = r#"WINEDLLOVERRIDES="winmm=n,b" %command%"#;
    bench.world.steam(&[], &[("20", options)]);
    let outcome = bench.install().await.unwrap();
    assert!(outcome.notes[0].contains("you already use"), "{outcome:?}");
    bench.remove().await.unwrap();
    assert!(read(&bench.world.local_config()).contains("winmm=n,b"), "removal keeps the user's setting");
}

#[tokio::test]
async fn unclear_or_foreign_files_are_not_touched() {
    let bench = Bench::new(Extra::default()).await;
    write(&bench.dir.join("dxgi.dll"), "ReShade");
    let before = bench.everything();
    let error = bench.install().await.unwrap_err();
    assert!(error.to_string().contains("another mod"), "{error}");
    let proxy = |name: &str| InstallOptions { proxy: Some(name.into()), ..Default::default() };
    assert!(bench.install_with(proxy("evil.dll")).await.is_err());
    bench.assert_same(&before, "refused");
    bench.install_with(proxy("version.dll")).await.unwrap();
    assert_eq!(read(&bench.dir.join("dxgi.dll")), "ReShade");
    assert!(read(&bench.world.local_config()).contains("version=n,b"));
    bench.remove().await.unwrap();
    bench.assert_same(&before, "after removal");

    write(&bench.dir.join("OptiScaler/leftover"), "");
    assert!(bench.install().await.unwrap_err().to_string().contains("not safe"));
}

#[tokio::test]
async fn update_keeps_the_way_back_to_the_original() {
    let mut bench = Bench::new(Extra::default()).await;
    let before = bench.everything();
    bench.install().await.unwrap();
    let original = bench.state().installs[&bench.dir].original;
    write(&bench.dir.join("OptiScaler.ini"), "tuned by the user");
    bench.release = publish(&bench.server, "V.B2", Extra::default());
    let outcome = bench.install().await.unwrap();
    assert!(outcome.notes[0].contains("OptiScaler.ini"), "{outcome:?}");
    let record = &bench.state().installs[&bench.dir];
    assert_eq!((record.version.as_str(), record.original), ("V.B2", original));
    let points = bench.engine().recovery_points(&bench.game());
    assert_eq!((points.len(), points[0].details.version.as_deref()), (2, Some("V.B1")));
    assert_eq!(read(&bench.world.local_config()).matches("dxgi=n,b").count(), 1);
    bench.remove().await.unwrap();
    bench.assert_same(&before, "after removal");
}

#[tokio::test]
async fn a_failed_update_keeps_the_working_version() {
    let mut bench = Bench::new(Extra::default()).await;
    bench.install().await.unwrap();
    let working = bench.everything();
    bench.release = publish(&bench.server, "V.B2", Extra { install: "echo broken >&2; exit 3", uninstall: "" });
    let error = bench.install().await.unwrap_err();
    assert!(matches!(&error, Error::Installer { output, .. } if output.contains("broken")), "{error}");
    bench.assert_same(&working, "after the failed update");
    assert_eq!(bench.state().installs[&bench.dir].version, "V.B1");
    assert!(bench.engine().verify(&bench.game()).unwrap().is_empty());
    bench.no_open_transaction();
}

#[tokio::test]
async fn exit_code_zero_is_not_enough() {
    for lie in [
        r#"mv "$game/$proxy" "$here/""#,
        r#"echo x >> "$game/$proxy""#,
        r#"mv "$game/OptiScaler/custom" "$here/""#,
        r#"mv "$record" "$here/""#,
        "exit 0",
    ] {
        let bench = Bench::new(Extra { install: lie, uninstall: "" }).await;
        let before = bench.everything();
        let error = bench.install().await.unwrap_err();
        assert!(matches!(error, Error::Verification(_)), "{lie}: {error}");
        bench.assert_same(&before, lie);
        assert!(bench.state().installs.is_empty());
        bench.no_open_transaction();
    }
}

#[tokio::test]
async fn corrupt_and_wrong_packages_change_nothing() {
    let mut bench = Bench::new(Extra::default()).await;
    let before = bench.everything();
    bench.server.put("anr-fg-V.B1-full.zip", vec![0; bench.release.assets[0].size as usize]);
    assert!(matches!(bench.install().await.unwrap_err(), Error::Checksum { .. }));

    // The addon published under the full package's name, with a matching checksum.
    let server = Server::start().await;
    let mut release = publish(&server, "V.B1", Extra::default());
    let addon = release.assets[1].clone();
    release.assets[0] = anr_core::releases::Asset { name: "anr-fg-x-full.zip".into(), ..addon.clone() };
    let data = reqwest::get(&addon.browser_download_url).await.unwrap().bytes().await.unwrap();
    let sums = format!("{}  anr-fg-x-full.zip\n", anr_core::fsutil::sha256_bytes(&data));
    server.put("V.B1-sums", sums.into_bytes());
    (bench.server, bench.release) = (server, release);
    let error = bench.install().await.unwrap_err();
    assert!(matches!(error, Error::Package(_)), "{error}");
    bench.assert_same(&before, "after refused packages");
}

#[tokio::test]
async fn running_programs_block_every_change() {
    let bench = Bench::new(Extra::default()).await;
    let before = bench.everything();
    bench.world.process(50, "steam", &["steam"]);
    assert!(matches!(bench.install().await.unwrap_err(), Error::LauncherRunning(_)));
    bench.assert_same(&before, "Steam is running");

    // Setting the option by hand works while Steam runs.
    let by_hand = InstallOptions { launch: LaunchSetup::ByHand, ..Default::default() };
    let outcome = bench.install_with(by_hand).await.unwrap();
    assert!(outcome.notes[0].contains(r#"WINEDLLOVERRIDES="dxgi=n,b" %command%"#), "{outcome:?}");
    assert_eq!(read(&bench.world.local_config()), before.1);
    let problems = bench.engine().verify(&bench.game()).unwrap();
    assert!(problems[0].contains("Steam does not load"), "{problems:?}");

    // Taking the files away does, too. The setting that is left is only mentioned.
    let launch = LaunchSetup::ByHand;
    bench.engine().remove(&bench.game(), launch, &|_| ()).await.unwrap();
    bench.assert_same(&before, "removed while Steam runs");
    bench.world.process(50, "idle", &["idle"]);
    bench.install().await.unwrap();
    let installed = bench.everything();
    bench.world.process(50, "steam", &["steam"]);
    // Nothing has to change in Steam for a reinstallation, but it does for a removal and for another name.
    bench.install().await.unwrap();
    bench.assert_same(&installed, "reinstalled while Steam runs");
    let other = InstallOptions { proxy: Some("version.dll".into()), ..Default::default() };
    assert!(matches!(bench.install_with(other).await.unwrap_err(), Error::LauncherRunning(_)));
    assert!(matches!(bench.remove().await.unwrap_err(), Error::LauncherRunning(_)));
    bench.assert_same(&installed, "refused while Steam runs");
    let outcome = bench.engine().remove(&bench.game(), launch, &|_| ()).await.unwrap();
    assert!(outcome.notes[0].ends_with(r#"Launch Options, remove: WINEDLLOVERRIDES="dxgi=n,b""#), "{outcome:?}");
    assert!(outcome.notes[1].contains("no harm"), "{outcome:?}");
    assert_eq!(bench.kind(), None);

    // Steam is never closed under a running game.
    bench.world.process(52, "reaper", &["reaper", "SteamLaunch", "AppId=30", "--", "game"]);
    let error = bench.engine().close_steam(&bench.game(), &|_| ()).await.unwrap_err();
    assert!(error.to_string().contains("a Steam game is running"), "{error}");
    bench.world.process(52, "idle", &["idle"]);

    bench.world.process(50, "idle", &["idle"]);
    bench.engine().close_steam(&bench.game(), &|_| ()).await.unwrap();
    bench.install().await.unwrap();
    bench.world.process(51, "Alpha.exe", &["Z:\\games\\Alpha\\alpha.exe", "-dx12"]);
    let installed = bench.everything();
    assert!(matches!(bench.install().await.unwrap_err(), Error::GameRunning(_)));
    assert!(matches!(bench.remove().await.unwrap_err(), Error::GameRunning(_)));
    bench.assert_same(&installed, "the game is running");
}

#[tokio::test]
async fn another_name_replaces_the_first_one() {
    let bench = Bench::new(Extra::default()).await;
    let before = bench.everything();
    bench.install().await.unwrap();
    let first = bench.everything();
    let other = || InstallOptions { proxy: Some("version.dll".into()), ..Default::default() };

    // A name that a mod uses is refused.
    write(&bench.dir.join("version.dll"), "mod");
    assert!(bench.install_with(other()).await.unwrap_err().to_string().contains("another mod"));
    fs::remove_file(bench.dir.join("version.dll")).unwrap();
    bench.assert_same(&first, "after the refusal");

    bench.install_with(other()).await.unwrap();
    assert!(!bench.dir.join("dxgi.dll").exists());
    assert!(bench.dir.join("version.dll").exists());
    let config = read(&bench.world.local_config());
    assert!(config.contains(r#""WINEDLLOVERRIDES=\"version=n,b\" A=1 mangohud %command% -vulkan""#), "{config}");
    assert_eq!(bench.engine().verify(&bench.game()).unwrap(), Vec::<String>::new());
    // An ordinary update keeps the new name.
    bench.install().await.unwrap();
    assert!(bench.dir.join("version.dll").exists() && !bench.dir.join("dxgi.dll").exists());

    bench.remove().await.unwrap();
    bench.assert_same(&before, "the original state");
    bench.no_open_transaction();
}

#[tokio::test]
async fn a_failed_change_of_the_name_is_undone() {
    let mut bench = Bench::new(Extra::default()).await;
    bench.install().await.unwrap();
    let before = bench.everything();
    bench.release = publish(&bench.server, "V.B2", Extra { install: "exit 3", uninstall: "" });
    let other = InstallOptions { proxy: Some("version.dll".into()), ..Default::default() };
    let error = bench.install_with(other).await.unwrap_err();
    assert!(matches!(error, Error::Installer { .. }), "{error}");
    bench.assert_same(&before, "after the failed change");
    assert_eq!(bench.engine().verify(&bench.game()).unwrap(), Vec::<String>::new());
    bench.no_open_transaction();
}

#[tokio::test]
async fn missing_executable_and_permission_failure() {
    let bench = Bench::new(Extra::default()).await;
    let mut game = bench.game();
    let before = bench.everything();
    fs::set_permissions(&bench.dir, fs::Permissions::from_mode(0o555)).unwrap();
    let error = bench.install().await.unwrap_err();
    fs::set_permissions(&bench.dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(error, Error::Installer { .. }), "{error}");
    bench.assert_same(&before, "read-only folder");
    bench.no_open_transaction();
    game.executable = Some(bench.dir.join("Gone.exe"));
    let result = bench.engine().install(&game, &bench.release, &InstallOptions::default(), &|_| ()).await;
    assert!(matches!(result, Err(Error::Refused(_))));
}

#[tokio::test]
async fn unsupported_launch_options_are_found_before_any_change() {
    let bench = Bench::new(Extra::default()).await;
    bench.world.steam(&[], &[("20", "/x/start.sh # %command%")]);
    let before = bench.everything();
    assert!(matches!(bench.install().await.unwrap_err(), Error::ConfigUnsupported(_)));
    bench.assert_same(&before, "refused");
    assert!(bench.server.requests("anr-fg-V.B1-full.zip").is_empty(), "not even downloaded");
}

#[tokio::test]
async fn a_failing_uninstaller_falls_back_to_the_recovery_point() {
    let bench = Bench::new(Extra { install: "", uninstall: "echo no; exit 1" }).await;
    let mut before = bench.everything();
    bench.install().await.unwrap();
    write(&bench.dir.join("version.dll"), "a mod added later");
    let outcome = bench.remove().await.unwrap();
    assert!(outcome.notes.iter().any(|n| n.contains("recovery point")), "{outcome:?}");
    assert!(outcome.notes.iter().any(|n| n.contains("version.dll")), "{outcome:?}");
    before.0.insert("version.dll".into(), b"a mod added later".to_vec());
    bench.assert_same(&before, "original files and the later mod");
}

#[tokio::test]
async fn an_installation_made_by_hand_is_adopted() {
    let bench = Bench::new(Extra::default()).await;
    let before = snapshot(&bench.dir);
    bench.install().await.unwrap();
    bench.forget();
    assert_eq!(bench.kind(), Some(Kind::Full));
    bench.remove().await.unwrap();
    assert!(snapshot(&bench.dir) == before);
    assert!(!read(&bench.world.local_config()).contains("dxgi"), "the launch option for ANR is removed");
}

#[tokio::test]
async fn failed_removal_without_a_way_back_leaves_anr_installed() {
    let bench = Bench::new(Extra { install: "", uninstall: r#"mv "$game/dxgi.dll" "$here/gone/"; exit 1"# }).await;
    bench.install().await.unwrap();
    bench.forget();
    let installed = bench.everything();
    assert!(bench.remove().await.is_err());
    bench.assert_same(&installed, "after the failed removal");
    bench.no_open_transaction();
}

#[tokio::test]
async fn other_files_in_the_optiscaler_folder_are_mentioned_and_saved() {
    let bench = Bench::new(Extra::default()).await;
    bench.install().await.unwrap();
    write(&bench.dir.join("OptiScaler/custom/nr-record/x.dll"), "other");
    let outcome = bench.remove().await.unwrap();
    assert!(outcome.notes[0].contains("1 other files"), "{outcome:?}");
    let point = &bench.engine().recovery_points(&bench.game())[0];
    bench.engine().restore(&bench.game(), point.id, LaunchSetup::Automatic).unwrap();
    assert_eq!(read(&bench.dir.join("OptiScaler/custom/nr-record/x.dll")), "other");
    assert_eq!(bench.kind(), Some(Kind::Full));
    assert!(read(&bench.world.local_config()).contains("dxgi=n,b"), "the launch setting comes back too");
    assert!(bench.state().installs.contains_key(&bench.dir));
}

#[tokio::test]
async fn restoring_the_original_state_directly() {
    let bench = Bench::new(Extra::default()).await;
    let before = bench.everything();
    bench.install().await.unwrap();
    let id = bench.state().installs[&bench.dir].original.unwrap();
    bench.engine().restore(&bench.game(), id, LaunchSetup::Automatic).unwrap();
    bench.assert_same(&before, "restored");
    assert!(bench.state().installs.is_empty());
    assert_eq!(bench.engine().recovery_points(&bench.game()).len(), 2, "the state before restoring is saved");
}

#[tokio::test]
async fn an_interrupted_operation_is_undone_at_the_next_start() {
    let bench = Bench::new(Extra::default()).await;
    let before = bench.everything();
    // Dropping the future while the script runs is what a killed app looks like: no rollback happens.
    let slow = publish(&bench.server, "V.B3", Extra { install: "sleep 5", uninstall: "" });
    let game = bench.game();
    let engine = bench.engine();
    let options = InstallOptions::default();
    let install = engine.install(&game, &slow, &options, &|_| ());
    let time = std::time::Duration::from_millis(1500);
    assert!(tokio::time::timeout(time, install).await.is_err());
    assert_eq!(bench.kind(), Some(Kind::Full), "half installed");
    let messages = bench.engine().recover().unwrap();
    assert!(messages[0].contains("has been undone"), "{messages:?}");
    bench.assert_same(&before, "recovered");
    bench.no_open_transaction();
    assert!(bench.engine().recover().unwrap().is_empty());
}

#[tokio::test]
async fn all_launchers_of_a_game_are_configured() {
    let bench = Bench::new(Extra::default()).await;
    let exe = bench.dir.join("Alpha.exe");
    bench.world.lutris(&[("Alpha", "wine", &format!("game:\n  exe: {}\n", exe.display()))]);
    let before = bench.everything();
    let lutris = read(&bench.world.lutris_config("Alpha"));
    assert_eq!(bench.game().launchers.len(), 2);
    bench.install().await.unwrap();
    assert!(read(&bench.world.lutris_config("Alpha")).contains("dxgi: 'n,b'"));
    assert!(read(&bench.world.local_config()).contains("dxgi=n,b"));
    bench.remove().await.unwrap();
    bench.assert_same(&before, "after removal");
    assert_eq!(read(&bench.world.lutris_config("Alpha")), lutris);
}

/// Installs, verifies and removes in a game of another launcher.
async fn other_launcher(world: World, name: &str, config: &Path, dir: PathBuf) {
    let server = Server::start().await;
    let release = publish(&server, "V.B1", Extra::default());
    let engine = Engine::new(world.paths.clone(), world.settings.clone(), server.client());
    let files = snapshot(&dir);
    let settings = config.exists().then(|| read(config));
    engine.install(&world.game(name), &release, &InstallOptions::default(), &|_| ()).await.unwrap();
    assert!(read(config).contains("dxgi=n,b"));
    assert!(engine.verify(&world.game(name)).unwrap().is_empty());
    engine.remove(&world.game(name), LaunchSetup::Automatic, &|_| ()).await.unwrap();
    assert!(snapshot(&dir) == files);
    assert!(!read(config).contains("dxgi"));
    if let Some(settings) = settings {
        assert_eq!(read(config), settings);
    }
}

#[tokio::test]
async fn heroic_workflow() {
    let world = World::new();
    world.heroic("[]");
    let dir = world.heroic_epic("epic1", "Epsilon");
    let config = world.heroic_config("epic1");
    other_launcher(world, "Epsilon", &config, dir).await;
}

#[tokio::test]
async fn bottles_workflow() {
    let world = World::new();
    let dir = world.bottle("Gaming", "Theta");
    let config = world.bottle_config("Gaming");
    other_launcher(world, "Theta", &config, dir).await;
}

#[tokio::test]
async fn difficult_folder_names() {
    let name = "Quo'te & $(touch x); 1";
    let world = World::new();
    world.steam(&[], &[]);
    world.steam_game("20", name);
    let server = Server::start().await;
    let release = publish(&server, "V.B1", Extra::default());
    let engine = Engine::new(world.paths.clone(), world.settings.clone(), server.client());
    let game = world.game(name);
    engine.install(&game, &release, &InstallOptions::default(), &|_| ()).await.unwrap();
    assert!(!world.root.join("x").exists());

    // The official scripts would write a quote into JSON unescaped, and home is no game folder.
    for dir in [world.paths.home.join("a\"b"), world.paths.home.clone()] {
        exe(&dir.join("x.exe"), &[]);
        let game = Game { executable: Some(dir.join("x.exe")), ..game.clone() };
        let result = engine.install(&game, &release, &InstallOptions::default(), &|_| ()).await;
        assert!(matches!(result, Err(Error::Refused(_))));
    }
}

#[tokio::test]
async fn a_lost_launch_setting_is_noticed_and_set_again() {
    let bench = Bench::new(Extra::default()).await;
    bench.install().await.unwrap();
    let problems = || {
        let Detected::Anr(install) = optiscaler::detect(&bench.dir).unwrap() else { panic!("not installed") };
        bench.engine().launch_problems(&bench.game(), &install)
    };
    assert_eq!(problems(), Vec::<String>::new());
    bench.world.steam(&[], &[("20", "")]);
    assert!(matches!(&problems()[..], [p] if p.contains("does not load dxgi.dll")), "{:?}", problems());
    bench.install().await.unwrap();
    assert_eq!(problems(), Vec::<String>::new());
}

/// What GOverlay's `bgmod` leaves: it deletes the folder and the settings, but not the DLL.
fn clean_like_bgmod(dir: &Path) {
    fs::remove_dir_all(dir.join("OptiScaler")).unwrap();
    fs::remove_file(dir.join("OptiScaler.ini")).unwrap();
}

#[tokio::test]
async fn an_installation_damaged_by_another_program_is_repaired() {
    let bench = Bench::new(Extra::default()).await;
    write(&bench.dir.join("winmm.dll"), "of another mod");
    let clean = bench.everything();
    let options = InstallOptions { proxy: Some("version.dll".into()), ..Default::default() };
    bench.install_with(options).await.unwrap();
    let whole = bench.everything();
    assert!(!bench.engine().damaged(&bench.dir));
    let original = bench.state().installs[&bench.dir].original;

    clean_like_bgmod(&bench.dir);
    assert!(bench.engine().damaged(&bench.dir));
    let outcome = bench.install().await.unwrap();
    assert!(outcome.notes.iter().any(|n| n.contains("repaired")), "{outcome:?}");
    bench.assert_same(&whole, "repaired under the same name");
    assert_eq!(bench.state().installs[&bench.dir].original, original, "the way back is kept");

    bench.remove().await.unwrap();
    bench.assert_same(&clean, "removed after a repair");
}

#[tokio::test]
async fn a_failed_repair_leaves_the_remains_as_they_were() {
    let bench = Bench::new(Extra::default()).await;
    bench.install().await.unwrap();
    clean_like_bgmod(&bench.dir);
    let before = bench.everything();
    let bad = publish(&bench.server, "V.B2", Extra { install: "echo broken; exit 1", ..Default::default() });
    let result = bench.engine().install(&bench.game(), &bad, &InstallOptions::default(), &|_| ()).await;
    assert!(result.is_err());
    bench.assert_same(&before, "failed repair");
    assert!(bench.engine().damaged(&bench.dir), "still known as damaged");
}

#[tokio::test]
async fn a_changed_dll_is_not_taken_for_remains_of_anr() {
    let bench = Bench::new(Extra::default()).await;
    bench.install().await.unwrap();
    clean_like_bgmod(&bench.dir);
    write(&bench.dir.join("dxgi.dll"), format!("{OPTISCALER} of the user"));
    assert!(!bench.engine().damaged(&bench.dir));
    assert!(matches!(bench.install().await, Err(Error::Refused(_))));
}

#[tokio::test]
async fn a_starter_that_deletes_anr_is_reported() {
    let bench = Bench::new(Extra::default()).await;
    bench.install().await.unwrap();
    let Detected::Anr(install) = optiscaler::detect(&bench.dir).unwrap() else { panic!("not installed") };
    bench.world.steam(&[], &[("20", "\"/home/u/goverlay/bgmod/bgmod\" %command%")]);
    let problems = bench.engine().launch_problems(&bench.game(), &install);
    assert!(matches!(&problems[..], [p] if p.contains("GOverlay")), "{problems:?}");
    let before = bench.everything();
    assert!(matches!(bench.install().await, Err(Error::ConfigUnsupported(_))));
    bench.assert_same(&before, "refused before any change");
}
