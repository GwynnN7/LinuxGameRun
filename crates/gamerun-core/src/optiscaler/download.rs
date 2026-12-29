use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::error::{GamerunError, Result};
use crate::optiscaler::catalog::{
    ComponentKind, MAX_BETA_CATALOG_ENTRIES, MAX_CACHED_COMPONENTS, MAX_CACHED_FSR4,
    MAX_CACHED_NIGHTLIES, MAX_CACHED_RELEASES, MAX_COMPONENT_CATALOG_ENTRIES,
    MAX_FSR4_CATALOG_ENTRIES, MAX_NIGHTLY_CATALOG_ENTRIES, MAX_STABLE_CATALOG_ENTRIES,
    OptiScalerCatalog, ReleaseEntry, component_cache_dir, fsr4_cache_dir, optiscaler_build_dir,
    sanitize_tag_segment,
};
use crate::optiscaler::{
    Fsr4Variant, OptiScalerChannel, OptiScalerSourcesConfig, ResolvedOptiScalerConfig,
};

const USER_AGENT: &str = "ProtonLaunchOptions/0.1 (Linux)";
const STAGGER_DELAY: Duration = Duration::from_millis(120);

const STRUCTURAL_OPTISCALER_DIRS: &[&str] = &[
    "optiscaler",
    "d3d12_optiscaler",
    "plugins",
    "licenses",
    "streamline",
];

#[derive(Debug, Clone, Default)]
pub struct CatalogRefreshResult {
    pub catalog: OptiScalerCatalog,
    pub skipped_cooldown: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: Option<String>,
    browser_download_url: Option<String>,
}

