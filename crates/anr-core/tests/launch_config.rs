//! Changing launch settings: existing ones survive, and removal restores them.
#![cfg(unix)]
mod common;
use anr_core::launchers::{self, ConfigChange};
use anr_core::model::{Game, LauncherKind};
use anr_core::overrides::is_native_first;
use common::*;

fn plan(world: &World, game: &Game, add: bool) -> anr_core::Result<Option<ConfigChange>> {
    let entry = &game.launchers[0];
    launchers::plan(&*world.adapter(entry.kind), entry, "dxgi", add)
}

fn mode(world: &World, game: &Game) -> Option<String> {
    let entry = &game.launchers[0];
    launchers::override_mode(&*world.adapter(entry.kind), entry, "dxgi").unwrap()
}

/// Adds, checks, adds again, removes, and expects the original file.
fn round_trip(world: &World, name: &str) -> String {
    let game = world.game(name);
    let file = game.launchers[0].config_file.clone().unwrap();
    let before = file.exists().then(|| read(&file));
    let change = plan(world, &game, true).unwrap().expect("a change is needed");
    launchers::commit(&change).unwrap();
    let after = read(&file);
    assert!(mode(world, &game).is_some_and(|m| is_native_first(&m)));
    assert!(plan(world, &game, true).unwrap().is_none(), "adding twice must not change anything");
    assert!(launchers::revert(&change).unwrap());
    assert_eq!(file.exists().then(|| read(&file)), before);

    launchers::commit(&change).unwrap();
    launchers::commit(&plan(world, &game, false).unwrap().unwrap()).unwrap();
    assert!(mode(world, &game).is_none());
    if let Some(before) = before {
        assert_eq!(read(&file), before, "removal must restore the settings");
    }
    after
}

