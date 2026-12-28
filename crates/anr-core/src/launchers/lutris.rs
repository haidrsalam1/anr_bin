//! Lutris: the game database and the per-game YAML files.
//!
//! The override goes to `wine.overrides`. `system.env` would be the obvious place, but Lutris replaces
//! `WINEDLLOVERRIDES` from that environment with the value it builds from `wine.overrides`.
use super::{Found, FoundGame, LauncherAdapter, existing_dirs, tools_in};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::model::{CompatTool, LauncherEntry, LauncherKind};
use crate::overrides;
use crate::paths::Paths;
use crate::yaml_edit;
use rusqlite::{Connection, OpenFlags};
use serde_yaml_ng::Value;
use std::path::{Path, PathBuf};

/// The Lutris adapter.
pub struct Lutris {
    paths: Paths,
}

struct Row {
    name: String,
    slug: String,
    directory: String,
    config: String,
}

impl Lutris {
    /// Uses the given roots.
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    /// Data directory with its configuration directory.
    fn installs(&self) -> Vec<(PathBuf, PathBuf)> {
        let flatpak = self.paths.home.join(".var/app/net.lutris.Lutris");
        [
            (self.paths.data_home.join("lutris"), self.paths.config_home.join("lutris")),
            (flatpak.join("data/lutris"), flatpak.join("config/lutris")),
        ]
        .into_iter()
        // Lutris uses the old configuration directory only if it exists.
        .map(|(data, config)| (data.clone(), if config.is_dir() { config } else { data }))
        .filter(|(data, config)| data.join("pga.db").exists() || database_setting(config).is_some())
        .collect()
    }

