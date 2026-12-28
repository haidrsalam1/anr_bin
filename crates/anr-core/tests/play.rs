//! Starting games and choosing Proton, with mock processes and settings. No real Steam is involved.
#![cfg(unix)]
mod common;
use anr_core::Error;
use anr_core::engine::Engine;
use anr_core::optiscaler::{self, AnrInstall, Detected};
use anr_core::play::{Watch, playable};
use anr_core::process;
use anr_core::releases::ReleaseClient;
use anr_core::state::State;
use common::*;

const CONFIG: &str = "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"Other\"\t\t\"1\"\n\t\t\t\t\"CompatToolMapping\"\n\t\t\t\t{\n\t\t\t\t\t\"30\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"name\"\t\t\"proton_experimental\"\n\t\t\t\t\t\t\"config\"\t\t\"\"\n\t\t\t\t\t\t\"priority\"\t\t\"250\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n";

fn world() -> (World, std::path::PathBuf) {
    let world = World::new();
    world.steam(&[], &[("20", ""), ("30", "")]);
    let dir = world.steam_game("20", "Alpha");
    write(&world.steam_root().join("config/config.vdf"), CONFIG);
    for (name, version) in
        [("Proton - Experimental", "1 experimental-11.0-20261221-x86_64"), ("Proton Hotfix", "1 hotfix")]
    {
        write(&world.steam_root().join("steamapps/common").join(name).join("proton"), "");
        write(&world.steam_root().join("steamapps/common").join(name).join("version"), version);
    }
    (world, dir)
}

fn engine(world: &World) -> Engine {
    Engine::new(world.paths.clone(), world.settings.clone(), ReleaseClient::official().unwrap())
}

#[test]
fn proton_is_chosen_for_one_game_and_put_back() {
    let (world, _) = world();
    let (engine, game) = (engine(&world), world.game("Alpha"));
    let file = world.steam_root().join("config/config.vdf");
    let tool = || world.game("Alpha").launchers[0].tool.clone().map(|t| t.name);
    assert_eq!(engine.other_proton().as_deref(), Some("proton_hotfix"));

    world.process(50, "steam", &["steam"]);
    assert!(matches!(engine.choose_proton(&game, Some("proton_hotfix")), Err(Error::LauncherRunning(_))));
    assert_eq!(read(&file), CONFIG, "Steam is running");
    std::fs::remove_dir_all(world.paths.proc.join("50")).unwrap();

    engine.choose_proton(&game, Some("proton_hotfix")).unwrap();
    assert_eq!(tool().as_deref(), Some("Proton Hotfix"));
    let text = read(&file);
    assert!(text.contains("\"30\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"name\"\t\t\"proton_experimental\""), "{text}");
    assert_eq!(State::load(&world.paths).unwrap().protons["20"], None);

    // A second change does not hide what the user had first.
    engine.choose_proton(&game, Some("proton_experimental")).unwrap();
    assert_eq!(State::load(&world.paths).unwrap().protons["20"], None);
    engine.choose_proton(&game, None).unwrap();
    assert_eq!(tool(), None);
    assert!(State::load(&world.paths).unwrap().protons.is_empty());
}

#[test]
fn the_game_is_told_from_its_helpers() {
    let (world, dir) = world();
    let path = dir.join("Alpha.exe").display().to_string();
    world.process(60, "reaper", &["/x/reaper", "SteamLaunch", "AppId=20", "--", &path]);
    world.process(61, "steam.exe", &["c:\\windows\\system32\\steam.exe", &path]);
    let list = process::list(&world.paths.proc);
    assert!(process::running_game(&list, &dir).is_some() && process::game_process(&list, &dir).is_none());
    world.process(62, "Alpha.exe", &["S:\\common\\Alpha\\Alpha.exe", "-x"]);
    assert_eq!(process::game_process(&process::list(&world.paths.proc), &dir).unwrap().pid, 62);
}

#[test]
fn only_plain_app_ids_reach_the_command() {
    let (world, _) = world();
    let game = world.game("Alpha");
    assert_eq!(playable(&game).unwrap().app_id, "20");
    let command = anr_core::launchers::steam::play_command(&game, "20").unwrap();
    assert_eq!(command, ["steam", "-applaunch", "20"]);
    for bad in ["", "20 -x", "-shutdown", "2;ls"] {
        assert!(anr_core::launchers::steam::play_command(&game, bad).is_err(), "{bad:?}");
    }
}