fn build_agent(timeout_secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .build()
        .new_agent()
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Fetches GitHub releases across all configured repositories (with cooldown & stagger)
/// and merges them into `catalog.json`.
pub fn refresh_catalog(
    data_root: &Path,
    sources: &OptiScalerSourcesConfig,
    force: bool,
) -> Result<CatalogRefreshResult> {
    let mut catalog = OptiScalerCatalog::load(data_root);
    let now = now_unix_secs();

    if !force && catalog.is_within_cooldown(now) && !catalog.stable.is_empty() {
        return Ok(CatalogRefreshResult {
            catalog,
            skipped_cooldown: true,
            warnings: Vec::new(),
        });
    }

    let agent = build_agent(25);
    let mut warnings = Vec::new();

    let mut fetch_into = |label: &str,
                          repo: &str,
                          cap: usize,
                          prefer_asi: bool,
                          target: &mut Vec<ReleaseEntry>| {
        match fetch_repo_releases(&agent, repo, cap, prefer_asi) {
            Ok(entries) => OptiScalerCatalog::replace_capped(target, entries, cap),
            Err(err) => warnings.push(format!("{label} ({repo}): {err}")),
        }
        thread::sleep(STAGGER_DELAY);
    };

    fetch_into(
        "Stable",
        sources.stable_repo(),
        MAX_STABLE_CATALOG_ENTRIES,
        false,
        &mut catalog.stable,
    );
    fetch_into(
        "Beta",
        sources.beta_repo(),
        MAX_BETA_CATALOG_ENTRIES,
        false,
        &mut catalog.beta,
    );
    fetch_into(
        "Nightly",
        sources.nightly_repo(),
        MAX_NIGHTLY_CATALOG_ENTRIES,
        false,
        &mut catalog.nightly,
    );
    fetch_into(
        "FSR 4 INT8",
        sources.fsr4_int8_repo(),
        MAX_FSR4_CATALOG_ENTRIES,
        false,
        &mut catalog.fsr4_int8,
    );
    fetch_into(
        "FSR 4 FP8",
        sources.fsr4_fp8_repo(),
        MAX_FSR4_CATALOG_ENTRIES,
        false,
        &mut catalog.fsr4_fp8,
    );
    fetch_into(
        "Fakenvapi",
        sources.fakenvapi_repo(),
        MAX_COMPONENT_CATALOG_ENTRIES,
        false,
        &mut catalog.fakenvapi,
    );
    fetch_into(
        "OptiPatcher",
        sources.optipatcher_repo(),
        MAX_COMPONENT_CATALOG_ENTRIES,
        true,
        &mut catalog.optipatcher,
    );
    fetch_into(
        "Nukem FG",
        sources.nukem_fg_repo(),
        MAX_COMPONENT_CATALOG_ENTRIES,
        false,
        &mut catalog.nukem_fg,
    );
    fetch_into(
        "Streamline",
        sources.streamline_repo(),
        MAX_COMPONENT_CATALOG_ENTRIES,
        false,
        &mut catalog.streamline,
    );
    fetch_into(
        "XeFGUnlock",
        sources.xefg_unlock_repo(),
        MAX_COMPONENT_CATALOG_ENTRIES,
        true,
        &mut catalog.xefg_unlock,
    );
    fetch_into(
        "DLSS Enabler",
        sources.dlss_enabler_repo(),
        MAX_COMPONENT_CATALOG_ENTRIES,
        false,
        &mut catalog.dlss_enabler,
    );

    catalog.enforce_caps();

    catalog.last_checked_unix = Some(now);
    catalog.save(data_root)?;

    Ok(CatalogRefreshResult {
        catalog,
        skipped_cooldown: false,
        warnings,
    })
}

fn fetch_repo_releases(
    agent: &ureq::Agent,
    repo: &str,
    per_page: usize,
    allow_raw_asi_dll: bool,
) -> Result<Vec<ReleaseEntry>> {
    let trimmed = repo.trim().trim_matches('/');
    if !trimmed.contains('/') {
        return Err(GamerunError::OptiScaler(format!(
            "Invalid GitHub repo '{repo}' (expected owner/name)"
        )));
    }
    let url = format!("https://api.github.com/repos/{trimmed}/releases?per_page={per_page}");
    let mut resp = agent
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| GamerunError::OptiScaler(format!("HTTP error: {e}")))?;

    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| GamerunError::OptiScaler(format!("Failed reading response body: {e}")))?;

    let releases: Vec<GhRelease> = serde_json::from_str(&body)
        .map_err(|e| GamerunError::OptiScaler(format!("Invalid GitHub JSON: {e}")))?;

    let mut out = Vec::new();
    for rel in releases {
        let Some(raw_tag) = rel.tag_name.as_deref().map(str::trim) else {
            continue;
        };
        if raw_tag.is_empty() {
            continue;
        }
        let tag = raw_tag
            .strip_prefix('v')
            .or_else(|| raw_tag.strip_prefix('V'))
            .unwrap_or(raw_tag)
            .to_string();

        let download_url = pick_best_asset_url(&rel.assets, allow_raw_asi_dll);
        out.push(ReleaseEntry {
            tag,
            download_url,
            is_prerelease: rel.prerelease,
        });
    }
    Ok(out)
}

fn pick_best_asset_url(assets: &[GhAsset], allow_raw_asi_dll: bool) -> Option<String> {
    // Prefer .7z, then .zip, then (when allowed, e.g. OptiPatcher / XeFGUnlock / FSR4) .asi or .dll.
    let find_ext = |ext: &str| {
        assets.iter().find_map(|a| {
            let name = a.name.as_deref()?;
            let url = a.browser_download_url.as_deref()?;
            if name.to_ascii_lowercase().ends_with(ext) {
                Some(url.to_string())
            } else {
                None
            }
        })
    };

    find_ext(".7z")
        .or_else(|| find_ext(".zip"))
        .or_else(|| {
            if allow_raw_asi_dll {
                find_ext(".asi").or_else(|| find_ext(".dll"))
            } else {
                find_ext(".dll")
            }
        })
}

