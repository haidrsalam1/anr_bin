//! Lists the games found on this machine and their compatibility. Reads only.
use anr_core::{compat, discovery, gpu, launchers, paths::Paths, settings::Settings};

fn main() {
    let paths = Paths::from_env().expect("no home directory");
    let settings = Settings::load(&paths).expect("settings");
    let adapters = launchers::adapters(&paths, &settings);
    let library = discovery::discover(&adapters, &settings);
    let gpus = gpu::detect(&paths);
    for game in &library.games {
        let shown =
            game.executable.as_ref().map(|e| e.strip_prefix(&game.install_dir).unwrap_or(e).display().to_string());
        println!(
            "{} [{}]\n    {}",
            game.name,
            game.launcher_names(),
            shown.unwrap_or(format!("? of {} candidates", game.candidates.len()))
        );
        for entry in &game.launchers {
            println!("    {}: {:?} {:?}", entry.kind, entry.tool.as_ref().map(|t| &t.name), entry.limitation);
        }
        println!("    {:#?}", compat::report(game, &gpus));
    }
    println!("{:#?}", library.warnings);
}