#[test]
fn steam_options_are_merged() {
    let world = World::new();
    let options =
        [("20", "A=1 mangohud %command% -vulkan"), ("21", r#"WINEDLLOVERRIDES="winmm=n,b" %command%"#), ("22", "")];
    world.steam(&[], &options);
    for (id, name) in [("20", "One"), ("21", "Two"), ("22", "Three")] {
        world.steam_game(id, name);
    }
    let after = round_trip(&world, "One");
    assert!(after.contains(r#""WINEDLLOVERRIDES=\"dxgi=n,b\" A=1 mangohud %command% -vulkan""#));
    assert!(
        after.contains("\"Permissions\"\t\t\"1\"") && after.contains(r#"\"winmm=n,b\" %command%"#),
        "others are kept"
    );
    assert!(round_trip(&world, "Two").contains(r#""WINEDLLOVERRIDES=\"winmm=n,b;dxgi=n,b\" %command%""#));
    assert!(round_trip(&world, "Three").contains(r#""WINEDLLOVERRIDES=\"dxgi=n,b\" %command%""#));
}

#[test]
fn steam_game_never_configured_before() {
    let world = World::new();
    world.steam(&[], &[]);
    world.steam_game("20", "Alpha");
    let game = world.game("Alpha");
    launchers::commit(&plan(&world, &game, true).unwrap().unwrap()).unwrap();
    assert_eq!(mode(&world, &game).as_deref(), Some("n,b"));
}

#[test]
fn steam_unsupported_options_and_formats_are_refused() {
    let world = World::new();
    world.steam(&[], &[("20", "/x/launch.sh # mangohud %command%"), ("21", r#"WINEDLLOVERRIDES="dxgi=b" %command%"#)]);
    world.steam_game("20", "Script");
    world.steam_game("21", "Conflict");
    let before = read(&world.local_config());
    assert!(plan(&world, &world.game("Script"), true).is_err());
    assert!(plan(&world, &world.game("Conflict"), true).is_err());
    assert_eq!(read(&world.local_config()), before);
    let game = world.game("Script");
    write(&world.local_config(), "\"SomethingElse\"\n{\n}\n");
    assert!(plan(&world, &game, true).is_err());
}

#[test]
fn lutris_overrides_keep_the_runner_level_ones() {
    let world = World::new();
    let dir = world.paths.home.join("Games/delta");
    exe(&dir.join("Delta.exe"), &[]);
    let yaml = format!("game:\n  exe: {}/Delta.exe\nsystem:\n  env:\n    A: '1'\n", dir.display());
    world.lutris(&[("Delta", "wine", &yaml)]);
    let after = round_trip(&world, "Delta");
    assert_eq!(after, format!("{yaml}wine:\n  overrides:\n    dxgi: 'n,b'\n"));

    write(&world.paths.data_home.join("lutris/runners/wine.yml"), "wine:\n  overrides:\n    d3d11: n\n");
    let game = world.game("Delta");
    launchers::commit(&plan(&world, &game, true).unwrap().unwrap()).unwrap();
    assert!(read(&world.lutris_config("Delta")).ends_with("    d3d11: 'n'\n    dxgi: 'n,b'\n"));
}

#[test]
fn heroic_environment_keeps_the_global_variables() {
    let world = World::new();
    world.heroic(r#"[{"key": "DXVK_HUD", "value": "fps"}]"#);
    world.heroic_epic("epic1", "Epsilon");
    let after = round_trip(&world, "Epsilon");
    assert!(after.contains("DXVK_HUD") && after.contains("\"dxgi=n,b\""), "{after}");
    let config = "{\n  \"epic1\": {\n    \"winePrefix\": \"/p\",\n    \"enviromentOptions\": [\n      {\n        \"key\": \"WINEDLLOVERRIDES\",\n        \"value\": \"winmm=n,b\"\n      }\n    ],\n    \"useGameMode\": true\n  },\n  \"version\": \"v0\",\n  \"explicit\": true\n}";
    write(&world.heroic_config("epic1"), config);
    assert_eq!(round_trip(&world, "Epsilon"), config.replace("winmm=n,b", "winmm=n,b;dxgi=n,b"));
    write(&world.heroic_config("epic1"), config.replace("v0", "v9"));
    assert!(plan(&world, &world.game("Epsilon"), true).is_err(), "unknown version");
}

#[test]
fn bottles_program_and_umu_environment() {
    let world = World::new();
    world.bottle("Gaming", "Theta");
    let after = round_trip(&world, "Theta");
    assert!(
        after.contains("            WINEDLLOVERRIDES: 'dxgi=n,b'\n")
            || after.contains("WINEDLLOVERRIDES: 'dxgi=n,b'\n")
    );
    assert!(after.contains("Creation_Date: '2025-11-08 01:34:00.1'\n"), "quoted dates stay strings");

    let umu = world.paths.home.join("Umu/Iota.exe");
    exe(&umu, &[]);
    let config =
        format!("schema_version: 1\nname: Iota\nexecutable: {}\nstate: ready\nenvironment:\n  A: b\n", umu.display());
    write(&world.bottles_root().join("umu/games/11/game.yml"), &config);
    assert_eq!(round_trip(&world, "Iota"), format!("{config}  WINEDLLOVERRIDES: 'dxgi=n,b'\n"));
}

#[test]
fn bottle_without_dxvk_is_a_limitation() {
    let world = World::new();
    world.bottle("Gaming", "Theta");
    let file = world.bottle_config("Gaming");
    write(&file, read(&file).replace("dxvk: true", "dxvk: false"));
    assert!(plan(&world, &world.game("Theta"), true).is_err());
}

#[test]
fn a_file_changed_meanwhile_is_not_overwritten() {
    let world = World::new();
    world.steam(&[], &[("20", "")]);
    world.steam_game("20", "Alpha");
    let change = plan(&world, &world.game("Alpha"), true).unwrap().unwrap();
    let other = read(&world.local_config()).replace("LastPlayed\"\t\t\"7", "LastPlayed\"\t\t\"8");
    write(&world.local_config(), &other);
    assert!(launchers::commit(&change).is_err());
    assert!(!launchers::revert(&change).unwrap());
    assert_eq!(read(&world.local_config()), other);
}

#[test]
fn running_launcher_is_recognised() {
    let world = World::new();
    world.process(10, "python3", &["/usr/bin/python3", "/usr/bin/lutris"]);
    world.process(11, "steam", &["/home/u/.local/share/Steam/ubuntu12_32/steam"]);
    let processes = anr_core::process::list(&world.paths.proc);
    let running = |kind| anr_core::process::is_running(&processes, world.adapter(kind).process_names());
    assert!(running(LauncherKind::Steam) && running(LauncherKind::Lutris));
    assert!(!running(LauncherKind::Heroic) && !running(LauncherKind::Bottles));
}

#[test]
fn steam_is_closed_with_its_own_command() {
    use anr_core::launchers::steam::quit_command;
    let world = World::new();
    world.steam(&[], &[("20", "")]);
    world.steam_game("20", "Alpha");
    let mut game = world.game("Alpha");
    assert_eq!(quit_command(&game), ["steam", "-shutdown"]);
    let flatpak = "/home/u/.var/app/com.valvesoftware.Steam/data/Steam/userdata/1/config/localconfig.vdf";
    game.launchers[0].config_file = Some(flatpak.into());
    assert_eq!(quit_command(&game), ["flatpak", "run", "com.valvesoftware.Steam", "-shutdown"]);
}