/// Downloads and extracts a specific OptiScaler channel/version into the local cache.
pub fn download_optiscaler_release(
    data_root: &Path,
    catalog: &OptiScalerCatalog,
    channel: OptiScalerChannel,
    requested_version: &str,
) -> Result<(String, PathBuf)> {
    let tag = if requested_version.eq_ignore_ascii_case("latest") {
        catalog
            .latest_optiscaler_tag(channel)
            .ok_or_else(|| {
                GamerunError::OptiScaler(format!(
                    "No releases cached for {} channel. Click 'Refresh Releases' first.",
                    channel.display_name()
                ))
            })?
            .to_string()
    } else {
        requested_version.to_string()
    };

    let dest = optiscaler_build_dir(data_root, channel, &tag);
    if is_nonempty_dir(&dest) {
        return Ok((tag, dest));
    }

    let entry = catalog
        .channel_entries(channel)
        .iter()
        .find(|e| e.tag.eq_ignore_ascii_case(&tag))
        .ok_or_else(|| {
            GamerunError::OptiScaler(format!(
                "Release '{tag}' not found in {} catalog.",
                channel.display_name()
            ))
        })?;
    let url = entry.download_url.as_deref().ok_or_else(|| {
        GamerunError::OptiScaler(format!("Release '{tag}' has no downloadable archive asset."))
    })?;

    download_and_extract_to_dir(url, &dest)?;
    let keep = match channel {
        OptiScalerChannel::Nightly => MAX_CACHED_NIGHTLIES,
        OptiScalerChannel::Stable | OptiScalerChannel::Beta => MAX_CACHED_RELEASES,
    };
    prune_cached_dirs(&data_root.join("builds").join(channel.as_str()), &tag, keep);
    Ok((tag, dest))
}

/// Keeps at most `keep` downloaded build folders in `parent_dir` (always preserving `keep_tag`),
/// deleting older cached versions so disk usage stays bounded.
pub fn prune_cached_dirs(parent_dir: &Path, keep_tag: &str, keep: usize) {
    let Ok(entries) = fs::read_dir(parent_dir) else {
        return;
    };
    let keep_seg = sanitize_tag_segment(keep_tag);
    let mut others: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case(&keep_seg) {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        others.push((mtime, path));
    }
    // Newest first; keep at most `keep - 1` besides `keep_tag`.
    others.sort_by(|a, b| b.0.cmp(&a.0));
    let extra_to_keep = keep.saturating_sub(1);
    for (_, old_path) in others.into_iter().skip(extra_to_keep) {
        let _ = fs::remove_dir_all(old_path);
    }
}

/// Downloads and extracts a specific FSR 4 DLL release into the local cache.
pub fn download_fsr4_release(
    data_root: &Path,
    catalog: &OptiScalerCatalog,
    variant: Fsr4Variant,
    requested_version: &str,
) -> Result<(String, PathBuf)> {
    let tag = if requested_version.eq_ignore_ascii_case("latest") {
        catalog
            .latest_fsr4_tag(variant)
            .ok_or_else(|| {
                GamerunError::OptiScaler(format!(
                    "No FSR 4 {} releases in catalog. Click 'Refresh Releases' first.",
                    variant.display_name()
                ))
            })?
            .to_string()
    } else {
        requested_version.to_string()
    };

    let dest = fsr4_cache_dir(data_root, variant, &tag);
    if is_nonempty_dir(&dest) {
        return Ok((tag, dest));
    }

    let entry = catalog
        .fsr4_entries(variant)
        .iter()
        .find(|e| e.tag.eq_ignore_ascii_case(&tag))
        .ok_or_else(|| {
            GamerunError::OptiScaler(format!(
                "FSR 4 release '{tag}' not found in {} catalog.",
                variant.display_name()
            ))
        })?;
    let url = entry.download_url.as_deref().ok_or_else(|| {
        GamerunError::OptiScaler(format!("FSR 4 release '{tag}' has no downloadable asset."))
    })?;

    download_and_extract_to_dir(url, &dest)?;
    prune_cached_dirs(
        &data_root.join("fsr4").join(variant.as_str()),
        &tag,
        MAX_CACHED_FSR4,
    );
    Ok((tag, dest))
}

