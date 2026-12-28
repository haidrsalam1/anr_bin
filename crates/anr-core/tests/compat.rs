//! Compatibility reports for mock games.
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
