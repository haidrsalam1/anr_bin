//! Bottles: programs registered in a bottle, and games of the umu library added in Bottles 67.
use super::{Found, FoundGame, LauncherAdapter, existing_dirs, subdirs, tools_in};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::model::{CompatTool, LauncherEntry, LauncherKind, ToolKind};
use crate::overrides::{self, VARIABLE};
use crate::paths::Paths;
use crate::yaml_edit;
use serde_yaml_ng::Value;
use std::path::{Path, PathBuf};

const PROGRAMS: &str = "External_Programs";
/// File name of a umu game's settings.
const UMU_FILE: &str = "game.yml";

/// The Bottles adapter.
pub struct Bottles {
    paths: Paths,
}

impl Bottles {
    /// Uses the given roots.
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    fn bottle_dirs(root: &Path, found: &mut Found) -> Vec<PathBuf> {
        let mut parents = vec![root.join("bottles")];
        let data = root.join("data.yml");
        if data.exists() {
            match read(&data) {
                Ok(doc) => {
                    let custom = yaml_edit::get(&doc, &["custom_bottles_path"]).and_then(Value::as_str);
                    if let Some(custom) = custom.filter(|c| !c.is_empty()).map(PathBuf::from) {
                        if custom.is_dir() {
                            parents.push(custom);
                        } else {
                            found.warn(format!("Bottles folder {} is missing or not accessible", custom.display()));
                        }
                    }
                }
                Err(e) => found.warn(e),
            }
        }
        let dirs = parents.iter().flat_map(|p| subdirs(p)).filter(|d| d.join("bottle.yml").exists());
        existing_dirs(dirs)
    }

    fn programs(bottle: &Path, found: &mut Found) -> Result<()> {
        let file = bottle.join("bottle.yml");
        let doc = read(&file)?;
        let text = |path: &[&str]| yaml_edit::get(&doc, path).and_then(Value::as_str).filter(|t| !t.is_empty());
        // These bottles only mirror Steam's own prefixes.
        if text(&["Environment"]) == Some("Steam") {
            return Ok(());
        }
        let limitation = (yaml_edit::get(&doc, &["Parameters", "dxvk"]) == Some(&Value::Bool(false)))
            .then(|| "DXVK is off in this bottle, which makes Bottles block ANR's DLL. Turn DXVK on".to_owned());
        let programs = yaml_edit::get(&doc, &[PROGRAMS]).and_then(Value::as_mapping);
        for (key, program) in programs.into_iter().flatten() {
            if yaml_edit::get(program, &["removed"]) == Some(&Value::Bool(true)) {
                continue;
            }
            let field = |name| yaml_edit::get(program, &[name]).and_then(Value::as_str).filter(|t| !t.is_empty());
            let name = field("name").or(field("executable")).unwrap_or("Unnamed program");
            let Some(exe) = field("path").and_then(|p| host_path(bottle, p)).filter(|p| p.is_file()) else {
                found.warn(format!("Bottles: {name}: the executable is missing or not accessible"));
                continue;
            };
            let Some(dir) = exe.parent().map(Path::to_path_buf) else { continue };
            found.games.push(FoundGame {
                name: name.into(),
                install_dir: dir,
                executable: Some(exe),
                cover: None,
                entry: LauncherEntry {
                    kind: LauncherKind::Bottles,
                    app_id: yaml_edit::key_text(key),
                    config_file: Some(file.clone()),
                    prefix: Some(bottle.into()),
                    tool: text(&["Runner"]).map(|r| CompatTool::from_name(r, None)),
                    limitation: limitation.clone(),
                },
            });
        }
        Ok(())
    }

    fn umu_game(root: &Path, dir: &Path) -> Result<Option<FoundGame>> {
        let file = dir.join(UMU_FILE);
        let doc = read(&file)?;
        if yaml_edit::get(&doc, &["schema_version"]).and_then(Value::as_u64) != Some(1) {
            return Err(Error::format(&file, "unknown schema version"));
        }
        let text = |path: &[&str]| yaml_edit::get(&doc, path).and_then(Value::as_str).filter(|t| !t.is_empty());
        if text(&["state"]) != Some("ready") {
            return Ok(None);
        }
        let exe = PathBuf::from(text(&["executable"]).ok_or_else(|| Error::format(&file, "no executable"))?);
        let name = text(&["name"]).unwrap_or("Unnamed game");
        let folder = exe.parent().filter(|_| exe.is_file());
        let Some(install_dir) = folder.map(Path::to_path_buf) else {
            return Err(Error::Refused(format!("Bottles: {name}: {} is missing or not accessible", exe.display())));
        };
        let id = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(Some(FoundGame {
            name: name.into(),
            install_dir,
            executable: Some(exe),
            cover: None,
            entry: LauncherEntry {
                kind: LauncherKind::Bottles,
                app_id: id,
                config_file: Some(file.clone()),
                prefix: text(&["prefix", "path"]).map(|p| root.join("umu").join(p)),
                tool: text(&["proton"]).map(|p| CompatTool {
                    name: Path::new(p).file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    kind: ToolKind::Proton,
                    path: None,
                }),
                limitation: None,
            },
        }))
    }
}

