//! Game discovery against mock launchers.
#![cfg(unix)]
mod common;
use anr_core::discovery;
use anr_core::model::{LauncherKind, ToolKind};
use anr_core::settings::ManualGame;
use common::*;
use std::os::unix::fs::symlink;

#[test]
fn steam_standard_installation() {
    let world = World::new();
    world.steam(&[], &[]);
    let dir = world.steam_game("20", "Alpha");
    world.steam_manifest(&world.steam_root(), "228980", "Steamworks Common Redistributables", "Shared");
    write(&world.steam_root().join("steamapps/common/Shared/x"), "");
    world.steam_manifest(&world.steam_root(), "99", "Some Runtime", "Runtime");
    write(&world.steam_root().join("steamapps/common/Runtime/toolmanifest.vdf"), "");
    write(&world.steam_root().join("steamapps/compatdata/20/pfx/x"), "");
    write(&world.steam_root().join("appcache/librarycache/20/abc/library_600x900.jpg"), "");

    let library = world.discover();
    assert_eq!(library.games.len(), 1, "{library:#?}");
    assert!(library.warnings.is_empty(), "{:?}", library.warnings);
    let game = &library.games[0];
    let entry = &game.launchers[0];
    assert_eq!((game.name.as_str(), entry.app_id.as_str()), ("Alpha", "20"));
    assert_eq!(game.exe_dir().unwrap(), dir);
    assert_eq!(entry.tool.as_ref().unwrap().name, "GE-Proton11-18");
    assert!(entry.prefix.as_ref().unwrap().ends_with("compatdata/20/pfx"));
    assert_eq!(entry.config_file.as_ref().unwrap(), &world.local_config(), "the signed-in account, not the other one");
    assert!(game.cover.is_some());
}

#[test]
fn steam_multiple_libraries_symlinks_and_missing_ones() {
    let world = World::new();
    let second = world.root.join("disk/SteamLibrary");
    let link = world.root.join("link");
    let gone = world.root.join("unmounted");
    world.steam(&[&second, &link, &gone], &[]);
    world.steam_game("20", "Alpha");
    world.steam_manifest(&second, "30", "Beta", "Beta");
    exe(&second.join("steamapps/common/Beta/Beta.exe"), &[]);
    world.steam_manifest(&second, "31", "Deleted", "Deleted");
    symlink(&second, &link).unwrap();
    std::fs::create_dir_all(world.paths.home.join(".steam")).unwrap();
    symlink(world.steam_root(), world.paths.home.join(".steam/steam")).unwrap();

    let library = world.discover();
    let names: Vec<_> = library.games.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Alpha", "Beta"], "links must not cause duplicates");
    assert_eq!(
        library.games[1].launchers[0].tool.as_ref().unwrap().name,
        "proton_experimental",
        "Steam's default tool"
    );
    assert_eq!(library.warnings.len(), 2, "{:?}", library.warnings);
    assert!(library.warnings.iter().any(|w| w.contains("unmounted")));
    assert!(library.warnings.iter().any(|w| w.contains("Deleted")));
}

#[test]
fn steam_custom_path() {
    let mut world = World::new();
    let custom = world.root.join("custom");
    world.steam_manifest(&custom, "40", "Gamma", "Gamma");
    exe(&custom.join("steamapps/common/Gamma/Gamma.exe"), &[]);
    assert!(world.discover().games.is_empty());
    world.settings.extra_steam_dirs = vec![custom, world.root.join("nothing")];
    let library = world.discover();
    assert_eq!(library.games.len(), 1);
    assert!(library.games[0].launchers[0].limitation.is_some(), "no account, so no automatic launch options");
    assert_eq!(library.warnings.len(), 1);
}

#[test]
fn native_linux_game_has_no_executable() {
    let world = World::new();
    world.steam(&[], &[]);
    world.steam_manifest(&world.steam_root(), "730", "Native", "Native");
    write(&world.steam_root().join("steamapps/common/Native/game.sh"), "");
    assert_eq!(world.game("Native").executable, None);
}

#[test]
fn damaged_files_are_reported_not_fatal() {
    let world = World::new();
    world.steam(&[], &[]);
    world.steam_game("20", "Alpha");
    write(&world.steam_root().join("steamapps/appmanifest_21.acf"), "\"AppState\" { \"appid\"");
    write(&world.paths.data_home.join("lutris/pga.db"), "not a database");
    write(&world.heroic_root().join("legendaryConfig/legendary/installed.json"), "{");
    write(&world.bottles_root().join("bottles/b/bottle.yml"), "a: [");
    let library = world.discover();
    assert_eq!(library.games.len(), 1);
    assert_eq!(library.warnings.len(), 4, "{:?}", library.warnings);
}

