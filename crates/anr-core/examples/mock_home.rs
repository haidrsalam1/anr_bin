//! Creates a home directory with mock launchers and games, to try the app without touching real games:
//! `cargo run -p anr-core --example mock_home -- /tmp/mock`
#[path = "../tests/common/mod.rs"]
mod common;
use common::*;

fn main() {
    let root = std::path::PathBuf::from(std::env::args().nth(1).expect("give a new directory"));
    std::fs::create_dir(&root).expect("the directory must not exist yet");
    let world = World::at(root.canonicalize().unwrap());
    world.steam(&[], &[("20", "mangohud %command%"), ("21", ""), ("22", "")]);
    let alpha = world.steam_game("20", "Alpha Strike");
    exe(&alpha.join("Alpha Strike.exe"), &["d3d12.dll"]);
    write(&alpha.join("nvngx_dlssg.dll"), "");
    let beta = world.steam_game("21", "Beta Racing");
    exe(&beta.join("Beta Racing.exe"), &["d3d12.dll", "vulkan-1.dll"]);
    write(&beta.join("winmm.dll"), package::OPTISCALER);
    write(&beta.join("OptiScaler.ini"), package::INI);
    let gamma = world.steam_game("22", "Gamma Online");
    write(&gamma.join("EasyAntiCheat/EasyAntiCheat_x64.dll"), "");
    world.heroic("[]");
    world.heroic_epic("epic1", "Epsilon");
    world.bottle("Gaming", "Theta");
    let p = &world.paths;
    println!(
        "HOME={} XDG_CONFIG_HOME={} XDG_DATA_HOME={} XDG_CACHE_HOME={}",
        p.home.display(),
        p.config_home.display(),
        p.data_home.display(),
        p.cache_home.display()
    );
}
