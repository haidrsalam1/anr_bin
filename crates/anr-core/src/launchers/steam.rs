//! Steam: libraries, app manifests, compatibility tools and launch options.
use super::{ConfigChange, Found, FoundGame, LauncherAdapter, existing_dirs, subdirs};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::model::{CompatTool, Game, LauncherEntry, LauncherKind, ToolKind};
use crate::overrides;
use crate::paths::Paths;
use crate::platform::{DLL_OVERRIDES, same_path};
use crate::vdf::{self, Block};
use std::path::{Path, PathBuf};

const ID64_BASE: u64 = 76_561_197_960_265_728;
/// `StateFlags` bit of a fully installed app.
const INSTALLED: u64 = 4;
const APPS: [&str; 5] = ["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"];

const TOOLS: [&str; 5] = ["InstallConfigStore", "Software", "Valve", "Steam", "CompatToolMapping"];

fn is_flatpak(game: &Game) -> bool {
    let flatpak = |e: &LauncherEntry| {
        let mut parts = e.config_file.iter().flat_map(|f| f.components());
        e.kind == LauncherKind::Steam && parts.any(|c| c.as_os_str() == "com.valvesoftware.Steam")
    };
    game.launchers.iter().any(flatpak)
}

/// The command that asks the Steam that `game` belongs to to close, as documented by Valve.
pub fn quit_command(game: &Game) -> &'static [&'static str] {
    if is_flatpak(game) { &["flatpak", "run", "com.valvesoftware.Steam", "-shutdown"] } else { &["steam", "-shutdown"] }
}

/// The command that starts a game, also if Steam is closed.
pub fn play_command(game: &Game, app_id: &str) -> Result<Vec<String>> {
    if app_id.is_empty() || !app_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Refused(format!("{app_id:?} is not a Steam app id")));
    }
    if cfg!(windows) {
        // Steam registers this address; Windows starts it if it is closed.
        let address = format!("steam://rungameid/{app_id}");
        return Ok(vec!["rundll32.exe".into(), "url.dll,FileProtocolHandler".into(), address]);
    }
    let steam: &[&str] = if is_flatpak(game) { &["flatpak", "run", "com.valvesoftware.Steam"] } else { &["steam"] };
    Ok(steam.iter().copied().chain(["-applaunch", app_id]).map(Into::into).collect())
}

/// Steam's name for a tool, as it stands in its settings.
pub fn config_name(tool: &CompatTool) -> String {
    let own = tool.path.as_ref().and_then(|p| p.parent()).is_some_and(|dir| dir.ends_with("steamapps/common"));
    if own { internal_name(&tool.name) } else { tool.name.clone() }
}

/// The change that makes Steam run one game with the tool `name`, or with its own choice for `None`. Also returns the
/// tool that is set now.
pub fn plan_tool(entry: &LauncherEntry, name: Option<&str>) -> Result<(ConfigChange, Option<String>)> {
    // From `userdata/<account>/config/localconfig.vdf`.
    let root = entry.config_file.as_ref().and_then(|f| f.ancestors().nth(4));
    let root = root.ok_or_else(|| Error::ConfigUnsupported("Steam's folder is not known".into()))?;
    let file = root.join("config/config.vdf");
    let before = fsutil::read_text(&file)?;
    let doc = vdf::parse(&before).map_err(|e| Error::format(&file, e))?;
    if doc.block(&TOOLS[..4]).is_none() {
        return Err(Error::format(&file, "it does not look like Steam's settings"));
    }
    let current = |doc: &Block| {
        let name = doc.block(&TOOLS).and_then(|map| map.text(&[&entry.app_id, "name"]));
        name.filter(|n| !n.is_empty()).map(str::to_owned)
    };
    let old = current(&doc);
    // Steam itself writes these three; an empty name is its way to say "no choice".
    let mut after = before.clone();
    let priority = if name.is_some() { "250" } else { "0" };
    for (key, value) in [("name", name.unwrap_or("")), ("config", ""), ("priority", priority)] {
        let path = [&TOOLS[..], &[&entry.app_id, key]].concat();
        after = vdf::edit(&after, &path, Some(value)).map_err(|e| Error::format(&file, e))?;
    }
    let result = vdf::parse(&after).map_err(|e| Error::format(&file, e))?;
    if current(&result).as_deref() != name {
        return Err(Error::Verification("Steam's settings would not hold the Proton version".into()));
    }
    Ok((ConfigChange { file, before: Some(before), after }, old))
}

