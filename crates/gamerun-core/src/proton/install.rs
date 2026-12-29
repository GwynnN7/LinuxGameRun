use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::atomic_write;
use crate::error::{GamerunError, Result};
use crate::launchers::heroic::HeroicRunnerRef;
use crate::launchers::vdf::{VdfValue, escape_vdf_string, parse_vdf};
use crate::launchers::{DiscoveredGame, LauncherKind};
use crate::proton::catalog::{ProtonCatalog, ProtonReleaseEntry};
use crate::proton::{ProtonSourceDef, SOURCE_ID_GE_PROTON};

pub const TOOL_METADATA_FILE: &str = ".gamerun-proton.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProtonToolMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default)]
    pub rolling_latest: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_release_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_asset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name_override: Option<String>,
}

impl ProtonToolMetadata {
    pub fn load(tool_dir: &Path) -> Option<Self> {
        let path = tool_dir.join(TOOL_METADATA_FILE);
        let text = fs::read_to_string(&path).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self, tool_dir: &Path) -> Result<()> {
        let path = tool_dir.join(TOOL_METADATA_FILE);
        let bytes = serde_json::to_vec_pretty(self).map_err(|source| GamerunError::JsonParse {
            path: path.clone(),
            source,
        })?;
        atomic_write(&path, &bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledProtonTool {
    /// Directory basename inside the target folder (e.g. `GE-Proton9-25` or `Proton-CachyOS Latest`).
    pub dir_name: String,
    /// Steam internal tool name from `compatibilitytool.vdf` (falls back to `dir_name`).
    pub internal_name: String,
    /// Human-readable display name from `compatibilitytool.vdf` (falls back to `dir_name`).
    pub display_name: String,
    /// Cleaned version text from `VERSION.txt` or `version` (leading unix timestamp stripped).
    pub version_text: Option<String>,
    /// Optional metadata saved by `gamerun-gui`.
    pub metadata: Option<ProtonToolMetadata>,
    pub path: PathBuf,
    pub size_bytes: u64,
}

impl InstalledProtonTool {
    /// Best-known underlying build tag (from `.gamerun-proton.json` or cleaned `version` file).
    pub fn effective_version_tag(&self) -> Option<&str> {
        self.metadata
            .as_ref()
            .and_then(|m| m.installed_tag.as_deref())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.version_text.as_deref())
    }
}

/// Strips leading unix timestamp prefixes from Steam/GE `version` files
/// (e.g. `"1797275376 GE-Proton11-19"` -> `"GE-Proton11-19"`).
pub fn clean_version_string(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    if let (Some(first), Some(rest)) = (parts.next(), parts.next())
        && first.len() >= 9
        && first.chars().all(|c| c.is_ascii_digit())
    {
        let cleaned = rest.trim();
        if !cleaned.is_empty() {
            return cleaned.to_string();
        }
    }
    trimmed.to_string()
}

/// Shortens verbose upstream Proton names into tidy display labels while leaving
/// already-concise names (`GE-Proton11-19`, `Proton-EM-10`, `dwproton-10`) untouched.
///
/// Examples:
/// - `proton-cachyos-11.0-20261204-slr-x86_64_v3` -> `Proton-CachyOS 11.0-20261204 (v3)`
/// - `proton-cachyos-11.0-20261204-slr-x86_64`    -> `Proton-CachyOS 11.0-20261204`
/// - `proton-cachyos-11.0-20261204-slr`           -> `Proton-CachyOS 11.0-20261204`
pub fn format_clean_display_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("proton-cachyos-") {
        let parts: Vec<&str> = rest.split('-').collect();
        // Pattern: <major>-<minor>-slr[-<arch>]
        if parts.len() >= 3 && parts[2] == "slr" {
            let ver = format!("{}-{}", parts[0], parts[1]);
            let arch_suffix = parts.get(3).copied().and_then(|arch| match arch {
                "x86_64_v4" => Some(" (v4)"),
                "x86_64_v3" => Some(" (v3)"),
                "x86_64_v2" => Some(" (v2)"),
                "x86_64" => None,
                other => Some(if other.is_empty() { "" } else { other }),
            });
            return match arch_suffix {
                Some(s) if s.starts_with(" (") => format!("Proton-CachyOS {ver}{s}"),
                Some(s) if !s.is_empty() => format!("Proton-CachyOS {ver} ({s})"),
                _ => format!("Proton-CachyOS {ver}"),
            };
        }
    }
    trimmed.to_string()
}

/// Parses `<tool_dir>/compatibilitytool.vdf` and returns `(internal_name, display_name)`.
pub fn parse_compatibilitytool_vdf(vdf_text: &str) -> Option<(String, String)> {
    let root = parse_vdf(vdf_text).ok()?;
    let compat_tools = root
        .get_path_obj_ci(&["compatibilitytools", "compat_tools"])
        .or_else(|| root.get_obj_ci("compat_tools"))?;

    for entry in &compat_tools.entries {
        if let VdfValue::Obj(tool_obj) = &entry.value {
            let internal_name = entry.key.trim().to_string();
            if internal_name.is_empty() {
                continue;
            }
            let display_name = tool_obj
                .get_str_ci("display_name")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| internal_name.clone());
            return Some((internal_name, display_name));
        }
    }
    None
}