    fn rows(database: &Path) -> Result<Vec<Row>> {
        let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        let mut query = db.prepare(
            "SELECT name, slug, directory, configpath FROM games WHERE installed = 1 AND runner = 'wine' ORDER BY id",
        )?;
        let rows = query.query_map([], |row| {
            let text = |n| row.get::<_, Option<String>>(n).map(Option::unwrap_or_default);
            Ok(Row { name: text(0)?, slug: text(1)?, directory: text(2)?, config: text(3)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn game(&self, data: &Path, config: &Path, row: Row) -> Result<FoundGame> {
        if row.config.is_empty() || row.config.contains('/') {
            return Err(Error::Refused(format!("Lutris: {} has no configuration", row.name)));
        }
        let file = config.join("games").join(format!("{}.yml", row.config));
        let doc = read(&file)?;
        let text = |doc: &Value, path: &[&str]| {
            yaml_edit::get(doc, path).and_then(Value::as_str).filter(|t| !t.is_empty()).map(String::from)
        };
        let directory = (!row.directory.is_empty()).then(|| self.paths.expand(&row.directory));
        let exe = text(&doc, &["game", "exe"]).map(|e| self.paths.expand(&e));
        let exe = match (exe, &directory) {
            (Some(exe), _) if exe.is_absolute() => Some(exe),
            (Some(exe), Some(dir)) => Some(dir.join(exe)),
            _ => None,
        };
        let install_dir = directory
            .filter(|d| d.is_dir())
            .or_else(|| exe.as_ref()?.parent().map(Into::into))
            .ok_or_else(|| Error::Refused(format!("Lutris: {} has neither a folder nor an executable", row.name)))?;
        if !install_dir.is_dir() {
            return Err(Error::Refused(format!(
                "Lutris: {}: {} is missing or not accessible",
                row.name,
                install_dir.display()
            )));
        }
        let runner = read(&runner_file(&file)).unwrap_or(Value::Null);
        let version = text(&doc, &["wine", "version"]).or_else(|| text(&runner, &["wine", "version"]));
        let cover = ["jpg", "png"]
            .iter()
            .flat_map(|ext| ["coverart", "banners"].map(|d| data.join(d).join(format!("{}.{ext}", row.slug))))
            .find(|p| p.exists());
        Ok(FoundGame {
            name: row.name,
            install_dir,
            executable: exe,
            cover,
            entry: LauncherEntry {
                kind: LauncherKind::Lutris,
                app_id: row.config,
                config_file: Some(file),
                prefix: text(&doc, &["game", "prefix"]).map(|p| self.paths.expand(&p)),
                tool: version.map(|v| CompatTool::from_name(&v, None)),
                limitation: None,
            },
        })
    }
}

fn read(file: &Path) -> Result<Value> {
    yaml_edit::parse(&fsutil::read_text(file)?).map_err(|e| Error::format(file, e))
}

/// `games/x.yml` belongs to `runners/wine.yml`.
fn runner_file(game_file: &Path) -> PathBuf {
    game_file.parent().and_then(Path::parent).unwrap_or(Path::new("/")).join("runners/wine.yml")
}

/// `pga_path` from `lutris.conf`.
fn database_setting(config: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(config.join("lutris.conf")).ok()?;
    let line = text.lines().find_map(|l| l.trim().strip_prefix("pga_path"))?;
    Some(line.trim_start().strip_prefix('=')?.trim().into()).filter(|p: &PathBuf| p.is_file())
}

/// Entries of a `wine.overrides` mapping.
fn override_map(doc: &Value) -> Vec<(String, String)> {
    let map = yaml_edit::get(doc, &["wine", "overrides"]).and_then(Value::as_mapping);
    map.into_iter()
        .flatten()
        .map(|(k, v)| (yaml_edit::key_text(k), v.as_str().unwrap_or_default().to_owned()))
        .collect()
}

fn as_value(map: &[(String, String)]) -> String {
    map.iter().map(|(dll, mode)| format!("{dll}={mode}")).collect::<Vec<_>>().join(";")
}

impl LauncherAdapter for Lutris {
    fn kind(&self) -> LauncherKind {
        LauncherKind::Lutris
    }

    fn detect(&self) -> Vec<PathBuf> {
        existing_dirs(self.installs().into_iter().map(|(data, _)| data))
    }

    fn discover(&self) -> Found {
        let mut found = Found::default();
        for (data, config) in self.installs() {
            let database = database_setting(&config).unwrap_or_else(|| data.join("pga.db"));
            match Self::rows(&database) {
                Ok(rows) => {
                    for row in rows {
                        match self.game(&data, &config, row) {
                            Ok(game) => found.games.push(game),
                            Err(e) => found.warn(e),
                        }
                    }
                }
                Err(e) => found.warn(e),
            }
        }
        found
    }

    fn tools(&self) -> Vec<CompatTool> {
        self.detect()
            .iter()
            .flat_map(|d| ["wine", "proton"].map(|k| d.join("runners").join(k)))
            .flat_map(|d| tools_in(&d, None))
            .collect()
    }

    fn process_names(&self) -> &'static [&'static str] {
        &["lutris"]
    }

    fn current(&self, file: &Path, text: &str, _: &str) -> Result<Option<String>> {
        let doc = yaml_edit::parse(text).map_err(|e| Error::format(file, e))?;
        let mut map = override_map(&doc);
        if map.is_empty() && runner_file(file).exists() {
            map = override_map(&read(&runner_file(file))?);
        }
        Ok((!map.is_empty()).then(|| as_value(&map)))
    }

    fn with_override(&self, file: &Path, text: &str, _: &str, dll: &str) -> Result<String> {
        let bad = |e| Error::format(file, e);
        let mut map = override_map(&yaml_edit::parse(text).map_err(bad)?);
        // A game's overrides replace the runner's as a whole, so those have to be repeated in the game's file.
        let inherited = if map.is_empty() && runner_file(file).exists() {
            override_map(&read(&runner_file(file))?)
        } else {
            vec![]
        };
        map.extend(inherited.iter().cloned());
        let value = as_value(&map);
        if overrides::merge(&value, dll)? == value {
            return Ok(text.into());
        }
        let mut text = text.to_owned();
        for (name, mode) in inherited.iter().map(|(d, m)| (d.as_str(), m.as_str())).chain([(dll, overrides::MODE)]) {
            text = yaml_edit::edit(&text, &["wine", "overrides", name], Some(mode)).map_err(bad)?;
        }
        Ok(text)
    }

    fn without_override(&self, file: &Path, text: &str, _: &str, dll: &str) -> Result<String> {
        let bad = |e| Error::format(file, e);
        let map = override_map(&yaml_edit::parse(text).map_err(bad)?);
        let ours = map.iter().find(|(name, mode)| {
            overrides::mode_of(&format!("{name}={mode}"), dll).is_some_and(|m| overrides::is_native_first(&m))
        });
        match ours {
            // An empty mapping would still hide the runner's overrides.
            Some(_) if map.len() == 1 => {
                let doc = yaml_edit::parse(text).map_err(bad)?;
                let alone = yaml_edit::get(&doc, &["wine"]).and_then(Value::as_mapping).is_some_and(|m| m.len() == 1);
                let path: &[&str] = if alone { &["wine"] } else { &["wine", "overrides"] };
                yaml_edit::edit(text, path, None).map_err(bad)
            }
            Some((name, _)) => yaml_edit::edit(text, &["wine", "overrides", name], None).map_err(bad),
            None => Ok(text.into()),
        }
    }
}
