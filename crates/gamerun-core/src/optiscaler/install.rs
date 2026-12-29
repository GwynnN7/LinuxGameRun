use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::atomic_write;
use crate::error::{GamerunError, Result};
use crate::optiscaler::catalog::{
    ComponentKind, OptiScalerCatalog, component_cache_dir, fsr4_cache_dir, optiscaler_build_dir,
};
use crate::optiscaler::ini::{
    IniDocument, IniSchemaInfo, build_managed_ini_patches, probe_ini_schema,
};
use crate::optiscaler::{
    Fsr4Variant, OptiScalerChannel, PROXY_DLL_OPTIONS, ResolvedOptiScalerConfig, game_state_dir,
    hex_encode,
};

const MANIFEST_FILE_NAME: &str = "manifest.json";
const BACKUPS_DIR_NAME: &str = "backups";
const AGILITY_SDK_CANONICAL_DIR: &str = "D3D12_OptiScaler";
const RESTRICTED_FILES: &[&str] = &["dlssnr_on_amd_weights.bin"];

pub const FSR4_KNOWN_DLLS: &[&str] = &[
    "amdxcffx64.dll",
    "amd_fidelityfx_upscaler_dx12.dll",
    "amd_fidelityfx_loader_dx12.dll",
    "amd_fidelityfx_framegeneration_dx12.dll",
    "amd_fidelityfx_denoiser_dx12.dll",
    "amd_fidelityfx_radiancecache_dx12.dll",
];

pub const SHADOWABLE_FFX_DLLS: &[&str] = &[
    "amd_fidelityfx_dx12.dll",
    "amdxcffx64.dll",
    "amd_fidelityfx_upscaler_dx12.dll",
    "amd_fidelityfx_loader_dx12.dll",
    "amd_fidelityfx_framegeneration_dx12.dll",
    "amd_fidelityfx_denoiser_dx12.dll",
    "amd_fidelityfx_radiancecache_dx12.dll",
];