/// Rewrites `<tool_dir>/compatibilitytool.vdf` atomically, preserving all other tool fields
/// (`install_path`, `from_oslist`, `to_oslist`, etc.).
///
/// - When `new_internal_name` is `Some(name)`, both the compat tool key and `display_name` are updated.
/// - When `new_internal_name` is `None`, the existing compat tool key is preserved and only `display_name` changes.
pub fn rewrite_compatibilitytool_vdf(
    tool_dir: &Path,
    new_internal_name: Option<&str>,
    new_display_name: &str,
) -> Result<()> {
    let vdf_path = tool_dir.join("compatibilitytool.vdf");
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut existing_internal: Option<String> = None;

    if vdf_path.is_file() {
        let text = fs::read_to_string(&vdf_path).map_err(|source| GamerunError::Io {
            path: vdf_path.clone(),
            source,
        })?;
        if let Ok(root) = parse_vdf(&text)
            && let Some(compat_tools) = root
                .get_path_obj_ci(&["compatibilitytools", "compat_tools"])
                .or_else(|| root.get_obj_ci("compat_tools"))
            && let Some(first) = compat_tools
                .entries
                .iter()
                .find(|e| matches!(e.value, VdfValue::Obj(_)))
        {
            existing_internal = Some(first.key.clone());
            if let VdfValue::Obj(obj) = &first.value {
                for kv in &obj.entries {
                    if let VdfValue::Str { value, .. } = &kv.value {
                        fields.push((kv.key.clone(), value.clone()));
                    }
                }
            }
        }
    } else if new_internal_name.is_none() {
        return Ok(());
    }

    let internal_name = new_internal_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or(existing_internal)
        .or_else(|| {
            tool_dir
                .file_name()
                .and_then(|s| s.to_str())
                .map(ToOwned::to_owned)
        })
        .ok_or_else(|| GamerunError::Proton("Cannot determine tool internal name".to_string()))?;

    let display_clean = new_display_name.trim();
    if display_clean.is_empty() {
        return Err(GamerunError::Proton(
            "Display name cannot be empty".to_string(),
        ));
    }

    if fields.is_empty() {
        fields.push(("install_path".to_string(), ".".to_string()));
        fields.push(("display_name".to_string(), display_clean.to_string()));
        fields.push(("from_oslist".to_string(), "windows".to_string()));
        fields.push(("to_oslist".to_string(), "linux".to_string()));
    } else if let Some((_, val)) = fields
        .iter_mut()
        .find(|(k, _)| k.eq_ignore_ascii_case("display_name"))
    {
        *val = display_clean.to_string();
    } else {
        fields.push(("display_name".to_string(), display_clean.to_string()));
    }

    let mut out = String::new();
    out.push_str("\"compatibilitytools\"\n{\n  \"compat_tools\"\n  {\n");
    out.push_str(&format!(
        "    \"{}\"\n    {{\n",
        escape_vdf_string(&internal_name)
    ));
    for (k, v) in fields {
        out.push_str(&format!(
            "      \"{}\" \"{}\"\n",
            escape_vdf_string(&k),
            escape_vdf_string(&v)
        ));
    }
    out.push_str("    }\n  }\n}\n");

    // Verify valid VDF before writing.
    let _ = parse_vdf(&out)?;
    atomic_write(&vdf_path, out.as_bytes())
}

