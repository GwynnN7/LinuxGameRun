use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::config::{atomic_write, home_dir_fallback};
use crate::error::{GamerunError, Result};
use crate::launchers::{DiscoveredGame, LauncherKind, LauncherProvider};

pub fn detect_heroic_config(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = override_path
        && p.exists()
    {
        return Some(p.to_path_buf());
    }
    let home = home_dir_fallback();
    let candidates = [
        home.join(".config/heroic"),
        home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic"),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}

pub struct HeroicProvider {
    pub config_dir: PathBuf,
}

impl HeroicProvider {
    pub fn new(config_dir: PathBuf) -> Self {
        Self { config_dir }
    }
}

impl LauncherProvider for HeroicProvider {
    fn kind(&self) -> LauncherKind {
        LauncherKind::Heroic
    }

    fn discover_games(&self) -> Result<Vec<DiscoveredGame>> {
        let mut games = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        // 1. Epic / Legendary
        self.discover_legendary(&mut games, &mut seen);
        // 2. GOG
        self.discover_gog(&mut games, &mut seen);
        // 3. Amazon / Nile
        self.discover_nile(&mut games, &mut seen);
        // 4. Sideloaded apps
        self.discover_sideload(&mut games, &mut seen);

        games.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        });
        Ok(games)
    }
}

impl HeroicProvider {
    fn discover_legendary(&self, out: &mut Vec<DiscoveredGame>, seen: &mut HashSet<String>) {
        let path = self
            .config_dir
            .join("legendaryConfig/legendary/installed.json");
        let Some(val) = read_json_optional(&path) else {
            return;
        };
        let Some(map) = val.as_object() else {
            return;
        };
        for (app_name, entry) in map {
            if entry.get("is_dlc").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let key = format!("heroic:{app_name}");
            if !seen.insert(key.clone()) {
                continue;
            }
            let install_dir = entry
                .get("install_path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let name = entry
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| folder_name(install_dir.as_deref()))
                .unwrap_or_else(|| app_name.clone());
            let size_on_disk = parse_json_u64(entry.get("install_size"));

            out.push(DiscoveredGame {
                key,
                launcher: LauncherKind::Heroic,
                raw_id: app_name.clone(),
                name,
                install_dir,
                size_on_disk,
                cover_art_path: None,
                is_tool: false,
                existing_launch_options: None,
                has_gamerun_launch_option: false,
                runner_tag: Some("Epic".to_string()),
            });
        }
    }

