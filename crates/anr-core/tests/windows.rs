//! Runs the real packages from GitHub with Windows' own PowerShell on mock games in a temporary directory:
//! `cargo test -p anr-core --test windows -- --ignored`
#![cfg(windows)]
mod common;
use anr_core::Error;
use anr_core::engine::{Engine, InstallOptions, LaunchSetup};
use anr_core::optiscaler::{self, Detected};
use anr_core::package::Kind;
use anr_core::releases::ReleaseClient;
use anr_core::{compat, platform, process};
use common::*;
use std::path::Path;

fn world() -> World {
    let mut world = World::new();
    std::fs::create_dir_all(world.steam_root().join("steamapps")).unwrap();
    world.settings.extra_steam_dirs.push(world.steam_root());
    world
}

/// A program of Windows that does nothing for a while, under the name of a game.
struct Running(std::process::Child);

impl Running {
    fn start(exe: &Path) -> Self {
        let mut command = std::process::Command::new(exe);
        command.args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null());
        let child = command.spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        Self(child)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[test]
fn a_running_game_is_found_with_its_files() {
    let world = world();
    let dir = world.steam_game("20", "It's a game (تجربة)");
    let other = world.steam_game("21", "Other");
    let exe = dir.join("Run.exe");
    std::fs::copy("C:\\Windows\\System32\\PING.EXE", &exe).unwrap();
    std::fs::copy(&exe, other.join("Run.exe")).unwrap();
    assert_eq!(process::running_game(&process::list(&world.paths.proc), &dir), None);
    let running = Running::start(&exe);
    let list = process::list(&world.paths.proc);
    assert_eq!(process::running_game(&list, &dir).as_deref(), Some("run.exe"));
    assert_eq!(process::running_game(&list, &other), None, "a program of the same name in another folder");
    let game = process::game_process(&list, &dir).unwrap();
    assert_eq!(game.pid, running.0.id());
    let files = platform::loaded_files(&world.paths.proc, game.pid).unwrap();
    assert!(files.contains("/run.exe") && files.contains("/ntdll.dll"), "{files}");
}

#[test]
fn a_steam_game_needs_no_launch_setting() {
    let world = world();
    world.steam_game("20", "Alpha");
    let game = world.game("Alpha");
    let report = compat::report(&game, &[]);
    assert_eq!((report.launcher.state, report.tool.state), (compat::State::Compatible, compat::State::Compatible));
    assert_eq!(report.package, Some(Kind::Full));
    assert!(!game.install_dir.to_string_lossy().starts_with("\\\\?\\"), "{}", game.install_dir.display());
}

#[tokio::test]
#[ignore = "downloads from GitHub"]
async fn official_packages_install_repair_and_uninstall_cleanly() {
    let world = world();
    let name = "It's a game (تجربة)";
    let full = world.steam_game("20", name);
    let addon = world.steam_game("21", "Beta");
    let vulkan = world.steam_game("22", "Gamma");
    exe(&vulkan.join("Gamma.exe"), &["vulkan-1.dll"]);
    write(&full.join("OptiScaler.log"), "log");
    write(&full.join("mods/unrelated.txt"), "mod");
    let engine = Engine::new(world.paths.clone(), world.settings.clone(), ReleaseClient::official().unwrap());
    let release = engine.latest(true).await.unwrap();
    let options = InstallOptions::default();
    println!("release {}", release.version());
    let before = snapshot(&full);

    let file = full.join("Run.exe");
    std::fs::copy("C:\\Windows\\System32\\PING.EXE", &file).unwrap();
    let running = Running::start(&file);
    let refused = engine.install(&world.game(name), &release, &options, &|_| ()).await.unwrap_err();
    assert!(matches!(refused, Error::GameRunning(_)), "{refused}");
    drop(running);
    std::fs::remove_file(&file).unwrap();
    assert!(snapshot(&full) == before, "nothing may change while the game runs");

    let outcome = engine.install(&world.game(name), &release, &options, &|_| ()).await.unwrap();
    println!("{outcome:#?}");
    assert!(!outcome.notes.iter().any(|n| n.contains("WINEDLLOVERRIDES")));
    assert!(matches!(optiscaler::detect(&full).unwrap(), Detected::Anr(a) if a.proxy.as_deref() == Some("dxgi.dll")));
    assert_eq!(engine.verify(&world.game(name)).unwrap(), Vec::<String>::new());
    for file in ["dxgi.dll", "OptiScaler.ini"] {
        std::fs::copy(full.join(file), addon.join(file)).unwrap();
    }

    // Another program deletes a part of ANR.
    std::fs::remove_dir_all(full.join("OptiScaler")).unwrap();
    std::fs::remove_file(full.join("OptiScaler.ini")).unwrap();
    assert!(engine.damaged(&full));
    engine.install(&world.game(name), &release, &options, &|_| ()).await.expect("repair");
    let other = InstallOptions { proxy: Some("version.dll".into()), ..Default::default() };
    engine.install(&world.game(name), &release, &other, &|_| ()).await.expect("another name");
    assert!(full.join("version.dll").exists() && !full.join("dxgi.dll").exists());
    assert_eq!(engine.verify(&world.game(name)).unwrap(), Vec::<String>::new());

    // Back to the first recovery point, then to the installation, then the official way.
    let points = engine.recovery_points(&world.game(name));
    engine.restore(&world.game(name), points.last().unwrap().id, LaunchSetup::Automatic).unwrap();
    assert!(!full.join("version.dll").exists() && !full.join("OptiScaler").exists());
    let points = engine.recovery_points(&world.game(name));
    engine.restore(&world.game(name), points[0].id, LaunchSetup::Automatic).unwrap();
    assert_eq!(engine.verify(&world.game(name)).unwrap(), Vec::<String>::new());
    engine.remove(&world.game(name), LaunchSetup::Automatic, &|_| ()).await.unwrap();
    let mut wanted = before.clone();
    // The official uninstaller deletes OptiScaler's log.
    wanted.remove(Path::new("OptiScaler.log"));
    let mut after = snapshot(&full);
    after.remove(Path::new("OptiScaler.log"));
    assert_eq!(after.keys().collect::<Vec<_>>(), wanted.keys().collect::<Vec<_>>());
    assert!(after == wanted, "removal must leave no trace");

    let before = snapshot(&addon);
    engine.install(&world.game("Beta"), &release, &options, &|_| ()).await.unwrap();
    assert!(matches!(optiscaler::detect(&addon).unwrap(), Detected::Anr(a) if a.kind == Kind::Addon));
    assert_eq!(engine.verify(&world.game("Beta")).unwrap(), Vec::<String>::new());
    engine.remove(&world.game("Beta"), LaunchSetup::Automatic, &|_| ()).await.unwrap();
    assert!(snapshot(&addon) == before, "the user's OptiScaler must be unchanged");

    engine.install(&world.game("Gamma"), &release, &options, &|_| ()).await.unwrap();
    assert!(vulkan.join("winmm.dll").exists(), "Vulkan games load it as winmm.dll");
    engine.remove(&world.game("Gamma"), LaunchSetup::Automatic, &|_| ()).await.unwrap();
}