/// Renames an installed Proton tool's `display_name` in-place without changing its folder
/// or Steam internal ID (so existing Steam `config.vdf` and Heroic game paths never break).
pub fn rename_tool_display_name(tool_dir: &Path, new_display_name: &str) -> Result<()> {
    let trimmed = new_display_name.trim();
    if trimmed.is_empty() {
        return Err(GamerunError::Proton(
            "Display name cannot be empty".to_string(),
        ));
    }

    if tool_dir.join("compatibilitytool.vdf").is_file() {
        rewrite_compatibilitytool_vdf(tool_dir, None, trimmed)?;
    }

    let mut meta = ProtonToolMetadata::load(tool_dir).unwrap_or_default();
    meta.display_name_override = Some(trimmed.to_string());
    meta.save(tool_dir)
}

/// Lists all custom Proton/compatibility tool directories inside `install_dir`.
pub fn list_installed_tools(install_dir: &Path) -> Vec<InstalledProtonTool> {
    let Ok(entries) = fs::read_dir(install_dir) else {
        return Vec::new();
    };

    let mut tools = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(dir_name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        // Skip hidden temporary/staging directories.
        if dir_name.starts_with('.') {
            continue;
        }

        let metadata = ProtonToolMetadata::load(&path);
        let vdf_info = fs::read_to_string(path.join("compatibilitytool.vdf"))
            .ok()
            .and_then(|txt| parse_compatibilitytool_vdf(&txt));

        let (internal_name, mut display_name) = match vdf_info {
            Some((iname, dname)) => (iname, dname),
            None => (dir_name.clone(), dir_name.clone()),
        };

        if let Some(ov) = metadata
            .as_ref()
            .and_then(|m| m.display_name_override.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            display_name = ov.to_string();
        }

        let version_text = read_version_file(&path);
        let size_bytes = compute_dir_size(&path);

        tools.push(InstalledProtonTool {
            dir_name,
            internal_name,
            display_name,
            version_text,
            metadata,
            path,
            size_bytes,
        });
    }

    // Sort rolling "Latest" slots first, then descending by version/name.
    tools.sort_by(|a, b| {
        let a_latest = a.metadata.as_ref().is_some_and(|m| m.rolling_latest)
            || a.display_name.to_ascii_lowercase().ends_with(" latest");
        let b_latest = b.metadata.as_ref().is_some_and(|m| m.rolling_latest)
            || b.display_name.to_ascii_lowercase().ends_with(" latest");
        b_latest
            .cmp(&a_latest)
            .then_with(|| compare_tool_names_desc(&a.display_name, &b.display_name))
    });
    tools
}

fn read_version_file(tool_dir: &Path) -> Option<String> {
    for fname in ["VERSION.txt", "version"] {
        let p = tool_dir.join(fname);
        if let Ok(content) = fs::read_to_string(&p) {
            let first = content.lines().next().map(str::trim).unwrap_or("");
            if !first.is_empty() {
                return Some(clean_version_string(first));
            }
        }
    }
    None
}

/// Identifies whether `tool` is a rolling `"Latest"` slot belonging to one of `sources`.
/// Works for both slots installed by this app (`.gamerun-proton.json`) and pre-existing
/// slots like `Proton-GE Latest` or `Proton-CachyOS Latest`.
pub fn infer_rolling_source<'a>(
    tool: &InstalledProtonTool,
    sources: &'a [ProtonSourceDef],
) -> Option<&'a ProtonSourceDef> {
    if let Some(ref meta) = tool.metadata
        && meta.rolling_latest
        && let Some(ref sid) = meta.source_id
        && let Some(src) = sources.iter().find(|s| s.id.eq_ignore_ascii_case(sid))
    {
        return Some(src);
    }

    let names = [
        tool.dir_name.as_str(),
        tool.internal_name.as_str(),
        tool.display_name.as_str(),
    ];
    for src in sources {
        let slot = src.latest_slot_name();
        if names.iter().any(|n| n.eq_ignore_ascii_case(&slot)) {
            return Some(src);
        }
        if src.id == SOURCE_ID_GE_PROTON
            && names
                .iter()
                .any(|n| n.eq_ignore_ascii_case("GE-Proton Latest"))
        {
            return Some(src);
        }
    }
    None
}

