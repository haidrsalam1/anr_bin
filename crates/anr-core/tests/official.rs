//! Runs the real packages from GitHub on mock games in a temporary directory. Needs the network:
//! `cargo test -p anr-core --test official -- --ignored`
#![cfg(unix)]
mod common;
use anr_core::engine::{Engine, InstallOptions, LaunchSetup};
use anr_core::optiscaler::{self, Detected};
use anr_core::package::Kind;
use anr_core::releases::ReleaseClient;
use common::*;

#[tokio::test]
#[ignore = "downloads from GitHub"]
async fn official_packages_install_and_uninstall_cleanly() {
    let world = World::new();
    world.steam(&[], &[("20", "A=1 %command%"), ("21", ""), ("22", "")]);
    let full = world.steam_game("20", "Alpha");
    let addon = world.steam_game("21", "Beta");
    let vulkan = world.steam_game("22", "Gamma");
    exe(&vulkan.join("Gamma.exe"), &["vulkan-1.dll"]);
    let client = ReleaseClient::official().unwrap();
    let engine = Engine::new(world.paths.clone(), world.settings.clone(), client);
    let release = engine.latest(true).await.unwrap();
    let options = InstallOptions::default();
    println!("release {}", release.version());

    let before = (snapshot(&full), read(&world.local_config()));
    let outcome = engine.install(&world.game("Alpha"), &release, &options, &|_| ()).await.unwrap();
    println!("{outcome:#?}");
    assert_eq!(engine.verify(&world.game("Alpha")).unwrap(), Vec::<String>::new());
    // The official DLL serves as the user's own OptiScaler for the addon test.
    for name in ["dxgi.dll", "OptiScaler.ini"] {
        std::fs::copy(full.join(name), addon.join(name)).unwrap();
    }
    engine.install(&world.game("Alpha"), &release, &options, &|_| ()).await.expect("reinstall");
    let other = InstallOptions { proxy: Some("version.dll".into()), ..Default::default() };
    engine.install(&world.game("Alpha"), &release, &other, &|_| ()).await.expect("another name");
    assert!(full.join("version.dll").exists() && !full.join("dxgi.dll").exists());
    assert_eq!(engine.verify(&world.game("Alpha")).unwrap(), Vec::<String>::new());
    engine.remove(&world.game("Alpha"), LaunchSetup::Automatic, &|_| ()).await.unwrap();
    assert!((snapshot(&full), read(&world.local_config())) == before, "removal must leave no trace");

    let before = snapshot(&addon);
    let outcome = engine.install(&world.game("Beta"), &release, &options, &|_| ()).await.unwrap();
    println!("{outcome:#?}");
    assert!(matches!(optiscaler::detect(&addon).unwrap(), Detected::Anr(a) if a.kind == Kind::Addon));
    assert_eq!(engine.verify(&world.game("Beta")).unwrap(), Vec::<String>::new());
    engine.remove(&world.game("Beta"), LaunchSetup::Automatic, &|_| ()).await.unwrap();
    let after = snapshot(&addon);
    assert_eq!(after.keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>());
    assert!(after == before, "the user's OptiScaler must be unchanged");

    engine.install(&world.game("Gamma"), &release, &options, &|_| ()).await.unwrap();
    assert!(vulkan.join("winmm.dll").exists(), "Vulkan games load it as winmm.dll");
    assert!(read(&world.local_config()).contains("winmm=n,b"));
    engine.remove(&world.game("Gamma"), LaunchSetup::Automatic, &|_| ()).await.unwrap();
}
