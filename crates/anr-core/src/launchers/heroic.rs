//! Heroic: Epic, GOG and Amazon games, games added by hand, and the per-game settings.
use super::{Found, FoundGame, LauncherAdapter, existing_dirs, tools_in};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::model::{CompatTool, LauncherEntry, LauncherKind, ToolKind};
use crate::overrides::{self, VARIABLE};
use crate::paths::Paths;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Heroic's own spelling.
const ENVIRONMENT: &str = "enviromentOptions";

/// The Heroic adapter.
pub struct Heroic {
    paths: Paths,
}

struct Installed {
    id: String,
    title: Option<String>,
    dir: PathBuf,
    exe: Option<PathBuf>,
}

/// Titles and cover addresses by game id.
type Library = HashMap<String, (String, Option<String>)>;

impl Heroic {
    /// Uses the given roots.
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    fn library(root: &Path) -> Library {
        let mut library = Library::new();
        for store in ["legendary", "gog", "nile"] {
            let Ok(Some(doc)) = read(&root.join(format!("store_cache/{store}_library.json"))) else { continue };
            for game in doc.as_object().into_iter().flatten().filter_map(|(_, v)| v.as_array()).flatten() {
                if let (Some(id), Some(title)) = (text(game, "app_name"), text(game, "title")) {
                    library.insert(id.into(), (title.into(), text(game, "art_square").map(Into::into)));
                }
            }
        }
        library
    }

    fn epic(root: &Path) -> Result<Vec<Installed>> {
        let doc = read(&root.join("legendaryConfig/legendary/installed.json"))?;
        let games = doc.as_ref().and_then(Value::as_object).into_iter().flatten();
        Ok(games
            .filter(|(_, g)| g["is_dlc"] != true && is_windows(g))
            .filter_map(|(id, game)| {
                let dir = PathBuf::from(text(game, "install_path")?);
                let exe = text(game, "executable").and_then(|e| fsutil::resolve_windows(&dir, e));
                Some(Installed { id: id.clone(), title: text(game, "title").map(Into::into), dir, exe })
            })
            .collect())
    }

    fn gog(root: &Path) -> Result<Vec<Installed>> {
        let doc = read(&root.join("gog_store/installed.json"))?;
        let games = doc.as_ref().and_then(|d| d["installed"].as_array()).into_iter().flatten();
        Ok(games
            .filter(|g| g["is_dlc"] != true && is_windows(g))
            .filter_map(|game| {
                let id = text(game, "appName").or_else(|| text(game, "app_name"))?;
                let dir = PathBuf::from(text(game, "install_path")?);
                let info = read(&dir.join(format!("goggame-{id}.info"))).ok().flatten();
                let exe = info.as_ref().and_then(|info| {
                    let tasks = info["playTasks"].as_array()?;
                    let task = tasks.iter().find(|t| t["isPrimary"] == true).or(tasks.first())?;
                    fsutil::resolve_windows(&dir, text(task, "path")?)
                });
                let title = info.as_ref().and_then(|i| text(i, "name")).map(Into::into);
                Some(Installed { id: id.into(), title, dir, exe })
            })
            .collect())
    }