/// The Steam adapter.
pub struct Steam {
    paths: Paths,
    extra: Vec<PathBuf>,
}

impl Steam {
    /// `extra` are further Steam or library directories.
    pub fn new(paths: Paths, extra: Vec<PathBuf>) -> Self {
        Self { paths, extra }
    }

    fn read(path: &Path) -> Result<Block> {
        vdf::parse(&fsutil::read_text(path)?).map_err(|e| Error::format(path, e))
    }

    fn libraries(root: &Path, found: &mut Found) -> Vec<PathBuf> {
        let mut dirs = vec![root.to_path_buf()];
        let index = root.join("steamapps/libraryfolders.vdf");
        if index.exists() {
            match Self::read(&index) {
                Ok(doc) => {
                    for (_, folder) in doc.block(&["libraryfolders"]).into_iter().flat_map(Block::blocks) {
                        let Some(path) = folder.text(&["path"]).map(PathBuf::from) else { continue };
                        if path.join("steamapps").is_dir() {
                            dirs.push(path);
                        } else {
                            found.warn(format!("Steam library {} is missing or not accessible", path.display()));
                        }
                    }
                }
                Err(e) => found.warn(e),
            }
        }
        existing_dirs(dirs)
    }

    /// `localconfig.vdf` of the account that is signed in, or why it is unclear.
    fn local_config(root: &Path) -> Result<PathBuf, String> {
        let file = |account: &str| root.join("userdata").join(account).join("config/localconfig.vdf");
        let logins = root.join("config/loginusers.vdf");
        if logins.exists() {
            let doc = Self::read(&logins).map_err(|e| e.to_string())?;
            let number = |b: &Block, key| b.text(&[key]).and_then(|t| t.parse::<u64>().ok()).unwrap_or(0);
            let user = doc
                .block(&["users"])
                .into_iter()
                .flat_map(Block::blocks)
                .filter_map(|(id, user)| Some((id.parse::<u64>().ok()?.checked_sub(ID64_BASE)?, user)))
                .max_by_key(|(_, user)| (number(user, "MostRecent"), number(user, "Timestamp")));
            if let Some((account, _)) = user {
                let config = file(&account.to_string());
                return if config.exists() {
                    Ok(config)
                } else {
                    Err("the signed-in Steam account has no settings yet; start Steam once".into())
                };
            }
        }
        let mut configs = subdirs(&root.join("userdata"))
            .into_iter()
            .filter(|d| d.file_name().is_some_and(|n| n.to_string_lossy().parse::<u64>().is_ok_and(|n| n > 0)))
            .map(|d| d.join("config/localconfig.vdf"))
            .filter(|f| f.exists());
        match (configs.next(), configs.next()) {
            (Some(config), None) => Ok(config),
            (None, _) => Err("Steam has no user settings yet; sign in to Steam once".into()),
            _ => Err("several Steam accounts exist and it is not clear which one is used".into()),
        }
    }

    fn tool(root: &Path, library: &Path, app_id: &str, tools: &[CompatTool]) -> Option<CompatTool> {
        let mapping = Self::read(&root.join("config/config.vdf")).ok();
        let selected = mapping.as_ref().and_then(|doc| {
            let map = doc.block(&["InstallConfigStore", "Software", "Valve", "Steam", "CompatToolMapping"])?;
            [app_id, "0"].iter().find_map(|id| map.text(&[id, "name"]).filter(|n| !n.is_empty()))
        });
        if let Some(name) = selected {
            let known = tools.iter().find(|t| t.name == name || internal_name(&t.name) == name);
            return Some(known.cloned().unwrap_or_else(|| CompatTool::from_name(name, None)));
        }
        let data = library.join("steamapps/compatdata").join(app_id);
        let version = std::fs::read_to_string(data.join("version")).ok()?;
        Some(CompatTool {
            name: format!("Proton {} (chosen by Steam)", version.trim()),
            kind: ToolKind::Proton,
            path: Self::last_used(&data),
        })
    }