const CUSTOM_RDNA2_AMDXC64: &str = "amdxc64.dll";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledFileRecord {
    pub relative_path: String,
    pub existed_before: bool,
    pub backed_up: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallManifest {
    pub game_key: String,
    pub target_dir: PathBuf,
    pub fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optiscaler_channel: Option<OptiScalerChannel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optiscaler_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsr4_variant: Option<Fsr4Variant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsr4_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injection_dll: Option<String>,
    pub installed_at: String,
    #[serde(default)]
    pub files: Vec<InstalledFileRecord>,
    #[serde(default)]
    pub created_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOutcome {
    UpToDate,
    Synced {
        target_dir: PathBuf,
        files_written: usize,
        warnings: Vec<String>,
    },
    Skipped(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallOutcome {
    pub removed_files: usize,
    pub restored_backups: usize,
}

pub fn manifest_path(state_root: &Path, game_key: &str) -> PathBuf {
    game_state_dir(state_root, game_key).join(MANIFEST_FILE_NAME)
}

pub fn backups_root(state_root: &Path, game_key: &str) -> PathBuf {
    game_state_dir(state_root, game_key).join(BACKUPS_DIR_NAME)
}

pub fn load_manifest(state_root: &Path, game_key: &str) -> Option<InstallManifest> {
    let path = manifest_path(state_root, game_key);
    let content = fs::read_to_string(&path).ok()?;
    serde_json::from_str(&content).ok()
}

/// Lists all games that currently have an OptiScaler / FSR 4 install manifest on disk.
pub fn list_installed_manifests(state_root: &Path) -> Vec<InstallManifest> {
    let games_dir = state_root.join("games");
    let Ok(entries) = fs::read_dir(&games_dir) else {
        return Vec::new();
    };
    let mut manifests = Vec::new();
    for entry in entries.flatten() {
        let mpath = entry.path().join(MANIFEST_FILE_NAME);
        if let Ok(content) = fs::read_to_string(&mpath)
            && let Ok(m) = serde_json::from_str::<InstallManifest>(&content)
        {
            manifests.push(m);
        }
    }
    manifests.sort_by(|a, b| a.game_key.cmp(&b.game_key));
    manifests
}

fn save_manifest(state_root: &Path, game_key: &str, manifest: &InstallManifest) -> Result<()> {
    let path = manifest_path(state_root, game_key);
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|source| GamerunError::JsonParse {
        path: path.clone(),
        source,
    })?;
    atomic_write(&path, &bytes)
}

/// Resolves the `OptiScaler.ini` path for an installed game directory.
pub fn resolve_optiscaler_ini_path(target_dir: &Path) -> PathBuf {
    let root = target_dir.join("OptiScaler.ini");
    if root.is_file() {
        return root;
    }
    let nested = target_dir.join("OptiScaler").join("OptiScaler.ini");
    if nested.is_file() {
        return nested;
    }
    root
}

/// Fast-path sync used both by `gamerun-gui` ("Apply / Sync Now") and `gamerun` on launch.
/// Never touches the network: uses only locally cached builds in `data_root`.
pub fn sync_game(
    data_root: &Path,
    state_root: &Path,
    catalog: &OptiScalerCatalog,
    game_key: &str,
    target_dir: &Path,
    resolved: &ResolvedOptiScalerConfig,
    force: bool,
) -> Result<SyncOutcome> {
    if !resolved.enabled {
        return Ok(SyncOutcome::Skipped(
            "OptiScaler is disabled for this game.".to_string(),
        ));
    }
    if !resolved.uses_optiscaler() && !resolved.uses_fsr4_swap() {
        return Ok(SyncOutcome::Skipped(
            "Both OptiScaler and FSR 4 DLL swap are set to None.".to_string(),
        ));
    }
    if !target_dir.is_dir() {
        return Err(GamerunError::OptiScaler(format!(
            "Game executable directory does not exist: {}",
            target_dir.display()
        )));
    }

    let opti_tag = if resolved.uses_optiscaler() {
        catalog.resolve_optiscaler_tag(data_root, resolved.channel, &resolved.version)
    } else {
        None
    };
    let fsr4_tag = if resolved.uses_fsr4_swap() {
        catalog.resolve_fsr4_tag(data_root, resolved.fsr4_variant, &resolved.fsr4_version)
    } else {
        None
    };
    let optipatcher_tag = if resolved.uses_optipatcher() {
        catalog.resolve_component_tag(data_root, ComponentKind::OptiPatcher, &resolved.optipatcher)
    } else {
        None
    };
    let fakenvapi_tag = if resolved.should_install_fakenvapi() {
        catalog.resolve_component_tag(
            data_root,
            ComponentKind::Fakenvapi,
            &resolved.fakenvapi_version,
        )
    } else {
        None
    };
    let streamline_tag = if resolved.uses_optiscaler() && resolved.frame_gen.requires_streamline() {
        catalog.resolve_component_tag(
            data_root,
            ComponentKind::Streamline,
            &resolved.frame_gen.streamline_version,
        )
    } else {
        None
    };

    let fingerprint = resolved.compute_fingerprint(
        opti_tag.as_deref(),
        fsr4_tag.as_deref(),
        optipatcher_tag.as_deref(),
        fakenvapi_tag.as_deref(),
        streamline_tag.as_deref(),
    );

    if !force
        && let Some(existing) = load_manifest(state_root, game_key)
        && existing.target_dir == target_dir
        && existing.fingerprint == fingerprint
        && manifest_markers_present(&existing)
    {
        return Ok(SyncOutcome::UpToDate);
    }

    // Verify required cached directories exist locally before mutating the game folder.
    let opti_cache_dir = if let Some(ref tag) = opti_tag {
        let dir = optiscaler_build_dir(data_root, resolved.channel, tag);
        if !dir.is_dir() {
            return Err(GamerunError::OptiScaler(format!(
                "OptiScaler {} ({}) is not downloaded yet. Download it from the OptiScaler page first.",
                tag,
                resolved.channel.display_name()
            )));
        }
        Some(dir)
    } else {
        None
    };

    let fsr4_dir = if let Some(ref tag) = fsr4_tag {
        let dir = fsr4_cache_dir(data_root, resolved.fsr4_variant, tag);
        if !dir.is_dir() {
            return Err(GamerunError::OptiScaler(format!(
                "FSR 4 DLL '{}' ({}) is not downloaded yet. Download or import it first.",
                tag,
                resolved.fsr4_variant.display_name()
            )));
        }
        Some(dir)
    } else {
        None
    };

    // Snapshot user edits from existing OptiScaler.ini BEFORE uninstalling the prior run.
    let preserved_ini_map = if resolved.preserve_ingame_ini && resolved.uses_optiscaler() {
        let ini_path = resolve_optiscaler_ini_path(target_dir);
        fs::read_to_string(&ini_path)
            .ok()
            .map(|text| IniDocument::parse(&text).to_map())
    } else {
        None
    };

    // Cleanly remove prior managed install & restore originals before applying the new state.
    if load_manifest(state_root, game_key).is_some() {
        let _ = uninstall_game(state_root, game_key)?;
    }

    let mut warnings: Vec<String> = Vec::new();
    let mut manifest = InstallManifest {
        game_key: game_key.to_string(),
        target_dir: target_dir.to_path_buf(),
        fingerprint,
        optiscaler_channel: opti_tag.as_ref().map(|_| resolved.channel),
        optiscaler_version: opti_tag.clone(),
        fsr4_variant: fsr4_tag.as_ref().map(|_| resolved.fsr4_variant),
        fsr4_version: fsr4_tag.clone(),
        injection_dll: opti_tag.as_ref().map(|_| resolved.injection_dll.clone()),
        installed_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        files: Vec::new(),
        created_dirs: Vec::new(),
    };
    let backup_dir = backups_root(state_root, game_key);
    let mut recorded_files: HashSet<String> = HashSet::new();

    // ── 1. Install OptiScaler core build ─────────────────────────────────────
    let mut schema = IniSchemaInfo::default();
    if let Some(ref cache_dir) = opti_cache_dir {
        let cache_files = collect_all_files(cache_dir);
        if cache_files.is_empty() {
            return Err(GamerunError::OptiScaler(format!(
                "Cached OptiScaler directory is empty: {}",
                cache_dir.display()
            )));
        }

        let main_dll = find_main_optiscaler_dll(&cache_files).ok_or_else(|| {
            GamerunError::OptiScaler(
                "Cached OptiScaler archive is missing OptiScaler.dll (try re-downloading)."
                    .to_string(),
            )
        })?;

        // Probe OptiScaler.ini schema directly from the cached build.
        if let Some(ini_src) = cache_files.iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("OptiScaler.ini"))
        }) && let Ok(text) = fs::read_to_string(ini_src)
        {
            schema = probe_ini_schema(&text);
        }

        // Preserve existing ReShade DLL at the injection target as ReShade64.dll.
        let inj_rel = resolved.injection_dll.trim().to_string();
        let inj_dest = target_dir.join(&inj_rel);
        let mut inj_is_manual_opti = false;
        if inj_dest.is_file() {
            if looks_like_optiscaler_pe(&inj_dest) {
                inj_is_manual_opti = true;
            } else if looks_like_reshade_pe(&inj_dest) {
                let reshade64 = target_dir.join("ReShade64.dll");
                if !reshade64.exists() {
                    stage_file(
                        &inj_dest,
                        target_dir,
                        "ReShade64.dll",
                        &backup_dir,
                        false,
                        &mut manifest,
                        &mut recorded_files,
                    )?;
                    warnings.push(format!(
                        "Detected existing ReShade at '{inj_rel}' and preserved it as ReShade64.dll."
                    ));
                }
            }
        }

        // Copy main OptiScaler DLL as `<injection_dll>`.
        stage_file(
            &main_dll,
            target_dir,
            &inj_rel,
            &backup_dir,
            !inj_is_manual_opti,
            &mut manifest,
            &mut recorded_files,
        )?;

        // Copy all additional files from the build.
        for src in &cache_files {
            if src == &main_dll {
                continue;
            }
            let Some(fname) = src.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if RESTRICTED_FILES
                .iter()
                .any(|r| r.eq_ignore_ascii_case(fname))
            {
                continue;
            }
            let Ok(rel) = src.strip_prefix(cache_dir) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            stage_file(
                src,
                target_dir,
                &rel_str,
                &backup_dir,
                true,
                &mut manifest,
                &mut recorded_files,
            )?;
        }

        // Shadowed FidelityFX swap when build uses the nested `OptiScaler/` layout.
        let nested_opti = cache_dir.join("OptiScaler");
        if nested_opti.is_dir() {
            for ffx_name in SHADOWABLE_FFX_DLLS {
                let src = nested_opti.join(ffx_name);
                let root_existing = target_dir.join(ffx_name);
                if src.is_file() && root_existing.is_file() {
                    stage_file(
                        &src,
                        target_dir,
                        ffx_name,
                        &backup_dir,
                        true,
                        &mut manifest,
                        &mut recorded_files,
                    )?;
                }
            }
        }

        // Linux case-sensitivity fix: ensure `D3D12_OptiScaler` (capital S) exists if the package
        // shipped a differently cased directory such as `D3D12_Optiscaler`.
        ensure_agility_sdk_casing_copy(target_dir, &backup_dir, &mut manifest, &mut recorded_files)?;

        // ── 2. Companion components (Fakenvapi, OptiPatcher, NukemFG, Streamline, XeFGUnlock, DLSS Enabler)
        let extras_rel_prefix = if target_dir.join("OptiScaler").is_dir() {
            "OptiScaler/"
        } else {
            ""
        };

        if let Some(ref tag) = fakenvapi_tag {
            let dir = component_cache_dir(data_root, ComponentKind::Fakenvapi, tag);
            if dir.is_dir() {
                let files = collect_all_files(&dir);
                for f in &files {
                    let Some(name) = f.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if name.eq_ignore_ascii_case("nvapi64.dll")
                        || name.eq_ignore_ascii_case("fakenvapi.ini")
                    {
                        stage_file(
                            f,
                            target_dir,
                            name,
                            &backup_dir,
                            true,
                            &mut manifest,
                            &mut recorded_files,
                        )?;
                    }
                }
            } else {
                warnings.push(format!(
                    "Fakenvapi '{tag}' is not downloaded yet; skipped."
                ));
            }
        }

        if let Some(ref tag) = optipatcher_tag {
            let dir = component_cache_dir(data_root, ComponentKind::OptiPatcher, tag);
            if dir.is_dir() {
                if let Some(asi) = find_file_with_ext(&dir, "asi") {
                    let rel = format!("{extras_rel_prefix}plugins/OptiPatcher.asi");
                    stage_file(
                        &asi,
                        target_dir,
                        &rel,
                        &backup_dir,
                        true,
                        &mut manifest,
                        &mut recorded_files,
                    )?;
                }
            } else {
                warnings.push(format!(
                    "OptiPatcher '{tag}' is not downloaded yet; skipped."
                ));
            }
        }

        if resolved.frame_gen.requires_nukem_fg() {
            if let Some(tag) =
                catalog.resolve_component_tag(data_root, ComponentKind::NukemFg, "latest")
            {
                let dir = component_cache_dir(data_root, ComponentKind::NukemFg, &tag);
                if dir.is_dir() {
                    if let Some(dll) =
                        find_file_named_ci(&dir, "dlssg_to_fsr3_amd_is_better.dll")
                    {
                        stage_file(
                            &dll,
                            target_dir,
                            "dlssg_to_fsr3_amd_is_better.dll",
                            &backup_dir,
                            true,
                            &mut manifest,
                            &mut recorded_files,
                        )?;
                    }
                } else {
                    warnings.push(
                        "Nukem dlssg-to-fsr3 is not downloaded yet; download it from the OptiScaler page."
                            .to_string(),
                    );
                }
            }
        }

        if let Some(ref tag) = streamline_tag {
            let dir = component_cache_dir(data_root, ComponentKind::Streamline, tag);
            if dir.is_dir() {
                let files = collect_all_files(&dir);
                let mut copied_any = false;
                for f in &files {
                    let Some(name) = f.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with(".dll")
                        && (lower.starts_with("sl.") || lower == "nvngx_dlssg.dll")
                    {
                        // Avoid copying debug/development variants when production DLLs exist.
                        let path_lower = f.to_string_lossy().to_ascii_lowercase();
                        if path_lower.contains("/development/")
                            || path_lower.contains("/debug/")
                            || path_lower.contains("\\development\\")
                        {
                            continue;
                        }
                        let rel = format!("{extras_rel_prefix}streamline/{name}");
                        stage_file(
                            f,
                            target_dir,
                            &rel,
                            &backup_dir,
                            true,
                            &mut manifest,
                            &mut recorded_files,
                        )?;
                        copied_any = true;
                    }
                }
                if !copied_any {
                    warnings.push(format!(
                        "Streamline '{tag}' cache did not contain sl.*.dll binaries."
                    ));
                }
            } else {
                warnings.push(format!(
                    "Streamline '{tag}' is not downloaded yet; download it from the OptiScaler page."
                ));
            }
        }

        if resolved.frame_gen.requires_xefg_unlock() {
            if let Some(tag) =
                catalog.resolve_component_tag(data_root, ComponentKind::XeFgUnlock, "latest")
            {
                let dir = component_cache_dir(data_root, ComponentKind::XeFgUnlock, &tag);
                if dir.is_dir() {
                    if let Some(asi) = find_file_with_ext(&dir, "asi") {
                        let rel = format!("{extras_rel_prefix}plugins/XeFGUnlock.asi");
                        stage_file(
                            &asi,
                            target_dir,
                            &rel,
                            &backup_dir,
                            true,
                            &mut manifest,
                            &mut recorded_files,
                        )?;
                    }
                } else {
                    warnings.push(
                        "XeFGUnlock plugin (needed for XeFG x3–x6) is not downloaded yet."
                            .to_string(),
                    );
                }
            }
        }

        if resolved.frame_gen.requires_dlss_enabler() {
            if let Some(tag) =
                catalog.resolve_component_tag(data_root, ComponentKind::DlssEnabler, "latest")
            {
                let dir = component_cache_dir(data_root, ComponentKind::DlssEnabler, &tag);
                if dir.is_dir() {
                    if let Some(dll) = find_file_named_ci(&dir, "dlss-enabler-headless.dll")
                        .or_else(|| find_file_named_ci(&dir, "dlss-enabler.dll"))
                    {
                        let name = dll
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("dlss-enabler-headless.dll");
                        let rel = format!("{extras_rel_prefix}{name}");
                        stage_file(
                            &dll,
                            target_dir,
                            &rel,
                            &backup_dir,
                            true,
                            &mut manifest,
                            &mut recorded_files,
                        )?;
                    }
                } else {
                    warnings.push(
                        "DLSS Enabler (needed for Arturs/Combo NVNGX replacement) is not downloaded yet."
                            .to_string(),
                    );
                }
            }
        }
    }

    // ── 3. FSR 4 DLL Swap (with OptiScaler OR Swap-Only mode) ────────────────
    let mut has_custom_rdna2_amdxc64 = false;
    if let Some(ref fdir) = fsr4_dir {
        let extras_rel_prefix = if resolved.uses_optiscaler() && target_dir.join("OptiScaler").is_dir()
        {
            "OptiScaler/"
        } else {
            ""
        };
        let files = collect_all_files(fdir);
        let mut staged_fsr4 = 0usize;

        for f in &files {
            let Some(name) = f.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.eq_ignore_ascii_case(CUSTOM_RDNA2_AMDXC64) {
                let rel = format!("{extras_rel_prefix}{CUSTOM_RDNA2_AMDXC64}");
                stage_file(
                    f,
                    target_dir,
                    &rel,
                    &backup_dir,
                    true,
                    &mut manifest,
                    &mut recorded_files,
                )?;
                has_custom_rdna2_amdxc64 = true;
                staged_fsr4 += 1;
                continue;
            }
            if !FSR4_KNOWN_DLLS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(name))
            {
                continue;
            }

            if resolved.is_fsr4_swap_only() {
                // Swap-Only mode: place into game exe directory (and if the game has a monolithic
                // `amd_fidelityfx_dx12.dll` and we have `amd_fidelityfx_loader_dx12.dll`, also swap it).
                stage_file(
                    f,
                    target_dir,
                    name,
                    &backup_dir,
                    true,
                    &mut manifest,
                    &mut recorded_files,
                )?;
                staged_fsr4 += 1;
            } else {
                // With OptiScaler: place in extras root AND swap any shadowed root copy.
                let rel = format!("{extras_rel_prefix}{name}");
                stage_file(
                    f,
                    target_dir,
                    &rel,
                    &backup_dir,
                    true,
                    &mut manifest,
                    &mut recorded_files,
                )?;
                if !extras_rel_prefix.is_empty() && target_dir.join(name).is_file() {
                    stage_file(
                        f,
                        target_dir,
                        name,
                        &backup_dir,
                        true,
                        &mut manifest,
                        &mut recorded_files,
                    )?;
                }
                staged_fsr4 += 1;
            }
        }

        // If user imported a single custom `.dll` with a non-standard filename, stage it directly.
        if staged_fsr4 == 0
            && let Some(first_dll) = find_file_with_ext(fdir, "dll")
            && let Some(name) = first_dll.file_name().and_then(|n| n.to_str())
        {
            let rel = format!("{extras_rel_prefix}{name}");
            stage_file(
                &first_dll,
                target_dir,
                &rel,
                &backup_dir,
                true,
                &mut manifest,
                &mut recorded_files,
            )?;
        }
    }

    // ── 4. Patch OptiScaler.ini ──────────────────────────────────────────────
    if resolved.uses_optiscaler() {
        let ini_path = resolve_optiscaler_ini_path(target_dir);
        let base_text = fs::read_to_string(&ini_path).unwrap_or_default();
        let mut doc = IniDocument::parse(&base_text);

        // First restore any user tweaks captured from the prior OptiScaler.ini.
        if let Some(prev_map) = preserved_ini_map {
            restore_non_default_ini_values(&mut doc, &prev_map);
        }

        // Apply all managed patches (Upscalers, Quality, Spoofing, FrameGen, Shortcuts, INT8).
        for (sec, key, val) in build_managed_ini_patches(resolved, &schema, has_custom_rdna2_amdxc64)
        {
            doc.set(&sec, &key, &val);
        }

        atomic_write(&ini_path, doc.render().as_bytes())?;

        // Track OptiScaler.ini in manifest if it wasn't already copied from the build.
        let ini_rel = ini_path
            .strip_prefix(target_dir)
            .unwrap_or(Path::new("OptiScaler.ini"))
            .to_string_lossy()
            .replace('\\', "/");
        if recorded_files.insert(ini_rel.clone()) {
            manifest.files.push(InstalledFileRecord {
                relative_path: ini_rel,
                existed_before: false,
                backed_up: false,
                post_sha256: compute_file_sha256(&ini_path),
            });
        }
    }

    let files_written = manifest.files.len();
    save_manifest(state_root, game_key, &manifest)?;

    Ok(SyncOutcome::Synced {
        target_dir: target_dir.to_path_buf(),
        files_written,
        warnings,
    })
}

