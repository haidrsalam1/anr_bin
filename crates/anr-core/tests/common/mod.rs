//! A throw-away home directory with mock launchers. Nothing here touches the real one.
#![allow(dead_code, missing_docs, reason = "each test binary uses a part of these helpers")]

pub mod package;
pub mod server;

use anr_core::discovery::{self, Library};
use anr_core::launchers::{LauncherAdapter, adapters};
use anr_core::model::{Game, LauncherKind};
use anr_core::paths::Paths;
use anr_core::settings::Settings;
use std::fs;
use std::path::{Path, PathBuf};

pub const ACCOUNT: u64 = 42;

pub struct World {
    /// Deletes the directory at the end of the test.
    _dir: Option<tempfile::TempDir>,
    pub root: PathBuf,
    pub paths: Paths,
    pub settings: Settings,
}

pub fn write(path: &Path, content: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

pub fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// An executable that names `dlls`, large enough to be taken for a game.
pub fn exe(path: &Path, dlls: &[&str]) {
    let mut data = b"MZ".to_vec();
    for dll in dlls {
        data.extend(dll.bytes());
        data.push(0);
    }
    data.resize(2 << 20, 0);
    write(path, data);
}

impl World {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = anr_core::platform::canonicalize(dir.path()).unwrap();
        Self { _dir: Some(dir), ..Self::at(root) }
    }

    pub fn at(root: PathBuf) -> Self {
        let paths = Paths::isolated(&root);
        fs::create_dir_all(&paths.home).unwrap();
        fs::create_dir_all(&paths.proc).unwrap();
        Self { _dir: None, root, paths, settings: Settings::default() }
    }

    pub fn adapters(&self) -> Vec<Box<dyn LauncherAdapter>> {
        adapters(&self.paths, &self.settings)
    }

    pub fn discover(&self) -> Library {
        discovery::discover(&self.adapters(), &self.settings)
    }

    pub fn game(&self, name: &str) -> Game {
        let library = self.discover();
        library.games.iter().find(|g| g.name == name).unwrap_or_else(|| panic!("{name} not in {library:#?}")).clone()
    }

    pub fn adapter(&self, kind: LauncherKind) -> Box<dyn LauncherAdapter> {
        self.adapters().into_iter().find(|a| a.kind() == kind).unwrap()
    }

    pub fn process(&self, pid: u32, name: &str, args: &[&str]) {
        write(&self.paths.proc.join(format!("{pid}/comm")), format!("{name}\n"));
        write(&self.paths.proc.join(format!("{pid}/cmdline")), args.join("\0") + "\0");
    }

    // Steam

    pub fn steam_root(&self) -> PathBuf {
        self.paths.data_home.join("Steam")
    }

    pub fn local_config(&self) -> PathBuf {
        self.steam_root().join(format!("userdata/{ACCOUNT}/config/localconfig.vdf"))
    }

    /// Steam with these libraries besides its own, and launch options by app id.
    pub fn steam(&self, libraries: &[&Path], options: &[(&str, &str)]) {
        let root = self.steam_root();
        let mut index =
            format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n", root.display());
        for (n, library) in libraries.iter().enumerate() {
            index += &format!("\t\"{}\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n", n + 1, library.display());
        }
        write(&root.join("steamapps/libraryfolders.vdf"), index + "}\n");
        write(
            &root.join("config/config.vdf"),
            "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"CompatToolMapping\"\n\t\t\t\t{\n\t\t\t\t\t\"0\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"name\"\t\t\"proton_experimental\"\n\t\t\t\t\t}\n\t\t\t\t\t\"20\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"name\"\t\t\"GE-Proton11-18\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n",
        );
        let id = 76_561_197_960_265_728 + ACCOUNT;
        write(
            &root.join("config/loginusers.vdf"),
            format!(
                "\"users\"\n{{\n\t\"76561197960265729\"\n\t{{\n\t\t\"MostRecent\"\t\t\"0\"\n\t\t\"Timestamp\"\t\t\"9\"\n\t}}\n\t\"{id}\"\n\t{{\n\t\t\"MostRecent\"\t\t\"1\"\n\t\t\"Timestamp\"\t\t\"5\"\n\t}}\n}}\n"
            ),
        );
        write(&root.join("userdata/1/config/localconfig.vdf"), "\"UserLocalConfigStore\"\n{\n}\n");
        let mut config = "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n\t\t\"Permissions\"\t\t\"1\"\n\t}\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"Apps\"\n\t\t\t\t{\n".to_owned();
        for (app, option) in options {
            let option = option.replace('\\', "\\\\").replace('"', "\\\"");
            config += &format!(
                "\t\t\t\t\t\"{app}\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"LastPlayed\"\t\t\"7\"\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"{option}\"\n\t\t\t\t\t}}\n"
            );
        }
        write(&self.local_config(), config + "\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n");
    }

    pub fn steam_manifest(&self, library: &Path, app: &str, name: &str, folder: &str) {
        write(
            &library.join(format!("steamapps/appmanifest_{app}.acf")),
            format!(
                "\"AppState\"\n{{\n\t\"appid\"\t\t\"{app}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"{folder}\"\n}}\n"
            ),
        );
    }

    /// An installed DirectX 12 game in Steam's own library; returns its folder.
    pub fn steam_game(&self, app: &str, name: &str) -> PathBuf {
        let root = self.steam_root();
        self.steam_manifest(&root, app, name, name);
        let dir = root.join("steamapps/common").join(name);
        exe(&dir.join(format!("{name}.exe")), &["d3d12.dll", "dxgi.dll"]);
        dir
    }

    // Lutris

    #[cfg(unix)]
    pub fn lutris(&self, games: &[(&str, &str, &str)]) {
        let data = self.paths.data_home.join("lutris");
        fs::create_dir_all(data.join("games")).unwrap();
        let db = rusqlite::Connection::open(data.join("pga.db")).unwrap();
        db.execute_batch("CREATE TABLE games (id INTEGER PRIMARY KEY, name TEXT, slug TEXT, runner TEXT, directory TEXT, installed INTEGER, configpath TEXT);").unwrap();
        for (name, runner, yaml) in games {
            let slug = name.to_lowercase();
            let config = format!("{slug}-1");
            db.execute(
                "INSERT INTO games (name, slug, runner, directory, installed, configpath) VALUES (?1, ?2, ?3, NULL, 1, ?4)",
                [*name, &slug, *runner, &config],
            )
            .unwrap();
            write(&self.lutris_config(name), yaml);
        }
    }

    pub fn lutris_config(&self, name: &str) -> PathBuf {
        self.paths.data_home.join(format!("lutris/games/{}-1.yml", name.to_lowercase()))
    }

    // Heroic

    pub fn heroic_root(&self) -> PathBuf {
        self.paths.home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic")
    }

    pub fn heroic(&self, environment: &str) {
        write(
            &self.heroic_root().join("config.json"),
            format!(
                r#"{{"defaultSettings": {{"enviromentOptions": {environment}, "winePrefix": "~/Prefix", "wineVersion": {{"bin": "/x/proton", "name": "GE-Proton", "type": "proton"}}}}, "version": "v0"}}"#
            ),
        );
    }

    pub fn heroic_epic(&self, id: &str, title: &str) -> PathBuf {
        let dir = self.paths.home.join("Games/Heroic").join(title);
        exe(&dir.join("Bin/Game.exe"), &["d3d12.dll"]);
        write(
            &self.heroic_root().join("legendaryConfig/legendary/installed.json"),
            format!(
                r#"{{"{id}": {{"app_name": "{id}", "title": "{title}", "install_path": "{}", "executable": "bin\\game.exe", "platform": "Windows", "is_dlc": false}}}}"#,
                dir.display()
            ),
        );
        dir.join("Bin")
    }

    pub fn heroic_config(&self, id: &str) -> PathBuf {
        self.heroic_root().join(format!("GamesConfig/{id}.json"))
    }

    // Bottles

    pub fn bottles_root(&self) -> PathBuf {
        self.paths.home.join(".var/app/com.usebottles.bottles/data/bottles")
    }

    /// A bottle with one program; returns the program's folder.
    pub fn bottle(&self, name: &str, program: &str) -> PathBuf {
        let bottle = self.bottles_root().join("bottles").join(name);
        let dir = bottle.join("drive_c/Games").join(program);
        exe(&dir.join(format!("{program}.exe")), &["d3d12.dll"]);
        write(
            &bottle.join("bottle.yml"),
            format!(
                "Creation_Date: '2025-11-08 01:34:00.1'\nDLL_Overrides: {{}}\nEnvironment: Custom\nExternal_Programs:\n    a1b2:\n        arguments: ''\n        environment: {{}}\n        executable: {program}.exe\n        id: a1b2\n        name: {program}\n        path: C:\\Games\\{program}\\{program}.exe\nName: {name}\nParameters:\n    dxvk: true\nPath: {name}\nRunner: soda-9.0-1\n"
            ),
        );
        dir
    }

    pub fn bottle_config(&self, name: &str) -> PathBuf {
        self.bottles_root().join("bottles").join(name).join("bottle.yml")
    }
}

/// Every file below `dir` with its content, to compare states.
pub fn snapshot(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .map(|e| e.unwrap())
        .map(|e| {
            let content = if e.file_type().is_file() { fs::read(e.path()).unwrap() } else { vec![] };
            (e.path().strip_prefix(dir).unwrap().to_owned(), content)
        })
        .collect()
}