    fn discover_gog(&self, out: &mut Vec<DiscoveredGame>, seen: &mut HashSet<String>) {
        let installed_path = self.config_dir.join("gog_store/installed.json");
        let Some(val) = read_json_optional(&installed_path) else {
            return;
        };
        let titles = self.load_library_titles("store_cache/gog_library.json");
        let items = val
            .get("installed")
            .and_then(Value::as_array)
            .or_else(|| val.as_array());
        let Some(items) = items else {
            return;
        };

        for entry in items {
            if entry.get("is_dlc").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(app_name) = entry
                .get("appName")
                .or_else(|| entry.get("app_name"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let key = format!("heroic:{app_name}");
            if !seen.insert(key.clone()) {
                continue;
            }
            let install_dir = entry
                .get("install_path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let name = titles
                .get(app_name)
                .cloned()
                .or_else(|| {
                    entry
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                })
                .or_else(|| folder_name(install_dir.as_deref()))
                .unwrap_or_else(|| app_name.to_string());
            let size_on_disk = parse_json_u64(entry.get("install_size"));

            out.push(DiscoveredGame {
                key,
                launcher: LauncherKind::Heroic,
                raw_id: app_name.to_string(),
                name,
                install_dir,
                size_on_disk,
                cover_art_path: None,
                is_tool: false,
                existing_launch_options: None,
                has_gamerun_launch_option: false,
                runner_tag: Some("GOG".to_string()),
            });
        }
    }

    fn discover_nile(&self, out: &mut Vec<DiscoveredGame>, seen: &mut HashSet<String>) {
        let installed_path = self.config_dir.join("nile_config/nile/installed.json");
        let Some(val) = read_json_optional(&installed_path) else {
            return;
        };
        let titles = self.load_library_titles("store_cache/nile_library.json");
        let items = val
            .as_array()
            .or_else(|| val.get("installed").and_then(Value::as_array));
        let Some(items) = items else {
            return;
        };

        for entry in items {
            let Some(app_name) = entry
                .get("id")
                .or_else(|| entry.get("appName"))
                .or_else(|| entry.get("app_name"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let key = format!("heroic:{app_name}");
            if !seen.insert(key.clone()) {
                continue;
            }
            let install_dir = entry
                .get("path")
                .or_else(|| entry.get("install_path"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let name = titles
                .get(app_name)
                .cloned()
                .or_else(|| {
                    entry
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                })
                .or_else(|| folder_name(install_dir.as_deref()))
                .unwrap_or_else(|| app_name.to_string());
            let size_on_disk =
                parse_json_u64(entry.get("size").or_else(|| entry.get("install_size")));

            out.push(DiscoveredGame {
                key,
                launcher: LauncherKind::Heroic,
                raw_id: app_name.to_string(),
                name,
                install_dir,
                size_on_disk,
                cover_art_path: None,
                is_tool: false,
                existing_launch_options: None,
                has_gamerun_launch_option: false,
                runner_tag: Some("Amazon".to_string()),
            });
        }
    }

    fn discover_sideload(&self, out: &mut Vec<DiscoveredGame>, seen: &mut HashSet<String>) {
        let path = self.config_dir.join("sideload_apps/library.json");
        let Some(val) = read_json_optional(&path) else {
            return;
        };
        let items = val
            .get("games")
            .and_then(Value::as_array)
            .or_else(|| val.as_array());
        let Some(items) = items else {
            return;
        };

        for entry in items {
            let Some(app_name) = entry
                .get("app_name")
                .or_else(|| entry.get("appName"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let key = format!("heroic:{app_name}");
            if !seen.insert(key.clone()) {
                continue;
            }
            let install_dir = entry
                .get("install")
                .and_then(|ins| ins.get("executable"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|exe| {
                    let p = PathBuf::from(exe);
                    p.parent().map(Path::to_path_buf).unwrap_or(p)
                })
                .or_else(|| {
                    entry
                        .get("folder_name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                });
            let name = entry
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| folder_name(install_dir.as_deref()))
                .unwrap_or_else(|| app_name.to_string());
            let cover_art_path = entry
                .get("art_cover")
                .or_else(|| entry.get("art_square"))
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .filter(|p| p.is_file());

            out.push(DiscoveredGame {
                key,
                launcher: LauncherKind::Heroic,
                raw_id: app_name.to_string(),
                name,
                install_dir,
                size_on_disk: None,
                cover_art_path,
                is_tool: false,
                existing_launch_options: None,
                has_gamerun_launch_option: false,
                runner_tag: Some("Sideload".to_string()),
            });
        }
    }

    fn load_library_titles(&self, rel_path: &str) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let path = self.config_dir.join(rel_path);
        let Some(val) = read_json_optional(&path) else {
            return map;
        };
        let items = val
            .get("games")
            .and_then(Value::as_array)
            .or_else(|| val.get("library").and_then(Value::as_array))
            .or_else(|| val.as_array());
        let Some(items) = items else {
            return map;
        };
        for item in items {
            let app_name = item
                .get("app_name")
                .or_else(|| item.get("appName"))
                .or_else(|| item.get("id"))
                .and_then(Value::as_str);
            let title = item.get("title").and_then(Value::as_str);
            if let (Some(a), Some(t)) = (app_name, title)
                && !a.is_empty()
                && !t.is_empty()
            {
                map.insert(a.to_string(), t.to_string());
            }
        }
        map
    }
}

fn read_json_optional(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn folder_name(path: Option<&Path>) -> Option<String> {
    path?.file_name()?.to_str().map(ToOwned::to_owned)
}

fn parse_json_u64(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    if let Some(s) = v.as_str() {
        return s.trim().parse::<u64>().ok();
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeroicRunnerRef {
    pub name: String,
    pub bin: PathBuf,
    pub runner_type: String,
    /// Inferred directory name of the tool (e.g. `GE-Proton9-25` from `.../GE-Proton9-25/proton`).
    pub dir_name: Option<String>,
}

impl HeroicRunnerRef {
    /// Checks whether this Heroic runner reference corresponds to a Proton folder named `folder_name`.
    pub fn matches_tool_folder(&self, folder_name: &str) -> bool {
        if self
            .dir_name
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case(folder_name))
        {
            return true;
        }
        let trimmed = self
            .name
            .strip_prefix("Proton - ")
            .or_else(|| self.name.strip_prefix("Wine - "))
            .unwrap_or(&self.name);
        trimmed.eq_ignore_ascii_case(folder_name) || self.name.eq_ignore_ascii_case(folder_name)
    }
}

fn infer_runner_dir_name(bin: &Path, runner_type: &str) -> Option<String> {
    if runner_type.eq_ignore_ascii_case("wine") {
        // `<tool_dir>/bin/wine`
        bin.parent()?
            .parent()?
            .file_name()?
            .to_str()
            .map(ToOwned::to_owned)
    } else {
        // `<tool_dir>/proton`
        bin.parent()?.file_name()?.to_str().map(ToOwned::to_owned)
    }
}

pub fn game_config_json_path(heroic_config_dir: &Path, app_name: &str) -> PathBuf {
    heroic_config_dir
        .join("GamesConfig")
        .join(format!("{app_name}.json"))
}

pub fn read_game_runner(heroic_config_dir: &Path, app_name: &str) -> Option<HeroicRunnerRef> {
    let path = game_config_json_path(heroic_config_dir, app_name);
    let val = read_json_optional(&path)?;
    let wine_ver = val.get(app_name)?.get("wineVersion")?;
    let name = wine_ver
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let bin_str = wine_ver.get("bin").and_then(Value::as_str).unwrap_or("");
    let runner_type = wine_ver
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("proton")
        .to_string();
    if name.is_empty() && bin_str.is_empty() {
        return None;
    }
    let bin = PathBuf::from(bin_str);
    let dir_name = if bin_str.is_empty() {
        None
    } else {
        infer_runner_dir_name(&bin, &runner_type)
    };
    Some(HeroicRunnerRef {
        name,
        bin,
        runner_type,
        dir_name,
    })
}

pub fn read_all_game_runners(heroic_config_dir: &Path) -> BTreeMap<String, HeroicRunnerRef> {
    let mut map = BTreeMap::new();
    let dir = heroic_config_dir.join("GamesConfig");
    let Ok(entries) = fs::read_dir(&dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(app_name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Some(runner) = read_game_runner(heroic_config_dir, app_name) {
            map.insert(app_name.to_string(), runner);
        }
    }
    map
}

/// Assigns a Proton build directory to a Heroic game in `GamesConfig/<app_name>.json`.
/// Replaces `wineVersion` cleanly so leftover Wine-specific keys (`lib`, `lib32`, `wineserver`)
/// are not carried over.
pub fn set_game_proton_runner(
    heroic_config_dir: &Path,
    app_name: &str,
    tool_dir: &Path,
    display_name: &str,
) -> Result<()> {
    let path = game_config_json_path(heroic_config_dir, app_name);
    let mut root: Value = if path.is_file() {
        let text = fs::read_to_string(&path).map_err(|source| GamerunError::Io {
            path: path.clone(),
            source,
        })?;
        serde_json::from_str(&text).map_err(|source| GamerunError::JsonParse {
            path: path.clone(),
            source,
        })?
    } else {
        json!({
            "version": "v0",
            "explicit": true
        })
    };

    let proton_bin = tool_dir.join("proton");
    let wine_version = json!({
        "bin": proton_bin.to_string_lossy(),
        "name": display_name,
        "type": "proton"
    });

    let root_obj = root.as_object_mut().ok_or_else(|| {
        GamerunError::Proton(format!(
            "Heroic config '{}' does not contain a JSON object",
            path.display()
        ))
    })?;
    let entry = root_obj
        .entry(app_name.to_string())
        .or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    if let Some(obj) = entry.as_object_mut() {
        obj.insert("wineVersion".to_string(), wine_version);
    }

    let bytes = serde_json::to_vec_pretty(&root).map_err(|source| GamerunError::JsonParse {
        path: path.clone(),
        source,
    })?;
    atomic_write(&path, &bytes)
}

/// Clears the per-game `wineVersion` override in `GamesConfig/<app_name>.json` so Heroic
/// falls back to its global Game Default runner.
pub fn clear_game_runner(heroic_config_dir: &Path, app_name: &str) -> Result<()> {
    let path = game_config_json_path(heroic_config_dir, app_name);
    if !path.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(&path).map_err(|source| GamerunError::Io {
        path: path.clone(),
        source,
    })?;
    let mut root: Value =
        serde_json::from_str(&text).map_err(|source| GamerunError::JsonParse {
            path: path.clone(),
            source,
        })?;

    if let Some(game_obj) = root.get_mut(app_name).and_then(Value::as_object_mut) {
        game_obj.remove("wineVersion");
    }

    let bytes = serde_json::to_vec_pretty(&root).map_err(|source| GamerunError::JsonParse {
        path: path.clone(),
        source,
    })?;
    atomic_write(&path, &bytes)
}