    fn amazon(root: &Path) -> Result<Vec<Installed>> {
        let doc = read(&root.join("nile_config/nile/installed.json"))?;
        Ok(doc
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|game| {
                let dir = PathBuf::from(text(game, "path")?);
                let fuel = read(&dir.join("fuel.json")).ok().flatten();
                let command = fuel.as_ref().and_then(|f| text(&f["Main"], "Command"));
                let exe = command.and_then(|c| fsutil::resolve_windows(&dir, c));
                Some(Installed { id: text(game, "id")?.into(), title: None, dir, exe })
            })
            .collect())
    }

    fn sideloaded(root: &Path) -> Result<Vec<Installed>> {
        let doc = read(&root.join("sideload_apps/library.json"))?;
        let games = doc.as_ref().and_then(|d| d["games"].as_array()).into_iter().flatten();
        Ok(games
            .filter(|g| g["is_installed"] != false && is_windows(&g["install"]))
            .filter_map(|game| {
                let exe = PathBuf::from(text(&game["install"], "executable")?);
                let dir = text(game, "folder_name").map(PathBuf::from).or_else(|| Some(exe.parent()?.into()))?;
                Some(Installed {
                    id: text(game, "app_name")?.into(),
                    title: text(game, "title").map(Into::into),
                    dir,
                    exe: Some(exe),
                })
            })
            .collect())
    }

    fn game(&self, root: &Path, library: &Library, defaults: &Value, game: Installed) -> Result<FoundGame> {
        let known = library.get(&game.id);
        let name = game.title.or_else(|| known.map(|k| k.0.clone())).unwrap_or_else(|| game.id.clone());
        if game.id.contains('/') || !game.dir.is_dir() {
            return Err(Error::Refused(format!("Heroic: {name}: {} is missing or not accessible", game.dir.display())));
        }
        let file = root.join("GamesConfig").join(format!("{}.json", game.id));
        let own = read(&file)?.map(|d| d[&game.id].clone()).unwrap_or(Value::Null);
        let setting = |key: &str| own.get(key).or_else(|| defaults.get(key));
        let tool = setting("wineVersion").and_then(|w| {
            let path = PathBuf::from(text(w, "bin")?);
            let kind = if text(w, "type") == Some("proton") { ToolKind::Proton } else { ToolKind::Wine };
            Some(CompatTool { name: text(w, "name")?.into(), kind, path: Some(path) })
        });
        let cover = known.and_then(|k| k.1.as_ref()).map(|url| cover(root, url)).filter(|p| p.exists());
        Ok(FoundGame {
            name,
            install_dir: game.dir,
            executable: game.exe,
            cover,
            entry: LauncherEntry {
                kind: LauncherKind::Heroic,
                app_id: game.id,
                config_file: Some(file),
                prefix: setting("winePrefix").and_then(Value::as_str).map(|p| self.paths.expand(p)),
                tool,
                limitation: None,
            },
        })
    }
}

/// Heroic stores images under the SHA-256 of their address.
fn cover(root: &Path, url: &str) -> PathBuf {
    root.join("images-cache").join(fsutil::sha256_bytes(url.as_bytes()))
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|t| !t.is_empty())
}

fn is_windows(game: &Value) -> bool {
    text(game, "platform").is_none_or(|p| p.to_lowercase().starts_with("win"))
}

/// Parses a JSON file; `None` if it does not exist or is empty.
fn read(file: &Path) -> Result<Option<Value>> {
    if !file.exists() {
        return Ok(None);
    }
    let content = fsutil::read_text(file)?;
    if content.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(content.trim_start_matches('\u{feff}')).map(Some).map_err(|e| Error::format(file, e))
}

/// The global default settings, next to `GamesConfig`.
fn defaults(game_file: &Path) -> Result<Value> {
    let root = game_file.parent().and_then(Path::parent).unwrap_or(Path::new("/"));
    Ok(read(&root.join("config.json"))?.map(|d| d["defaultSettings"].clone()).unwrap_or(Value::Null))
}

fn parse(file: &Path, content: &str) -> Result<Map<String, Value>> {
    if content.trim().is_empty() {
        return Ok(Map::new());
    }
    let doc: Map<String, Value> = serde_json::from_str(content).map_err(|e| Error::format(file, e))?;
    match doc.get("version") {
        Some(Value::String(v)) if v == "v0" || v == "v0.1" => Ok(doc),
        None => Ok(doc),
        other => Err(Error::format(file, format!("unknown version {other:?}"))),
    }
}

/// Environment list that applies to the game: its own, or the global one.
fn environment(file: &Path, doc: &Map<String, Value>, app_id: &str) -> Result<Vec<Value>> {
    let list = match doc.get(app_id).and_then(|g| g.get(ENVIRONMENT)) {
        Some(own) => own.clone(),
        None => defaults(file)?.get(ENVIRONMENT).cloned().unwrap_or(json!([])),
    };
    match list {
        Value::Array(list) if list.iter().all(|e| e["key"].is_string() && e["value"].is_string()) => Ok(list),
        _ => Err(Error::format(file, format!("{ENVIRONMENT} is not a list of variables"))),
    }
}

fn position(list: &[Value]) -> Option<usize> {
    list.iter().position(|e| e["key"].as_str().is_some_and(|k| k.eq_ignore_ascii_case(VARIABLE)))
}