    /// Folder of the Proton version that last set up a prefix. Proton lists files of its own in `config_info`.
    fn last_used(data: &Path) -> Option<PathBuf> {
        let info = std::fs::read_to_string(data.join("config_info")).ok()?;
        info.lines()
            .filter(|line| line.starts_with('/'))
            .find_map(|line| Path::new(line).ancestors().find(|dir| dir.join("proton").is_file()).map(Into::into))
    }

    fn cover(root: &Path, app_id: &str) -> Option<PathBuf> {
        let cache = root.join("appcache/librarycache");
        let old = cache.join(format!("{app_id}_library_600x900.jpg"));
        if old.exists() {
            return Some(old);
        }
        let dir = cache.join(app_id);
        ["library_600x900.jpg", "library_capsule.jpg", "header.jpg", "library_header.jpg"].iter().find_map(|name| {
            std::iter::once(dir.clone()).chain(subdirs(&dir)).map(|d| d.join(name)).find(|p| p.exists())
        })
    }

    fn game(root: &Path, library: &Path, manifest: &Path, tools: &[CompatTool]) -> Result<Option<FoundGame>> {
        let doc = Self::read(manifest)?;
        let text = |key| doc.text(&["AppState", key]).ok_or_else(|| Error::format(manifest, format!("no {key}")));
        let (app_id, name, folder) = (text("appid")?, text("name")?, text("installdir")?);
        let flags: u64 = text("StateFlags")?.parse().map_err(|e| Error::format(manifest, e))?;
        if flags & INSTALLED == 0 || folder.contains(['/', '\\', ':']) || folder == ".." {
            return Ok(None);
        }
        let install_dir = library.join("steamapps/common").join(folder);
        if !install_dir.is_dir() {
            return Err(Error::Refused(format!("{name}: {} is missing or not accessible", install_dir.display())));
        }
        // Proton, the Steam runtimes and shared redistributables are not games.
        if install_dir.join("toolmanifest.vdf").exists() || app_id == "228980" || name.starts_with("Proton ") {
            return Ok(None);
        }
        let prefix = library.join("steamapps/compatdata").join(app_id).join("pfx");
        // On Windows nothing has to be changed in Steam's settings.
        let config = if DLL_OVERRIDES { Self::local_config(root) } else { Ok(root.join("config/config.vdf")) };
        Ok(Some(FoundGame {
            name: name.into(),
            install_dir,
            executable: None,
            cover: Self::cover(root, app_id),
            entry: LauncherEntry {
                kind: LauncherKind::Steam,
                app_id: app_id.into(),
                limitation: config.as_ref().err().cloned(),
                config_file: config.ok(),
                prefix: prefix.is_dir().then_some(prefix),
                tool: Self::tool(root, library, app_id, tools),
            },
        }))
    }

    fn options<'a>(doc: &'a Block, app_id: &str) -> Option<&'a str> {
        doc.block(&APPS)?.text(&[app_id, "LaunchOptions"])
    }

    fn change(&self, file: &Path, text: &str, app_id: &str, change: impl Fn(&str) -> Result<String>) -> Result<String> {
        let doc = vdf::parse(text).map_err(|e| Error::format(file, e))?;
        if doc.block(&APPS[..4]).is_none() {
            return Err(Error::format(file, "it does not look like Steam's user settings"));
        }
        let old = Self::options(&doc, app_id).unwrap_or("");
        let new = change(old)?;
        if new == old {
            return Ok(text.into());
        }
        let mut path = APPS.to_vec();
        path.extend([app_id, "LaunchOptions"]);
        vdf::edit(text, &path, Some(&new)).map_err(|e| Error::format(file, e))
    }
}

/// Steam's internal name of a Proton version, from its folder name: `Proton - Experimental`, `Proton 9.0 (Beta)`.
fn internal_name(folder: &str) -> String {
    folder.to_lowercase().replace(" (beta)", "").replace(" - ", "_").trim_end_matches(".0").replace(' ', "_")
}