/// Cleanly removes all files installed by `gamerun` for `game_key` and restores backed-up originals.
pub fn uninstall_game(state_root: &Path, game_key: &str) -> Result<UninstallOutcome> {
    let Some(manifest) = load_manifest(state_root, game_key) else {
        return Ok(UninstallOutcome {
            removed_files: 0,
            restored_backups: 0,
        });
    };

    let backup_dir = backups_root(state_root, game_key);
    let mut removed_files = 0usize;
    let mut restored_backups = 0usize;

    for rec in manifest.files.iter().rev() {
        let dest = manifest.target_dir.join(&rec.relative_path);
        if rec.backed_up {
            let bak = backup_dir.join(&rec.relative_path);
            if bak.is_file() {
                if let Some(parent) = dest.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if fs::copy(&bak, &dest).is_ok() {
                    restored_backups += 1;
                }
            }
        } else if dest.is_file() || dest.is_symlink() {
            if fs::remove_file(&dest).is_ok() {
                removed_files += 1;
            }
        }
    }

    // Also clean up OptiScaler/Fakenvapi runtime log files generated during play.
    for log_name in ["OptiScaler.log", "fakenvapi.log"] {
        let p = manifest.target_dir.join(log_name);
        if p.is_file() {
            let _ = fs::remove_file(p);
        }
    }

    // Remove created directories deepest-first, only when empty (never nuking shared dirs like `plugins`).
    let mut dirs = manifest.created_dirs.clone();
    dirs.sort_by(|a, b| b.len().cmp(&a.len()));
    for rel_dir in dirs {
        let full = manifest.target_dir.join(&rel_dir);
        let _ = fs::remove_dir(&full);
    }

    let state_dir = game_state_dir(state_root, game_key);
    let _ = fs::remove_dir_all(&state_dir);

    Ok(UninstallOutcome {
        removed_files,
        restored_backups,
    })
}

