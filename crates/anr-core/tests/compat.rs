//! Compatibility reports for mock games.
#![cfg(unix)]
mod common;
use anr_core::compat::{self, Report, State};
use anr_core::gpu::{Gpu, Support};
use anr_core::package::Kind;
use common::package::{INI, OPTISCALER};
use common::*;

fn gpu(support: Support) -> Vec<Gpu> {
    vec![Gpu { vendor: "NVIDIA".into(), model: "X".into(), driver: "1".into(), support }]
}

fn world() -> (World, std::path::PathBuf) {
    let world = World::new();
    world.steam(&[], &[("20", "")]);
    let dir = world.steam_game("20", "Alpha");
    exe(&dir.join("Alpha.exe"), &["d3d12.dll"]);
    (world, dir)
}

fn report(world: &World, support: Support) -> Report {
    compat::report(&world.game("Alpha"), &gpu(support))
}

#[test]
fn a_supported_game() {
    let (world, dir) = world();
    write(&dir.join("sl.dlss_g.dll"), "");
    let report = report(&world, Support::Listed);
    assert_eq!(
        (report.gpu.state, report.launcher.state, report.api.state),
        (State::Compatible, State::Compatible, State::Compatible)
    );
    assert_eq!((report.package, report.ready.state), (Some(Kind::Full), State::Compatible));
    assert!(!report.limitations.iter().any(|l| l.contains("No DLSS")), "{report:?}");
}

#[test]
fn the_graphics_card_decides() {
    let (world, _) = world();
    let unsupported = report(&world, Support::NotListed);
    assert_eq!((unsupported.state, unsupported.ready.state), (State::Unsupported, State::Unsupported));
    assert_eq!(report(&world, Support::Unknown).state, State::Unknown);
}

#[test]
fn missing_evidence_is_reported_as_such() {
    let (world, dir) = world();
    let without = report(&world, Support::Listed);
    assert_ne!(without.state, State::Compatible);
    assert!(without.limitations.iter().any(|l| l.contains("No DLSS")));
    exe(&dir.join("Alpha.exe"), &["d3d11.dll"]);
    assert_eq!(report(&world, Support::Listed).api.state, State::Unknown);
    write(&dir.join("EasyAntiCheat/EasyAntiCheat_x64.dll"), "");
    assert!(report(&world, Support::Listed).limitations.iter().any(|l| l.contains("Easy Anti-Cheat")));
}

#[test]
fn optiscaler_decides_the_package() {
    let (world, dir) = world();
    write(&dir.join("winmm.dll"), OPTISCALER);
    write(&dir.join("OptiScaler.ini"), INI);
    let addon = report(&world, Support::Listed);
    assert_eq!((addon.package, addon.ready.state), (Some(Kind::Addon), State::Compatible));
    std::fs::rename(dir.join("winmm.dll"), dir.join("other")).unwrap();
    let unclear = report(&world, Support::Listed);
    assert_eq!((unclear.package, unclear.ready.state), (None, State::Unknown));
}

#[test]
fn a_proton_build_that_crashes_is_named() {
    let (world, _) = world();
    let root = world.steam_root();
    std::fs::remove_file(root.join("config/config.vdf")).unwrap();
    let proton = root.join("steamapps/common/Proton - Experimental");
    write(&proton.join("proton"), "");
    write(&proton.join("version"), "1797844437 experimental-11.0-20261221-x86_64\n");
    let warned = |report: &Report| report.limitations.iter().any(|l| l.contains("experimental-11.0-20261221"));
    assert!(!warned(&report(&world, Support::Listed)), "the game's Proton version is not known yet");

    // Steam chose the version; the prefix says which one it was.
    let data = root.join("steamapps/compatdata/20");
    write(&data.join("version"), "11.0-100\n");
    write(&data.join("config_info"), format!("11.0-100\n{}/files/share/fonts/\n", proton.display()));
    let chosen = report(&world, Support::Listed);
    assert!(warned(&chosen) && chosen.tool.state == State::Partial, "{chosen:?}");

    // The user chose it.
    let map = |name: &str| {
        let text = format!(
            r#""InstallConfigStore" {{ "Software" {{ "Valve" {{ "Steam" {{ "CompatToolMapping" {{ "20" {{ "name" "{name}" }} }} }} }} }} }}"#
        );
        write(&root.join("config/config.vdf"), text);
    };
    map("proton_experimental");
    assert!(warned(&report(&world, Support::Listed)));

    // Another version, and an update of the same one.
    write(&root.join("steamapps/common/Proton Hotfix/proton"), "");
    write(&root.join("steamapps/common/Proton Hotfix/version"), "1 hotfix-20261207-2-x86_64\n");
    map("proton_hotfix");
    assert!(!warned(&report(&world, Support::Listed)));
    map("proton_experimental");
    write(&proton.join("version"), "1 experimental-11.0-20270110-x86_64\n");
    let updated = report(&world, Support::Listed);
    assert!(!warned(&updated) && updated.tool.state == State::Compatible, "{updated:?}");
}