/// Downloads and extracts a companion component (`fakenvapi`, `optipatcher`, `nukem_fg`,
/// `streamline`, `xefg_unlock`, `dlss_enabler`).
pub fn download_component_release(
    data_root: &Path,
    catalog: &OptiScalerCatalog,
    component: ComponentKind,
    requested_version: &str,
) -> Result<(String, PathBuf)> {
    let tag = if requested_version.eq_ignore_ascii_case("latest") {
        catalog
            .latest_component_tag(component)
            .ok_or_else(|| {
                GamerunError::OptiScaler(format!(
                    "No {} releases in catalog. Click 'Refresh Releases' first.",
                    component.display_name()
                ))
            })?
            .to_string()
    } else {
        requested_version.to_string()
    };

    let dest = component_cache_dir(data_root, component, &tag);
    if is_nonempty_dir(&dest) {
        return Ok((tag, dest));
    }

    let entry = catalog
        .component_entries(component)
        .iter()
        .find(|e| e.tag.eq_ignore_ascii_case(&tag))
        .ok_or_else(|| {
            GamerunError::OptiScaler(format!(
                "{} release '{tag}' not found in catalog.",
                component.display_name()
            ))
        })?;
    let url = entry.download_url.as_deref().ok_or_else(|| {
        GamerunError::OptiScaler(format!(
            "{} release '{tag}' has no downloadable asset.",
            component.display_name()
        ))
    })?;

    download_and_extract_to_dir(url, &dest)?;
    prune_cached_dirs(
        &data_root.join(component.dir_name()),
        &tag,
        MAX_CACHED_COMPONENTS,
    );
    Ok((tag, dest))
}

/// Ensures every component required by `resolved` is downloaded locally (refreshing the
/// catalog automatically if empty). Called from GUI background threads before `sync_game`.
pub fn ensure_resolved_components_cached(
    data_root: &Path,
    sources: &OptiScalerSourcesConfig,
    resolved: &ResolvedOptiScalerConfig,
) -> Result<(OptiScalerCatalog, Vec<String>)> {
    let mut catalog = OptiScalerCatalog::load(data_root);
    let mut warnings = Vec::new();

    if catalog.stable.is_empty() && catalog.nightly.is_empty() {
        let refreshed = refresh_catalog(data_root, sources, true)?;
        catalog = refreshed.catalog;
        warnings.extend(refreshed.warnings);
    }

    if resolved.uses_optiscaler() && !resolved.version.starts_with("custom:") {
        download_optiscaler_release(data_root, &catalog, resolved.channel, &resolved.version)?;
    }

    if resolved.uses_fsr4_swap() && !resolved.fsr4_version.starts_with("custom:") {
        download_fsr4_release(
            data_root,
            &catalog,
            resolved.fsr4_variant,
            &resolved.fsr4_version,
        )?;
    }

    if resolved.should_install_fakenvapi() {
        if let Err(err) = download_component_release(
            data_root,
            &catalog,
            ComponentKind::Fakenvapi,
            &resolved.fakenvapi_version,
        ) {
            warnings.push(format!("Fakenvapi download warning: {err}"));
        }
    }

    if resolved.uses_optipatcher() {
        if let Err(err) = download_component_release(
            data_root,
            &catalog,
            ComponentKind::OptiPatcher,
            &resolved.optipatcher,
        ) {
            warnings.push(format!("OptiPatcher download warning: {err}"));
        }
    }

    if resolved.uses_optiscaler() && resolved.frame_gen.requires_nukem_fg() {
        if let Err(err) =
            download_component_release(data_root, &catalog, ComponentKind::NukemFg, "latest")
        {
            warnings.push(format!("Nukem FG download warning: {err}"));
        }
    }

    if resolved.uses_optiscaler() && resolved.frame_gen.requires_streamline() {
        if let Err(err) = download_component_release(
            data_root,
            &catalog,
            ComponentKind::Streamline,
            &resolved.frame_gen.streamline_version,
        ) {
            warnings.push(format!("Streamline download warning: {err}"));
        }
    }

    if resolved.uses_optiscaler() && resolved.frame_gen.requires_xefg_unlock() {
        if let Err(err) =
            download_component_release(data_root, &catalog, ComponentKind::XeFgUnlock, "latest")
        {
            warnings.push(format!("XeFGUnlock download warning: {err}"));
        }
    }

    if resolved.uses_optiscaler() && resolved.frame_gen.requires_dlss_enabler() {
        if let Err(err) =
            download_component_release(data_root, &catalog, ComponentKind::DlssEnabler, "latest")
        {
            warnings.push(format!("DLSS Enabler download warning: {err}"));
        }
    }

    Ok((catalog, warnings))
}