/// Checks whether a rolling `Latest` slot has a newer release available in `catalog`.
/// For Proton-CachyOS, preserves the installed CPU architecture suffix (e.g. `x86_64_v3`)
/// when selecting the update candidate.
pub fn find_rolling_update<'a>(
    tool: &InstalledProtonTool,
    source: &ProtonSourceDef,
    catalog: &'a ProtonCatalog,
) -> Option<&'a ProtonReleaseEntry> {
    let entries = catalog.entries_for_source(&source.id);
    if entries.is_empty() {
        return None;
    }

    let desired_arch: Option<&str> = if source.cachyos_hwcaps {
        tool.metadata
            .as_ref()
            .and_then(|m| m.installed_tag.as_deref())
            .and_then(|t| t.rsplit('-').next())
            .filter(|a| a.starts_with("x86_64"))
    } else {
        None
    };

    let candidate = if let Some(arch) = desired_arch {
        entries
            .iter()
            .find(|e| e.tag.ends_with(&format!("-{arch}")))
            .or_else(|| entries.first())?
    } else {
        entries.first()?
    };

    // Compare installed tag / release tag / version_text against candidate.
    let mut installed_markers: Vec<&str> = Vec::new();
    if let Some(ref meta) = tool.metadata {
        if let Some(ref t) = meta.installed_tag {
            installed_markers.push(t.as_str());
        }
        if let Some(ref rt) = meta.installed_release_tag {
            installed_markers.push(rt.as_str());
        }
    }
    if let Some(ref vt) = tool.version_text {
        installed_markers.push(vt.as_str());
    }

    let is_up_to_date = installed_markers.iter().any(|m| {
        m.eq_ignore_ascii_case(&candidate.tag)
            || m.eq_ignore_ascii_case(&candidate.release_tag)
            || m.eq_ignore_ascii_case(&candidate.expected_dir_name)
    });

    if is_up_to_date {
        None
    } else {
        Some(candidate)
    }
}