fn store(file: &Path, mut doc: Map<String, Value>, app_id: &str, list: Vec<Value>) -> Result<String> {
    if doc.is_empty() {
        doc = Map::from_iter([
            (app_id.into(), json!({})),
            ("version".into(), json!("v0")),
            ("explicit".into(), json!(true)),
        ]);
    }
    let game = doc.entry(app_id).or_insert_with(|| json!({}));
    let game = game.as_object_mut().ok_or_else(|| Error::format(file, "the game's settings are not an object"))?;
    // An empty list would hide variables that are later set globally, so it is kept only where it hides some now.
    if list.is_empty() && defaults(file)?.get(ENVIRONMENT).and_then(Value::as_array).is_none_or(Vec::is_empty) {
        game.shift_remove(ENVIRONMENT);
    } else {
        game.insert(ENVIRONMENT.into(), Value::Array(list));
    }
    // Two spaces of indentation, as Heroic writes it.
    serde_json::to_string_pretty(&doc).map_err(|e| Error::format(file, e))
}

impl LauncherAdapter for Heroic {
    fn kind(&self) -> LauncherKind {
        LauncherKind::Heroic
    }

    fn detect(&self) -> Vec<PathBuf> {
        existing_dirs([
            self.paths.config_home.join("heroic"),
            self.paths.home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic"),
        ])
    }

    fn discover(&self) -> Found {
        let mut found = Found::default();
        for root in self.detect() {
            let library = Self::library(&root);
            let defaults = defaults(&root.join("GamesConfig/x.json")).unwrap_or(Value::Null);
            for games in [Self::epic(&root), Self::gog(&root), Self::amazon(&root), Self::sideloaded(&root)] {
                match games {
                    Ok(games) => {
                        for game in games {
                            match self.game(&root, &library, &defaults, game) {
                                Ok(game) => found.games.push(game),
                                Err(e) => found.warn(e),
                            }
                        }
                    }
                    Err(e) => found.warn(e),
                }
            }
        }
        found
    }

    fn tools(&self) -> Vec<CompatTool> {
        self.detect()
            .iter()
            .flat_map(|root| {
                [("wine", ToolKind::Wine), ("proton", ToolKind::Proton)].map(|(d, k)| (root.join("tools").join(d), k))
            })
            .flat_map(|(dir, kind)| tools_in(&dir, Some(kind)))
            .collect()
    }

    fn process_names(&self) -> &'static [&'static str] {
        &["heroic"]
    }

    fn current(&self, file: &Path, content: &str, app_id: &str) -> Result<Option<String>> {
        let list = environment(file, &parse(file, content)?, app_id)?;
        Ok(position(&list).and_then(|n| list[n]["value"].as_str().map(|v| v.trim_matches(['"', '\'']).to_owned())))
    }

    fn with_override(&self, file: &Path, content: &str, app_id: &str, dll: &str) -> Result<String> {
        let doc = parse(file, content)?;
        // The game's list replaces the global one, so start from whichever applies.
        let mut list = environment(file, &doc, app_id)?;
        let old = self.current(file, content, app_id)?.unwrap_or_default();
        let new = overrides::merge(&old, dll)?;
        if new == old {
            return Ok(content.into());
        }
        match position(&list) {
            Some(n) => list[n]["value"] = json!(new),
            None => list.push(json!({"key": VARIABLE, "value": new})),
        }
        store(file, doc, app_id, list)
    }

    fn without_override(&self, file: &Path, content: &str, app_id: &str, dll: &str) -> Result<String> {
        let doc = parse(file, content)?;
        if doc.get(app_id).and_then(|g| g.get(ENVIRONMENT)).is_none() {
            return Ok(content.into());
        }
        let mut list = environment(file, &doc, app_id)?;
        let old = self.current(file, content, app_id)?.unwrap_or_default();
        let new = overrides::remove(&old, dll);
        let Some(n) = position(&list).filter(|_| new != old) else { return Ok(content.into()) };
        if new.is_empty() {
            list.remove(n);
        } else {
            list[n]["value"] = json!(new);
        }
        store(file, doc, app_id, list)
    }
}