/// Imports a local `.7z` or `.zip` archive as a `custom:<name>` OptiScaler build or FSR 4 override.
pub fn import_custom_archive(
    data_root: &Path,
    is_fsr4: bool,
    name: &str,
    archive_path: &Path,
) -> Result<String> {
    let clean = sanitize_tag_segment(name);
    let tag = format!("custom:{clean}");
    let dest = if is_fsr4 {
        fsr4_cache_dir(data_root, Fsr4Variant::Int8, &tag)
    } else {
        optiscaler_build_dir(data_root, OptiScalerChannel::Stable, &tag)
    };
    extract_archive_atomically(archive_path, &dest)?;
    Ok(tag)
}

fn download_and_extract_to_dir(url: &str, dest_dir: &Path) -> Result<()> {
    let agent = build_agent(300);
    let mut resp = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| GamerunError::OptiScaler(format!("Download failed for {url}: {e}")))?;

    let url_filename = url
        .rsplit('/')
        .next()
        .and_then(|s| s.split('?').next())
        .unwrap_or("asset.bin");
    let lower_name = url_filename.to_ascii_lowercase();

    let parent = dest_dir.parent().unwrap_or_else(|| Path::new("/tmp"));
    fs::create_dir_all(parent).map_err(|source| GamerunError::Io {
        path: parent.to_path_buf(),
        source,
    })?;

    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_file = parent.join(format!(".dl_{pid}_{nanos}_{url_filename}"));

    {
        let mut out = File::create(&tmp_file).map_err(|source| GamerunError::Io {
            path: tmp_file.clone(),
            source,
        })?;
        let mut reader = resp.body_mut().as_reader();
        if let Err(err) = io::copy(&mut reader, &mut out) {
            let _ = fs::remove_file(&tmp_file);
            return Err(GamerunError::Io {
                path: tmp_file,
                source: err,
            });
        }
    }

    let result = if lower_name.ends_with(".7z") || lower_name.ends_with(".zip") {
        extract_archive_atomically(&tmp_file, dest_dir)
    } else {
        // Standalone file (e.g., raw `.asi` or `.dll` asset).
        let staging = parent.join(format!(".stage_{pid}_{nanos}"));
        fs::create_dir_all(&staging).map_err(|source| GamerunError::Io {
            path: staging.clone(),
            source,
        })?;
        let safe_name = sanitize_tag_segment(url_filename);
        let staged_file = staging.join(safe_name);
        fs::copy(&tmp_file, &staged_file).map_err(|source| GamerunError::Io {
            path: staged_file,
            source,
        })?;
        swap_staging_dir(&staging, dest_dir)
    };

    let _ = fs::remove_file(&tmp_file);
    result
}

fn extract_archive_atomically(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let parent = dest_dir.parent().unwrap_or_else(|| Path::new("/tmp"));
    fs::create_dir_all(parent).map_err(|source| GamerunError::Io {
        path: parent.to_path_buf(),
        source,
    })?;

    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = parent.join(format!(".extract_{pid}_{nanos}"));
    fs::create_dir_all(&staging).map_err(|source| GamerunError::Io {
        path: staging.clone(),
        source,
    })?;

    let lower = archive_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let extract_res = if lower.ends_with(".7z") {
        extract_7z_safe(archive_path, &staging)
    } else if lower.ends_with(".zip") {
        extract_zip_safe(archive_path, &staging)
    } else {
        Err(GamerunError::OptiScaler(format!(
            "Unsupported archive format: {}",
            archive_path.display()
        )))
    };

    if let Err(err) = extract_res {
        let _ = fs::remove_dir_all(&staging);
        return Err(err);
    }

    unwrap_single_wrapper_dir(&staging)?;
    swap_staging_dir(&staging, dest_dir)
}