fn manifest_markers_present(manifest: &InstallManifest) -> bool {
    if let Some(ref inj) = manifest.injection_dll {
        if !manifest.target_dir.join(inj).is_file() {
            return false;
        }
    }
    !manifest.files.is_empty()
}

fn restore_non_default_ini_values(
    doc: &mut IniDocument,
    prev: &BTreeMap<String, BTreeMap<String, String>>,
) {
    for (sec, keys) in prev {
        for (k, v) in keys {
            if !v.eq_ignore_ascii_case("auto") && !v.is_empty() {
                doc.set(sec, k, v);
            }
        }
    }
}

fn stage_file(
    src: &Path,
    target_dir: &Path,
    rel_path: &str,
    backup_dir: &Path,
    allow_backup: bool,
    manifest: &mut InstallManifest,
    recorded_files: &mut HashSet<String>,
) -> Result<()> {
    let dest = target_dir.join(rel_path);
    ensure_parent_dirs_tracked(target_dir, &dest, &mut manifest.created_dirs)?;

    let already_recorded = !recorded_files.insert(rel_path.to_string());
    let existed_before = dest.is_file();
    let mut backed_up = false;

    if !already_recorded && allow_backup && existed_before {
        let bak_dest = backup_dir.join(rel_path);
        if let Some(parent) = bak_dest.parent() {
            fs::create_dir_all(parent).map_err(|source| GamerunError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        fs::copy(&dest, &bak_dest).map_err(|source| GamerunError::Io {
            path: bak_dest,
            source,
        })?;
        backed_up = true;
    }

    fs::copy(src, &dest).map_err(|source| GamerunError::Io {
        path: dest.clone(),
        source,
    })?;

    if !already_recorded {
        manifest.files.push(InstalledFileRecord {
            relative_path: rel_path.to_string(),
            existed_before,
            backed_up,
            post_sha256: compute_file_sha256(&dest),
        });
    }
    Ok(())
}

fn ensure_parent_dirs_tracked(
    target_dir: &Path,
    dest_file: &Path,
    created_dirs: &mut Vec<String>,
) -> Result<()> {
    let Some(parent) = dest_file.parent() else {
        return Ok(());
    };
    if parent == target_dir || parent.is_dir() {
        return Ok(());
    }
    let Ok(rel) = parent.strip_prefix(target_dir) else {
        return Ok(());
    };
    let mut cur = target_dir.to_path_buf();
    let mut rel_acc = PathBuf::new();
    for comp in rel.components() {
        cur.push(comp);
        rel_acc.push(comp);
        if !cur.exists() {
            fs::create_dir(&cur).map_err(|source| GamerunError::Io {
                path: cur.clone(),
                source,
            })?;
            let rel_str = rel_acc.to_string_lossy().replace('\\', "/");
            if !created_dirs.iter().any(|d| d == &rel_str) {
                created_dirs.push(rel_str);
            }
        }
    }
    Ok(())
}

fn ensure_agility_sdk_casing_copy(
    target_dir: &Path,
    backup_dir: &Path,
    manifest: &mut InstallManifest,
    recorded_files: &mut HashSet<String>,
) -> Result<()> {
    let parents = [target_dir.to_path_buf(), target_dir.join("OptiScaler")];
    for parent in parents {
        if !parent.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&parent) else {
            continue;
        };
        let mut exact_exists = false;
        let mut wrong_case: Option<PathBuf> = None;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
                continue;
            };
            if name == AGILITY_SDK_CANONICAL_DIR {
                exact_exists = true;
                break;
            }
            if name.eq_ignore_ascii_case(AGILITY_SDK_CANONICAL_DIR) {
                wrong_case = Some(path);
            }
        }
        if exact_exists {
            continue;
        }
        if let Some(src_dir) = wrong_case {
            let canonical_dir = parent.join(AGILITY_SDK_CANONICAL_DIR);
            for src_file in collect_all_files(&src_dir) {
                let Ok(sub) = src_file.strip_prefix(&src_dir) else {
                    continue;
                };
                let dest_full = canonical_dir.join(sub);
                let Ok(rel) = dest_full.strip_prefix(target_dir) else {
                    continue;
                };
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                stage_file(
                    &src_file,
                    target_dir,
                    &rel_str,
                    backup_dir,
                    true,
                    manifest,
                    recorded_files,
                )?;
            }
        }
    }
    Ok(())
}