fn read(file: &Path) -> Result<Value> {
    yaml_edit::parse(&fsutil::read_text(file)?).map_err(|e| Error::format(file, e))
}

/// Host path of a program: already a Unix path, or a Windows path inside the bottle.
fn host_path(bottle: &Path, path: &str) -> Option<PathBuf> {
    if path.starts_with('/') {
        return Some(path.into());
    }
    let (drive, rest) = path.split_once(':').filter(|(d, _)| d.len() == 1)?;
    let drive = drive.to_lowercase();
    let base = match drive.as_str() {
        "c" => bottle.join("drive_c"),
        "z" => "/".into(),
        _ => bottle.join("dosdevices").join(format!("{drive}:")).canonicalize().ok()?,
    };
    fsutil::resolve_windows(&base, rest)
}

/// Where the variable is stored in `file`.
fn key_path<'a>(file: &Path, app_id: &'a str) -> Vec<&'a str> {
    if file.file_name().is_some_and(|n| n == UMU_FILE) {
        vec!["environment", VARIABLE]
    } else {
        vec![PROGRAMS, app_id, "environment", VARIABLE]
    }
}

impl LauncherAdapter for Bottles {
    fn kind(&self) -> LauncherKind {
        LauncherKind::Bottles
    }

    fn detect(&self) -> Vec<PathBuf> {
        existing_dirs([
            self.paths.data_home.join("bottles"),
            self.paths.home.join(".var/app/com.usebottles.bottles/data/bottles"),
        ])
    }

    fn discover(&self) -> Found {
        let mut found = Found::default();
        for root in self.detect() {
            for bottle in Self::bottle_dirs(&root, &mut found) {
                if let Err(e) = Self::programs(&bottle, &mut found) {
                    found.warn(e);
                }
            }
            for dir in subdirs(&root.join("umu/games")) {
                match Self::umu_game(&root, &dir) {
                    Ok(game) => found.games.extend(game),
                    Err(e) => found.warn(e),
                }
            }
        }
        found
    }

    fn tools(&self) -> Vec<CompatTool> {
        self.detect().iter().flat_map(|root| tools_in(&root.join("runners"), None)).collect()
    }

    fn process_names(&self) -> &'static [&'static str] {
        &["bottles", "bottles-cli"]
    }

    fn current(&self, file: &Path, text: &str, app_id: &str) -> Result<Option<String>> {
        let doc = yaml_edit::parse(text).map_err(|e| Error::format(file, e))?;
        Ok(yaml_edit::get(&doc, &key_path(file, app_id)).and_then(Value::as_str).map(Into::into))
    }

    fn with_override(&self, file: &Path, text: &str, app_id: &str, dll: &str) -> Result<String> {
        let path = key_path(file, app_id);
        let doc = yaml_edit::parse(text).map_err(|e| Error::format(file, e))?;
        if path[0] == PROGRAMS && yaml_edit::get(&doc, &path[..2]).is_none() {
            return Err(Error::ConfigUnsupported("the program is no longer registered in the bottle".into()));
        }
        let old = self.current(file, text, app_id)?.unwrap_or_default();
        let new = overrides::merge(&old, dll)?;
        yaml_edit::edit(text, &path, Some(&new)).map_err(|e| Error::format(file, e))
    }

    fn without_override(&self, file: &Path, text: &str, app_id: &str, dll: &str) -> Result<String> {
        let Some(old) = self.current(file, text, app_id)? else { return Ok(text.into()) };
        let new = overrides::remove(&old, dll);
        if new == old {
            return Ok(text.into());
        }
        let value = (!new.is_empty()).then_some(new.as_str());
        yaml_edit::edit(text, &key_path(file, app_id), value).map_err(|e| Error::format(file, e))
    }
}