fn extract_7z_safe(archive_path: &Path, staging: &Path) -> Result<()> {
    sevenz_rust2::decompress_file_with_extract_fn(archive_path, staging, |entry, reader, _| {
        let name = entry.name();
        let Some(rel) = safe_relative_path(name) else {
            return Ok(true);
        };
        let target = staging.join(&rel);
        if entry.is_directory() {
            fs::create_dir_all(&target)?;
            return Ok(true);
        }
        if let Some(p) = target.parent() {
            fs::create_dir_all(p)?;
        }
        let mut out = File::create(&target)?;
        io::copy(reader, &mut out)?;
        Ok(true)
    })
    .map_err(|e| GamerunError::OptiScaler(format!("7z extraction failed: {e}")))
}

fn extract_zip_safe(archive_path: &Path, staging: &Path) -> Result<()> {
    let file = File::open(archive_path).map_err(|source| GamerunError::Io {
        path: archive_path.to_path_buf(),
        source,
    })?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| GamerunError::OptiScaler(format!("Invalid ZIP archive: {e}")))?;

    for idx in 0..zip.len() {
        let mut entry = zip
            .by_index(idx)
            .map_err(|e| GamerunError::OptiScaler(format!("ZIP entry error: {e}")))?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let target = staging.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|source| GamerunError::Io {
                path: target,
                source,
            })?;
        } else {
            if let Some(p) = target.parent() {
                fs::create_dir_all(p).map_err(|source| GamerunError::Io {
                    path: p.to_path_buf(),
                    source,
                })?;
            }
            let mut out = File::create(&target).map_err(|source| GamerunError::Io {
                path: target.clone(),
                source,
            })?;
            io::copy(&mut entry, &mut out).map_err(|source| GamerunError::Io {
                path: target,
                source,
            })?;
        }
    }
    Ok(())
}

/// Validates and normalizes an archive entry path against traversal (`..`, root/prefix).
fn safe_relative_path(raw: &str) -> Option<PathBuf> {
    let normalized = raw.replace('\\', "/");
    let mut out = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

/// If an archive wraps everything inside one top-level non-structural folder (e.g. `OptiScaler_0.9.5/`),
/// promote its children up one level so `OptiScaler.dll` sits at the cache root.
fn unwrap_single_wrapper_dir(staging: &Path) -> Result<()> {
    let Ok(entries) = fs::read_dir(staging) else {
        return Ok(());
    };
    let items: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    if items.len() != 1 || !items[0].is_dir() {
        return Ok(());
    }
    let inner = &items[0];
    let Some(name) = inner.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };
    if STRUCTURAL_OPTISCALER_DIRS
        .iter()
        .any(|s| s.eq_ignore_ascii_case(name))
    {
        return Ok(());
    }
    let Ok(inner_entries) = fs::read_dir(inner) else {
        return Ok(());
    };
    for child in inner_entries.flatten() {
        let src = child.path();
        let dst = staging.join(child.file_name());
        fs::rename(&src, &dst).map_err(|source| GamerunError::Io { path: dst, source })?;
    }
    let _ = fs::remove_dir(inner);
    Ok(())
}

fn swap_staging_dir(staging: &Path, dest_dir: &Path) -> Result<()> {
    if dest_dir.exists() {
        fs::remove_dir_all(dest_dir).map_err(|source| GamerunError::Io {
            path: dest_dir.to_path_buf(),
            source,
        })?;
    }
    fs::rename(staging, dest_dir).map_err(|source| {
        let _ = fs::remove_dir_all(staging);
        GamerunError::Io {
            path: dest_dir.to_path_buf(),
            source,
        }
    })
}

fn is_nonempty_dir(path: &Path) -> bool {
    path.is_dir()
        && fs::read_dir(path)
            .ok()
            .and_then(|mut it| it.next())
            .is_some()
}