impl LauncherAdapter for Steam {
    fn kind(&self) -> LauncherKind {
        LauncherKind::Steam
    }

    fn detect(&self) -> Vec<PathBuf> {
        #[cfg(windows)]
        let standard = crate::platform::steam_dirs();
        #[cfg(not(windows))]
        let home = &self.paths.home;
        #[cfg(not(windows))]
        let standard = [
            self.paths.data_home.join("Steam"),
            home.join(".steam/steam"),
            home.join(".steam/root"),
            home.join(".local/share/Steam"),
            home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
            home.join(".var/app/com.valvesoftware.Steam/data/Steam"),
            home.join("snap/steam/common/.local/share/Steam"),
        ];
        existing_dirs(standard.into_iter().chain(self.extra.iter().cloned()))
            .into_iter()
            .filter(|d| d.join("steamapps").is_dir())
            .collect()
    }

    fn discover(&self) -> Found {
        let mut found = Found::default();
        for dir in self.extra.iter().filter(|d| !d.join("steamapps").is_dir()) {
            found.warn(format!("{} is not a Steam folder or is not accessible", dir.display()));
        }
        let tools = self.tools();
        let mut seen: Vec<PathBuf> = vec![];
        for root in self.detect() {
            for library in Self::libraries(&root, &mut found) {
                if seen.iter().any(|s| same_path(s, &library)) {
                    continue;
                }
                let apps = library.join("steamapps");
                let entries = match std::fs::read_dir(&apps) {
                    Ok(entries) => entries,
                    Err(e) => {
                        found.warn(format!("cannot read {}: {e}", apps.display()));
                        continue;
                    }
                };
                let mut manifests: Vec<_> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        let name = p.file_name().unwrap_or_default().to_string_lossy();
                        name.starts_with("appmanifest_") && name.ends_with(".acf")
                    })
                    .collect();
                manifests.sort();
                for manifest in manifests {
                    match Self::game(&root, &library, &manifest, &tools) {
                        Ok(game) => found.games.extend(game),
                        Err(e) => found.warn(e),
                    }
                }
                seen.push(library);
            }
        }
        found
    }

    fn tools(&self) -> Vec<CompatTool> {
        let mut tools = vec![];
        let mut folders = vec![self.paths.usr_share.join("steam/compatibilitytools.d")];
        for root in self.detect() {
            folders.push(root.join("compatibilitytools.d"));
            for library in Self::libraries(&root, &mut Found::default()) {
                for dir in subdirs(&library.join("steamapps/common")) {
                    let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    if name.starts_with("Proton") && dir.join("proton").exists() {
                        tools.push(CompatTool { name, kind: ToolKind::Proton, path: Some(dir) });
                    }
                }
            }
        }
        for dir in folders.iter().flat_map(|f| subdirs(f)) {
            let Ok(doc) = Self::read(&dir.join("compatibilitytool.vdf")) else { continue };
            for (name, _) in doc.block(&["compatibilitytools", "compat_tools"]).into_iter().flat_map(Block::blocks) {
                tools.push(CompatTool { name: name.into(), kind: ToolKind::Proton, path: Some(dir.clone()) });
            }
        }
        let mut unique: Vec<CompatTool> = vec![];
        for tool in tools {
            if !unique.iter().any(|t| t.name == tool.name) {
                unique.push(tool);
            }
        }
        unique
    }

    fn process_names(&self) -> &'static [&'static str] {
        &["steam", "steamwebhelper"]
    }

    fn current(&self, file: &Path, text: &str, app_id: &str) -> Result<Option<String>> {
        let doc = vdf::parse(text).map_err(|e| Error::format(file, e))?;
        overrides::value_in_options(Self::options(&doc, app_id).unwrap_or(""))
    }

    fn with_override(&self, file: &Path, text: &str, app_id: &str, dll: &str) -> Result<String> {
        self.change(file, text, app_id, |old| overrides::merge_options(old, dll))
    }

    fn without_override(&self, file: &Path, text: &str, app_id: &str, dll: &str) -> Result<String> {
        self.change(file, text, app_id, |old| overrides::remove_options(old, dll))
    }
}