#[test]
fn lutris_games() {
    let world = World::new();
    let dir = world.paths.home.join("Games/delta");
    exe(&dir.join("Delta.exe"), &[]);
    let yaml = format!("game:\n  exe: {0}/Delta.exe\n  prefix: ~/prefix\nwine:\n  version: ge-proton\n", dir.display());
    world.lutris(&[
        ("Delta", "wine", &yaml),
        ("Native", "linux", ""),
        ("Gone", "wine", "game:\n  exe: /nowhere/x.exe\n"),
    ]);
    let library = world.discover();
    assert_eq!(library.games.len(), 1, "{library:#?}");
    let entry = &library.games[0].launchers[0];
    assert_eq!(entry.kind, LauncherKind::Lutris);
    assert_eq!(entry.prefix.as_ref().unwrap(), &world.paths.home.join("prefix"));
    assert_eq!(entry.tool.as_ref().unwrap().kind, ToolKind::Proton);
    assert!(library.warnings[0].contains("Gone"));
}

#[test]
fn heroic_games_of_all_stores() {
    let world = World::new();
    world.heroic("[]");
    let root = world.heroic_root();
    let epic = world.heroic_epic("epic1", "Epsilon");
    let gog = world.paths.home.join("GOG/Zeta");
    exe(&gog.join("bin/zeta.exe"), &[]);
    write(
        &gog.join("goggame-77.info"),
        r#"{"name": "Zeta", "playTasks": [{"path": "other.exe"}, {"isPrimary": true, "path": "bin\\Zeta.exe"}]}"#,
    );
    write(
        &root.join("gog_store/installed.json"),
        format!(
            r#"{{"installed": [{{"appName": "77", "platform": "windows", "install_path": "{}"}}, {{"appName": "78", "platform": "linux", "install_path": "/x"}}]}}"#,
            gog.display()
        ),
    );
    let amazon = world.paths.home.join("Amazon/Eta");
    exe(&amazon.join("Eta.exe"), &[]);
    write(&amazon.join("fuel.json"), r#"{"Main": {"Command": "eta.exe"}}"#);
    write(
        &root.join("nile_config/nile/installed.json"),
        format!(r#"[{{"id": "amzn1", "version": "1", "path": "{}"}}]"#, amazon.display()),
    );
    write(&root.join("store_cache/nile_library.json"), r#"{"library": [{"app_name": "amzn1", "title": "Eta"}]}"#);

    assert_eq!(world.discover().warnings, Vec::<String>::new());
    assert_eq!(world.game("Epsilon").exe_dir().unwrap(), epic);
    assert_eq!(world.game("Zeta").exe_dir().unwrap(), gog.join("bin"));
    let eta = world.game("Eta");
    assert_eq!(eta.exe_dir().unwrap(), amazon);
    assert_eq!(eta.launchers[0].tool.as_ref().unwrap().name, "GE-Proton", "from the global settings");
    assert_eq!(eta.launchers[0].prefix.as_ref().unwrap(), &world.paths.home.join("Prefix"));
}

#[test]
fn bottles_programs_and_umu_games() {
    let world = World::new();
    let dir = world.bottle("Gaming", "Theta");
    let umu = world.paths.home.join("Umu/Iota.exe");
    exe(&umu, &[]);
    for (id, state) in [("11", "ready"), ("12", "failed")] {
        write(
            &world.bottles_root().join(format!("umu/games/{id}/game.yml")),
            format!(
                "schema_version: 1\nname: Iota\nexecutable: {}\nprefix:\n  path: prefixes/{id}\nproton: GE-Proton\nstate: {state}\nenvironment: {{}}\n",
                umu.display()
            ),
        );
    }
    let library = world.discover();
    assert_eq!(library.games.len(), 2, "{library:#?}");
    assert_eq!(world.game("Theta").exe_dir().unwrap(), dir);
    assert_eq!(world.game("Theta").launchers[0].tool.as_ref().unwrap().kind, ToolKind::Wine);
    assert_eq!(world.game("Iota").launchers[0].app_id, "11");
}

#[test]
fn one_game_in_several_launchers_is_listed_once() {
    let mut world = World::new();
    world.steam(&[], &[]);
    let dir = world.steam_game("20", "Alpha");
    world.lutris(&[("alpha hd", "wine", &format!("game:\n  exe: {}/Alpha.exe\n", dir.display()))]);
    world.settings.manual_games = vec![ManualGame { name: "Again".into(), path: dir }];
    let library = world.discover();
    assert_eq!(library.games.len(), 1);
    let kinds: Vec<_> = library.games[0].launchers.iter().map(|l| l.kind).collect();
    assert_eq!(kinds, [LauncherKind::Steam, LauncherKind::Lutris]);
}

#[test]
fn manual_import_choice_of_executable_and_cache() {
    let mut world = World::new();
    let dir = world.root.join("Loose");
    exe(&dir.join("a/one.exe"), &[]);
    exe(&dir.join("b/two.exe"), &[]);
    let manual = discovery::check_manual(dir.clone()).unwrap();
    assert!(discovery::check_manual(world.paths.home.clone()).is_err(), "no game in there");
    world.settings.manual_games.push(manual);
    let game = world.game("Loose");
    assert_eq!((game.executable.clone(), game.candidates.len()), (None, 2));
    world.settings.executables.insert(game.id, dir.join("b/two.exe"));
    let library = world.discover();
    assert!(library.games[0].exe_dir().unwrap().ends_with("b"));

    discovery::save_cache(&world.paths, &library).unwrap();
    assert_eq!(discovery::load_cache(&world.paths).unwrap().games, library.games);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(discovery::load_cache(&world.paths).unwrap().games.is_empty());
}