/// Computes total file size in bytes without following symlinks.
pub fn compute_dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Natural numeric-aware descending comparison (e.g. `GE-Proton10-4` > `GE-Proton9-25` > `GE-Proton9-4`).
fn compare_tool_names_desc(a: &str, b: &str) -> std::cmp::Ordering {
    let ka = natural_sort_tokens(a);
    let kb = natural_sort_tokens(b);
    kb.cmp(&ka)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum NatToken {
    Text(String),
    Num(u64),
}

fn natural_sort_tokens(s: &str) -> Vec<NatToken> {
    let mut tokens = Vec::new();
    let mut buf = String::new();
    let mut in_num = false;

    for ch in s.chars() {
        let is_digit = ch.is_ascii_digit();
        if buf.is_empty() {
            in_num = is_digit;
            buf.push(ch);
        } else if is_digit == in_num {
            buf.push(ch);
        } else {
            push_token(&mut tokens, &buf, in_num);
            buf.clear();
            in_num = is_digit;
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        push_token(&mut tokens, &buf, in_num);
    }
    tokens
}

fn push_token(out: &mut Vec<NatToken>, buf: &str, is_num: bool) {
    if is_num && let Ok(n) = buf.parse::<u64>() {
        out.push(NatToken::Num(n));
    } else {
        out.push(NatToken::Text(buf.to_ascii_lowercase()));
    }
}

/// Safely removes an installed Proton tool directory after confirming it is a direct child of `install_dir`.
pub fn uninstall_tool(install_dir: &Path, tool_path: &Path) -> Result<()> {
    let canon_root = fs::canonicalize(install_dir).map_err(|source| GamerunError::Io {
        path: install_dir.to_path_buf(),
        source,
    })?;
    let canon_tool = fs::canonicalize(tool_path).map_err(|source| GamerunError::Io {
        path: tool_path.to_path_buf(),
        source,
    })?;

    if canon_tool.parent() != Some(canon_root.as_path()) || !canon_tool.is_dir() {
        return Err(GamerunError::Proton(format!(
            "Refusing to remove '{}' because it is not a direct child directory of '{}'",
            tool_path.display(),
            install_dir.display()
        )));
    }

    fs::remove_dir_all(&canon_tool).map_err(|source| GamerunError::Io {
        path: canon_tool,
        source,
    })
}

/// Returns `true` if a catalog release appears to be installed already in `installed`
/// (either as a pinned version or as the current build inside a rolling Latest slot).
pub fn is_release_installed(
    installed: &[InstalledProtonTool],
    entry: &ProtonReleaseEntry,
) -> bool {
    let legacy_ge = format!("Proton-{}", entry.tag);
    installed.iter().any(|t| {
        t.dir_name.eq_ignore_ascii_case(&entry.expected_dir_name)
            || t.internal_name.eq_ignore_ascii_case(&entry.expected_dir_name)
            || t.dir_name.eq_ignore_ascii_case(&entry.tag)
            || t.internal_name.eq_ignore_ascii_case(&entry.tag)
            || t.dir_name.eq_ignore_ascii_case(&entry.release_tag)
            || t.dir_name.eq_ignore_ascii_case(&legacy_ge)
            || t.effective_version_tag().is_some_and(|vt| {
                vt.eq_ignore_ascii_case(&entry.tag)
                    || vt.eq_ignore_ascii_case(&entry.release_tag)
                    || vt.eq_ignore_ascii_case(&entry.expected_dir_name)
            })
    })
}

/// Finds discovered Steam games currently mapped to the given tool in Steam's `config.vdf`.
/// Returns `(app_id, display_name)` pairs.
pub fn find_steam_games_using_tool(
    steam_mappings: &BTreeMap<String, String>,
    games: &[DiscoveredGame],
    tool_internal_name: &str,
    tool_dir_name: &str,
) -> Vec<(String, String)> {
    let mut name_by_appid: BTreeMap<&str, &str> = BTreeMap::new();
    for g in games {
        if g.launcher == LauncherKind::Steam {
            name_by_appid.insert(g.raw_id.as_str(), g.name.as_str());
        }
    }

    let mut matched = Vec::new();
    for (app_id, mapped_tool) in steam_mappings {
        if app_id == "0" {
            continue;
        }
        if mapped_tool.eq_ignore_ascii_case(tool_internal_name)
            || mapped_tool.eq_ignore_ascii_case(tool_dir_name)
        {
            let name = name_by_appid
                .get(app_id.as_str())
                .map(|s| (*s).to_string())
                .unwrap_or_else(|| format!("Steam App {app_id}"));
            matched.push((app_id.clone(), name));
        }
    }
    matched.sort_by(|a, b| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()));
    matched
}

/// Finds discovered Heroic games currently assigned to the given Proton folder name.
/// Returns `(app_name, display_name)` pairs.
pub fn find_heroic_games_using_tool(
    heroic_runners: &BTreeMap<String, HeroicRunnerRef>,
    games: &[DiscoveredGame],
    tool_dir_name: &str,
) -> Vec<(String, String)> {
    let mut name_by_app: BTreeMap<&str, &str> = BTreeMap::new();
    for g in games {
        if g.launcher == LauncherKind::Heroic {
            name_by_app.insert(g.raw_id.as_str(), g.name.as_str());
        }
    }

    let mut matched = Vec::new();
    for (app_name, runner) in heroic_runners {
        if runner.matches_tool_folder(tool_dir_name) {
            let name = name_by_app
                .get(app_name.as_str())
                .map(|s| (*s).to_string())
                .unwrap_or_else(|| app_name.clone());
            matched.push((app_name.clone(), name));
        }
    }
    matched.sort_by(|a, b| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()));
    matched
}