fn find_main_optiscaler_dll(files: &[PathBuf]) -> Option<PathBuf> {
    if let Some(p) = files.iter().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("OptiScaler.dll"))
    }) {
        return Some(p.clone());
    }
    if let Some(p) = files.iter().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("nvngx.dll"))
    }) {
        return Some(p.clone());
    }
    files
        .iter()
        .find(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                PROXY_DLL_OPTIONS
                    .iter()
                    .any(|proxy| proxy.eq_ignore_ascii_case(n))
            })
        })
        .cloned()
}

fn find_file_with_ext(dir: &Path, ext: &str) -> Option<PathBuf> {
    collect_all_files(dir).into_iter().find(|p| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    })
}

fn find_file_named_ci(dir: &Path, target_name: &str) -> Option<PathBuf> {
    collect_all_files(dir).into_iter().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(target_name))
    })
}

fn collect_all_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_files_rec(root, &mut out);
    out.sort();
    out
}

fn collect_files_rec(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files_rec(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

fn compute_file_sha256(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let mut h = Sha256::new();
    h.update(&bytes);
    Some(hex_encode(&h.finalize()))
}

fn looks_like_optiscaler_pe(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    bytes.len() >= 2
        && bytes[0] == b'M'
        && bytes[1] == b'Z'
        && contains_ascii_bytes(&bytes, b"OptiScaler")
}

fn looks_like_reshade_pe(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    bytes.len() >= 2
        && bytes[0] == b'M'
        && bytes[1] == b'Z'
        && contains_ascii_bytes(&bytes, b"ReShade")
        && !contains_ascii_bytes(&bytes, b"OptiScaler")
}

fn contains_ascii_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}