/// Watches while `events` changes the mock processes: after so many milliseconds, a process appears or ends.
async fn watch(world: &World, dir: &std::path::Path, events: &[(u64, bool, &str)]) -> anr_core::Result<String> {
    let install = match optiscaler::detect(dir).unwrap() {
        Detected::Anr(install) => Some(install),
        _ => None,
    };
    let (engine, game) = (engine(world), world.game("Alpha"));
    let ms = std::time::Duration::from_millis;
    let limits = Watch { start: ms(1500), steady: ms(600), interval: ms(10) };
    let changes = async {
        for (n, (time, appears, args)) in events.iter().enumerate() {
            tokio::time::sleep(ms(*time)).await;
            let pid = 100 + u32::from(args.starts_with("S:"));
            if *appears {
                world.process(pid, "x", &args.split('|').collect::<Vec<_>>());
                write(&world.paths.proc.join(format!("{pid}/maps")), format!("7f /g/Alpha/dxgi.dll {n}\n"));
            } else {
                std::fs::remove_dir_all(world.paths.proc.join(pid.to_string())).unwrap();
            }
        }
    };
    let (result, ()) = tokio::join!(engine.watch_start(&game, dir, install.as_ref(), limits, &|_| ()), changes);
    result.map(|o| o.summary)
}

const HELPER: &str = "reaper|SteamLaunch|/g/Alpha/Alpha.exe";
const GAME: &str = "S:\\g\\Alpha\\Alpha.exe";

#[tokio::test]
async fn a_start_is_watched() {
    let (world, dir) = world();
    assert!(watch(&world, &dir, &[(50, true, HELPER), (50, true, GAME)]).await.unwrap().contains("without ANR"));
    std::fs::remove_dir_all(&world.paths.proc).unwrap();
    std::fs::create_dir_all(&world.paths.proc).unwrap();

    let ended = watch(&world, &dir, &[(50, true, HELPER), (50, true, GAME), (100, false, GAME)]).await.unwrap_err();
    assert!(matches!(&ended, Error::GameEnded(text) if text.contains("ANR is not installed")), "{ended}");
    let early = watch(&world, &dir, &[(50, true, HELPER), (100, false, HELPER)]).await.unwrap_err();
    assert!(matches!(&early, Error::GameEnded(text) if text.contains("before its window")), "{early}");
    let never = watch(&world, &dir, &[]).await.unwrap_err();
    assert!(matches!(never, Error::Refused(_)), "{never}");
}

#[tokio::test]
async fn a_crash_names_the_proton_build_that_was_really_used() {
    let (world, dir) = world();
    write(&dir.join("dxgi.dll"), common::package::OPTISCALER);
    write(&dir.join("OptiScaler.ini"), common::package::INI);
    let game = world.game("Alpha");
    let install = AnrInstall {
        kind: anr_core::package::Kind::Full,
        proxy: Some("dxgi.dll".into()),
        had_proxy: false,
        provider: dir.join("OptiScaler/custom/x"),
        provider_sha256: None,
    };
    let ms = std::time::Duration::from_millis;
    let limits = Watch { start: ms(1500), steady: ms(600), interval: ms(10) };
    let engine = engine(&world);
    let crash = async {
        world.process(100, "reaper", &HELPER.split('|').collect::<Vec<_>>());
        // Proton writes this when it starts, after the app has looked at the game.
        let data = world.steam_root().join("steamapps/compatdata/20");
        let proton = world.steam_root().join("steamapps/common/Proton - Experimental");
        write(&data.join("version"), "11.0-100\n");
        write(&data.join("config_info"), format!("11.0-100\n{}/files/lib/\n", proton.display()));
        world.process(101, "Alpha.exe", &[GAME]);
        tokio::time::sleep(ms(100)).await;
        std::fs::remove_dir_all(world.paths.proc.join("101")).unwrap();
    };
    let (result, ()) = tokio::join!(engine.watch_start(&game, &dir, Some(&install), limits, &|_| ()), crash);
    let error = result.unwrap_err();
    assert!(
        matches!(&error, Error::CrashingProton { build, replacement: Some(name) }
            if build == "experimental-11.0-20261221" && name == "proton_hotfix"),
        "{error}"
    );
}
