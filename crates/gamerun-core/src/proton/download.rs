use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use lzma_rust2::XzReader;
use serde::Deserialize;
use sha2::{Digest, Sha512};
use tar::{Archive, EntryType};

use crate::error::{GamerunError, Result};
use crate::proton::catalog::{
    MAX_PROTON_RELEASES_PER_SOURCE, ProtonCatalog, ProtonReleaseEntry, detect_system_x86_hwcaps,
    is_aarch64_host, strip_tar_archive_ext,
};
use crate::proton::install::{
    ProtonToolMetadata, format_clean_display_name, parse_compatibilitytool_vdf,
    rewrite_compatibilitytool_vdf,
};
use crate::proton::{ProtonArchiveKind, ProtonConfig, ProtonSourceApiKind, ProtonSourceDef};

const USER_AGENT: &str = "LinuxGameRun/0.1 (Linux)";
const STAGGER_DELAY: Duration = Duration::from_millis(120);
const DOWNLOAD_BUF_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone, Default)]
pub struct ProtonCatalogRefreshResult {
    pub catalog: ProtonCatalog,
    pub skipped_cooldown: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum DownloadProgress {
    Downloading {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        speed_bps: u64,
    },
    VerifyingChecksum,
    Extracting {
        files_extracted: usize,
    },
    Finalizing,
}

#[derive(Debug, Deserialize)]
struct ApiRelease {
    tag_name: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Debug, Deserialize)]
struct ApiAsset {
    name: Option<String>,
    browser_download_url: Option<String>,
    #[serde(default)]
    size: Option<u64>,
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

/// Fetches releases for all enabled Proton sources and persists `~/.local/share/gamerun/proton/catalog.json`.
pub fn refresh_proton_catalog(
    data_root: &Path,
    config: &ProtonConfig,
    force: bool,
) -> Result<ProtonCatalogRefreshResult> {
    let mut catalog = ProtonCatalog::load(data_root);
    let now = now_unix_secs();

    if !force && catalog.is_within_cooldown(now) && catalog.total_release_count() > 0 {
        return Ok(ProtonCatalogRefreshResult {
            catalog,
            skipped_cooldown: true,
            warnings: Vec::new(),
        });
    }

    let agent = build_agent(30);
    let github_token = config.github_token_trimmed();
    let hwcaps = detect_system_x86_hwcaps();
    let aarch64 = is_aarch64_host();
    let mut warnings = Vec::new();

    for source in config.effective_sources() {
        if !source.enabled {
            continue;
        }
        match fetch_source_releases(&agent, &source, github_token, &hwcaps, aarch64) {
            Ok(mut entries) => {
                entries.truncate(MAX_PROTON_RELEASES_PER_SOURCE);
                if !entries.is_empty() {
                    catalog.sources.insert(source.id.clone(), entries);
                }
            }
            Err(err) => {
                warnings.push(format!("{}: {err}", source.name));
            }
        }
        thread::sleep(STAGGER_DELAY);
    }

    catalog.enforce_caps();
    catalog.last_checked_unix = Some(now);
    catalog.save(data_root)?;

    Ok(ProtonCatalogRefreshResult {
        catalog,
        skipped_cooldown: false,
        warnings,
    })
}

fn fetch_source_releases(
    agent: &ureq::Agent,
    source: &ProtonSourceDef,
    github_token: Option<&str>,
    hwcaps: &HashSet<String>,
    aarch64: bool,
) -> Result<Vec<ProtonReleaseEntry>> {
    let (url, use_gh_headers) = match source.api_kind {
        ProtonSourceApiKind::GithubReleases => {
            let repo = source.repo.trim().trim_matches('/');
            if !repo.contains('/') {
                return Err(GamerunError::Proton(format!(
                    "Invalid GitHub repo '{}' (expected owner/repo)",
                    source.repo
                )));
            }
            (
                format!(
                    "https://api.github.com/repos/{repo}/releases?per_page={MAX_PROTON_RELEASES_PER_SOURCE}"
                ),
                true,
            )
        }
        ProtonSourceApiKind::GiteaReleases => {
            let base = source.repo.trim().trim_end_matches('/');
            if !base.starts_with("http://") && !base.starts_with("https://") {
                return Err(GamerunError::Proton(format!(
                    "Invalid Gitea releases URL '{}'",
                    source.repo
                )));
            }
            (
                format!("{base}?limit={MAX_PROTON_RELEASES_PER_SOURCE}&page=1"),
                false,
            )
        }
    };

    let mut req = agent.get(&url).header("User-Agent", USER_AGENT);
    if use_gh_headers {
        req = req.header("Accept", "application/vnd.github+json");
        if let Some(tok) = github_token {
            req = req.header("Authorization", &format!("Bearer {tok}"));
        }
    }

    let mut resp = req.call().map_err(|e| {
        let msg = e.to_string();
        if msg.contains("403") || msg.contains("429") {
            GamerunError::Proton(
                "API rate limit exceeded — add a GitHub token under Settings or retry later"
                    .to_string(),
            )
        } else {
            GamerunError::Proton(format!("HTTP error: {msg}"))
        }
    })?;

    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| GamerunError::Proton(format!("Failed reading response body: {e}")))?;

    let releases: Vec<ApiRelease> = serde_json::from_str(&body)
        .map_err(|e| GamerunError::Proton(format!("Invalid release JSON: {e}")))?;

    if source.cachyos_hwcaps {
        Ok(parse_cachyos_releases(source, &releases, hwcaps))
    } else {
        Ok(parse_standard_releases(source, &releases, aarch64))
    }
}

fn parse_standard_releases(
    source: &ProtonSourceDef,
    releases: &[ApiRelease],
    aarch64: bool,
) -> Vec<ProtonReleaseEntry> {
    let mut out = Vec::new();

    for rel in releases {
        let Some(raw_tag) = rel.tag_name.as_deref().map(str::trim) else {
            continue;
        };
        if raw_tag.is_empty() {
            continue;
        }
        let published_date = rel
            .published_at
            .as_deref()
            .and_then(|s| s.split('T').next())
            .map(ToOwned::to_owned);

        let asset = pick_standard_archive_asset(&rel.assets, source.archive_kind, aarch64);
        let Some(asset) = asset else {
            continue;
        };
        let Some(asset_name) = asset.name.as_deref() else {
            continue;
        };
        let Some(download_url) = asset.browser_download_url.as_deref() else {
            continue;
        };

        let expected_dir_name = strip_tar_archive_ext(asset_name);
        let checksum_url = find_matching_checksum(&rel.assets, &expected_dir_name, aarch64);

        out.push(ProtonReleaseEntry {
            tag: raw_tag.to_string(),
            release_tag: raw_tag.to_string(),
            asset_name: asset_name.to_string(),
            expected_dir_name,
            download_url: download_url.to_string(),
            checksum_url,
            size_bytes: asset.size,
            published_date,
            info_url: source.info_url_for_tag(raw_tag),
        });
    }

    out
}

fn pick_standard_archive_asset(
    assets: &[ApiAsset],
    archive_kind: ProtonArchiveKind,
    aarch64: bool,
) -> Option<&ApiAsset> {
    let matches_arch = |name: &str| {
        let lower = name.to_ascii_lowercase();
        let is_arm_asset = lower.contains("aarch64") || lower.contains("arm64");
        if aarch64 { is_arm_asset } else { !is_arm_asset }
    };

    let find_ext = |ext: &str| {
        assets.iter().find(|a| {
            let Some(name) = a.name.as_deref() else {
                return false;
            };
            a.browser_download_url.is_some()
                && name.to_ascii_lowercase().ends_with(ext)
                && matches_arch(name)
        })
    };

    match archive_kind {
        ProtonArchiveKind::TarGz => find_ext(".tar.gz").or_else(|| find_ext(".tgz")),
        ProtonArchiveKind::TarXz => find_ext(".tar.xz").or_else(|| find_ext(".txz")),
        ProtonArchiveKind::Auto => find_ext(".tar.xz")
            .or_else(|| find_ext(".tar.gz"))
            .or_else(|| find_ext(".txz"))
            .or_else(|| find_ext(".tgz")),
    }
}

fn find_matching_checksum(
    assets: &[ApiAsset],
    expected_base: &str,
    aarch64: bool,
) -> Option<String> {
    // 1. Exact stem match (`<base>.sha512sum`).
    if let Some(url) = assets.iter().find_map(|a| {
        let name = a.name.as_deref()?;
        let url = a.browser_download_url.as_deref()?;
        if name.eq_ignore_ascii_case(&format!("{expected_base}.sha512sum")) {
            Some(url.to_string())
        } else {
            None
        }
    }) {
        return Some(url);
    }

    // 2. Any `.sha512sum` matching current architecture.
    assets.iter().find_map(|a| {
        let name = a.name.as_deref()?;
        let url = a.browser_download_url.as_deref()?;
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".sha512sum") {
            return None;
        }
        let is_arm = lower.contains("aarch64") || lower.contains("arm64");
        if is_arm == aarch64 {
            Some(url.to_string())
        } else {
            None
        }
    })
}

/// Parses Proton-CachyOS releases (`proton-cachyos-<major>-<minor>-slr-<arch>.tar.xz`),
/// keeping only architectures supported by the host CPU's `hwcaps` (preferring highest arch first).
fn parse_cachyos_releases(
    source: &ProtonSourceDef,
    releases: &[ApiRelease],
    hwcaps: &HashSet<String>,
) -> Vec<ProtonReleaseEntry> {
    let mut out = Vec::new();
    let mut seen_tags: HashSet<String> = HashSet::new();

    for rel in releases {
        let Some(raw_tag) = rel.tag_name.as_deref().map(str::trim) else {
            continue;
        };
        if raw_tag.is_empty() {
            continue;
        }
        let published_date = rel
            .published_at
            .as_deref()
            .and_then(|s| s.split('T').next())
            .map(ToOwned::to_owned);

        let mut per_release: Vec<(u8, ProtonReleaseEntry)> = Vec::new();
        for asset in &rel.assets {
            let Some(name) = asset.name.as_deref() else {
                continue;
            };
            let Some(download_url) = asset.browser_download_url.as_deref() else {
                continue;
            };
            if !name.ends_with(".tar.xz") {
                continue;
            }
            let stem = name.trim_end_matches(".tar.xz");
            let parts: Vec<&str> = stem.split('-').collect();
            // Expected pattern: proton-cachyos-<major>-<minor>-slr-<arch>
            if parts.len() != 6 {
                continue;
            }
            let major = parts[2];
            let minor = parts[3];
            let arch = parts[5];
            if !hwcaps.contains(arch) {
                continue;
            }
            let display_tag = format!("{major}-{minor}-{arch}");
            if !seen_tags.insert(display_tag.clone()) {
                continue;
            }
            let checksum_url = rel.assets.iter().find_map(|ca| {
                let cname = ca.name.as_deref()?;
                if cname.ends_with(&format!("{arch}.sha512sum")) {
                    ca.browser_download_url.clone()
                } else {
                    None
                }
            });
            let arch_rank = match arch {
                "x86_64_v4" => 0,
                "x86_64_v3" => 1,
                "x86_64_v2" => 2,
                _ => 3,
            };
            per_release.push((
                arch_rank,
                ProtonReleaseEntry {
                    tag: display_tag,
                    release_tag: raw_tag.to_string(),
                    asset_name: name.to_string(),
                    expected_dir_name: stem.to_string(),
                    download_url: download_url.to_string(),
                    checksum_url,
                    size_bytes: asset.size,
                    published_date: published_date.clone(),
                    info_url: source.info_url_for_tag(raw_tag),
                },
            ));
        }

        per_release.sort_by_key(|(rank, _)| *rank);
        for (_, entry) in per_release {
            out.push(entry);
        }
    }

    out
}

/// Verifies that `file_path`'s SHA-512 hex digest matches a hash inside `checksum_text`.
pub fn verify_sha512_file(file_path: &Path, checksum_text: &str) -> Result<()> {
    let mut file = File::open(file_path).map_err(|source| GamerunError::Io {
        path: file_path.to_path_buf(),
        source,
    })?;
    let mut hasher = Sha512::new();
    let mut buf = vec![0u8; DOWNLOAD_BUF_SIZE];
    loop {
        let n = file.read(&mut buf).map_err(|source| GamerunError::Io {
            path: file_path.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let actual_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();

    let expected_matches = checksum_text
        .split_whitespace()
        .any(|tok| tok.len() == 128 && tok.eq_ignore_ascii_case(&actual_hex));

    if !expected_matches {
        return Err(GamerunError::Proton(format!(
            "SHA-512 checksum mismatch for '{}' (computed {actual_hex})",
            file_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("archive")
        )));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct InstallProtonOptions {
    pub source_id: Option<String>,
    /// When `Some(slot_name)` (e.g. `"Proton-CachyOS Latest"`), installs into a stable rolling
    /// directory and updates `compatibilitytool.vdf` to use `slot_name` as both ID and display name.
    pub rolling_slot_name: Option<String>,
    /// Shortens verbose pinned display names (e.g. CachyOS `-slr-x86_64_v3`) in `compatibilitytool.vdf`.
    pub clean_display_name: bool,
}

impl Default for InstallProtonOptions {
    fn default() -> Self {
        Self {
            source_id: None,
            rolling_slot_name: None,
            clean_display_name: true,
        }
    }
}

/// Downloads, optionally verifies SHA-512, and atomically extracts a Proton release into `install_dir`.
pub fn install_proton_release<F>(
    entry: &ProtonReleaseEntry,
    install_dir: &Path,
    options: &InstallProtonOptions,
    github_token: Option<&str>,
    is_github_source: bool,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(DownloadProgress),
{
    fs::create_dir_all(install_dir).map_err(|source| GamerunError::Io {
        path: install_dir.to_path_buf(),
        source,
    })?;

    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let safe_asset = entry
        .asset_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    let part_path = install_dir.join(format!(".dl_{pid}_{nanos}_{safe_asset}.part"));

    // 1. Stream download with progress + cancellation.
    let dl_res = stream_download(
        &entry.download_url,
        &part_path,
        entry.size_bytes,
        if is_github_source { github_token } else { None },
        cancel,
        &mut on_progress,
    );
    if let Err(err) = dl_res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    // 2. Verify SHA-512 checksum if available.
    if let Some(ref checksum_url) = entry.checksum_url {
        if cancel.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&part_path);
            return Err(GamerunError::Proton("Download cancelled".to_string()));
        }
        on_progress(DownloadProgress::VerifyingChecksum);
        let agent = build_agent(30);
        let mut req = agent.get(checksum_url).header("User-Agent", USER_AGENT);
        if is_github_source && let Some(tok) = github_token {
            req = req.header("Authorization", &format!("Bearer {tok}"));
        }
        match req.call() {
            Ok(mut resp) => {
                if let Ok(checksum_text) = resp.body_mut().read_to_string()
                    && !checksum_text.trim().is_empty()
                    && let Err(err) = verify_sha512_file(&part_path, &checksum_text)
                {
                    let _ = fs::remove_file(&part_path);
                    return Err(err);
                }
            }
            Err(err) => {
                let _ = fs::remove_file(&part_path);
                return Err(GamerunError::Proton(format!(
                    "Failed to fetch SHA-512 checksum: {err}"
                )));
            }
        }
    }

    // 3. Extract tarball safely into staging dir and promote atomically.
    let lower_asset = entry.asset_name.to_ascii_lowercase();
    let is_xz = lower_asset.ends_with(".tar.xz") || lower_asset.ends_with(".txz");
    let extract_res = extract_tar_archive_safely(
        &part_path,
        install_dir,
        &entry.expected_dir_name,
        options.rolling_slot_name.as_deref(),
        is_xz,
        cancel,
        &mut |files_extracted| {
            on_progress(DownloadProgress::Extracting { files_extracted });
        },
    );
    let _ = fs::remove_file(&part_path);

    let installed_path = extract_res?;
    on_progress(DownloadProgress::Finalizing);

    // 4. Apply rolling Latest naming or tidy pinned display name + save metadata.
    apply_post_install_naming_and_metadata(&installed_path, entry, options)?;

    Ok(installed_path)
}

pub fn apply_post_install_naming_and_metadata(
    installed_path: &Path,
    entry: &ProtonReleaseEntry,
    options: &InstallProtonOptions,
) -> Result<()> {
    let mut display_override: Option<String> = None;

    if let Some(ref slot_name) = options.rolling_slot_name {
        let trimmed = slot_name.trim();
        if !trimmed.is_empty() {
            rewrite_compatibilitytool_vdf(installed_path, Some(trimmed), trimmed)?;
        }
    } else if options.clean_display_name {
        let vdf_path = installed_path.join("compatibilitytool.vdf");
        if let Ok(text) = fs::read_to_string(&vdf_path)
            && let Some((_, orig_display)) = parse_compatibilitytool_vdf(&text)
        {
            let cleaned = format_clean_display_name(&orig_display);
            if cleaned != orig_display {
                rewrite_compatibilitytool_vdf(installed_path, None, &cleaned)?;
            }
        } else if let Some(dir_name) = installed_path.file_name().and_then(|s| s.to_str()) {
            let cleaned = format_clean_display_name(dir_name);
            if cleaned != dir_name {
                display_override = Some(cleaned);
            }
        }
    }

    let meta = ProtonToolMetadata {
        source_id: options.source_id.clone(),
        rolling_latest: options.rolling_slot_name.is_some(),
        installed_tag: Some(entry.tag.clone()),
        installed_release_tag: Some(entry.release_tag.clone()),
        installed_asset: Some(entry.asset_name.clone()),
        display_name_override: display_override,
    };
    meta.save(installed_path)?;
    Ok(())
}

fn stream_download<F>(
    url: &str,
    dest_file: &Path,
    known_size: Option<u64>,
    github_token: Option<&str>,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    // Allow generous timeout for ~500 MB archives.
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .build()
        .new_agent();

    let mut req = agent.get(url).header("User-Agent", USER_AGENT);
    if let Some(tok) = github_token {
        req = req.header("Authorization", &format!("Bearer {tok}"));
    }

    let mut resp = req
        .call()
        .map_err(|e| GamerunError::Proton(format!("Download failed: {e}")))?;

    let header_size = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    let total_bytes = header_size.or(known_size);

    let mut out = File::create(dest_file).map_err(|source| GamerunError::Io {
        path: dest_file.to_path_buf(),
        source,
    })?;
    let mut reader = resp.body_mut().as_reader();
    let mut buf = vec![0u8; DOWNLOAD_BUF_SIZE];
    let mut downloaded = 0u64;
    let started = Instant::now();
    let mut last_emit = Instant::now();

    on_progress(DownloadProgress::Downloading {
        downloaded_bytes: 0,
        total_bytes,
        speed_bps: 0,
    });

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(GamerunError::Proton("Download cancelled".to_string()));
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| GamerunError::Proton(format!("Download interrupted: {e}")))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])
            .map_err(|source| GamerunError::Io {
                path: dest_file.to_path_buf(),
                source,
            })?;
        downloaded = downloaded.saturating_add(n as u64);

        if last_emit.elapsed() >= Duration::from_millis(120) {
            let elapsed = started.elapsed().as_secs_f64().max(0.05);
            let speed_bps = (downloaded as f64 / elapsed) as u64;
            on_progress(DownloadProgress::Downloading {
                downloaded_bytes: downloaded,
                total_bytes,
                speed_bps,
            });
            last_emit = Instant::now();
        }
    }

    let elapsed = started.elapsed().as_secs_f64().max(0.05);
    on_progress(DownloadProgress::Downloading {
        downloaded_bytes: downloaded,
        total_bytes,
        speed_bps: (downloaded as f64 / elapsed) as u64,
    });

    out.flush().map_err(|source| GamerunError::Io {
        path: dest_file.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Safely extracts a `.tar.gz` or `.tar.xz` archive into a staging directory inside `dest_parent`,
/// blocking path traversal and escaping symlinks while preserving Unix modes and relative symlinks,
/// then atomically moves the extracted Proton directory into place.
pub fn extract_tar_archive_safely(
    archive_path: &Path,
    dest_parent: &Path,
    fallback_dir_name: &str,
    override_final_dir_name: Option<&str>,
    is_xz: bool,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(usize),
) -> Result<PathBuf> {
    fs::create_dir_all(dest_parent).map_err(|source| GamerunError::Io {
        path: dest_parent.to_path_buf(),
        source,
    })?;

    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = dest_parent.join(format!(".proton_stage_{pid}_{nanos}"));
    fs::create_dir_all(&staging).map_err(|source| GamerunError::Io {
        path: staging.clone(),
        source,
    })?;

    let file = File::open(archive_path).map_err(|source| GamerunError::Io {
        path: archive_path.to_path_buf(),
        source,
    })?;
    let buf_reader = BufReader::with_capacity(DOWNLOAD_BUF_SIZE, file);

    let extract_res = if is_xz {
        let xz = XzReader::new(buf_reader, true);
        extract_tar_stream(xz, &staging, cancel, on_progress)
    } else {
        let gz = GzDecoder::new(buf_reader);
        extract_tar_stream(gz, &staging, cancel, on_progress)
    };

    if let Err(err) = extract_res {
        let _ = fs::remove_dir_all(&staging);
        return Err(err);
    }

    // Determine final directory name: if the archive has a single top-level directory
    // (standard for GE-Proton, Proton-CachyOS, Proton-EM, dwproton), promote it directly.
    let top_entries: Vec<PathBuf> = fs::read_dir(&staging)
        .map_err(|source| GamerunError::Io {
            path: staging.clone(),
            source,
        })?
        .flatten()
        .map(|e| e.path())
        .collect();

    let (source_to_move, detected_name) = if top_entries.len() == 1 && top_entries[0].is_dir() {
        let inner = top_entries[0].clone();
        let name = inner
            .file_name()
            .and_then(|s| s.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| fallback_dir_name.to_string());
        (inner, name)
    } else {
        (staging.clone(), fallback_dir_name.to_string())
    };

    let final_name = override_final_dir_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(detected_name);

    let safe_final_name = safe_single_segment(&final_name).ok_or_else(|| {
        GamerunError::Proton(format!("Invalid target directory name '{final_name}'"))
    })?;
    let final_dest = dest_parent.join(safe_final_name);

    if final_dest.exists() {
        fs::remove_dir_all(&final_dest).map_err(|source| {
            let _ = fs::remove_dir_all(&staging);
            GamerunError::Io {
                path: final_dest.clone(),
                source,
            }
        })?;
    }

    fs::rename(&source_to_move, &final_dest).map_err(|source| {
        let _ = fs::remove_dir_all(&staging);
        GamerunError::Io {
            path: final_dest.clone(),
            source,
        }
    })?;

    if source_to_move != staging {
        let _ = fs::remove_dir_all(&staging);
    }

    Ok(final_dest)
}

fn extract_tar_stream<R: Read>(
    reader: R,
    staging: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(usize),
) -> Result<()> {
    let mut archive = Archive::new(reader);
    let mut count = 0usize;
    let mut last_emit = Instant::now();

    let entries = archive
        .entries()
        .map_err(|e| GamerunError::Proton(format!("Invalid tar archive: {e}")))?;

    for entry_res in entries {
        if cancel.load(Ordering::Relaxed) {
            return Err(GamerunError::Proton("Extraction cancelled".to_string()));
        }
        let mut entry =
            entry_res.map_err(|e| GamerunError::Proton(format!("Tar entry error: {e}")))?;
        let raw_path = entry
            .path()
            .map_err(|e| GamerunError::Proton(format!("Invalid tar entry path: {e}")))?
            .into_owned();
        let Some(rel_path) = sanitize_tar_rel_path(&raw_path) else {
            return Err(GamerunError::Proton(format!(
                "Unsafe archive entry path rejected: {}",
                raw_path.display()
            )));
        };

        let target = staging.join(&rel_path);
        let entry_type = entry.header().entry_type();
        let mode = entry.header().mode().ok();

        match entry_type {
            EntryType::Directory => {
                fs::create_dir_all(&target).map_err(|source| GamerunError::Io {
                    path: target.clone(),
                    source,
                })?;
                if let Some(m) = mode {
                    // Keep owner rwx so subsequent files can be extracted inside.
                    let _ = fs::set_permissions(
                        &target,
                        fs::Permissions::from_mode((m & 0o7777) | 0o700),
                    );
                }
            }
            EntryType::Regular | EntryType::Continuous => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|source| GamerunError::Io {
                        path: parent.to_path_buf(),
                        source,
                    })?;
                }
                if target.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&target);
                }
                let mut out = File::create(&target).map_err(|source| GamerunError::Io {
                    path: target.clone(),
                    source,
                })?;
                io::copy(&mut entry, &mut out).map_err(|source| GamerunError::Io {
                    path: target.clone(),
                    source,
                })?;
                if let Some(m) = mode {
                    let _ = fs::set_permissions(&target, fs::Permissions::from_mode(m & 0o7777));
                }
            }
            EntryType::Symlink => {
                let link_target = entry
                    .link_name()
                    .map_err(|e| GamerunError::Proton(format!("Invalid symlink target: {e}")))?
                    .ok_or_else(|| {
                        GamerunError::Proton(format!(
                            "Symlink '{}' missing target",
                            rel_path.display()
                        ))
                    })?
                    .into_owned();
                if !is_safe_symlink_target(&rel_path, &link_target) {
                    return Err(GamerunError::Proton(format!(
                        "Unsafe symlink target rejected: {} -> {}",
                        rel_path.display(),
                        link_target.display()
                    )));
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|source| GamerunError::Io {
                        path: parent.to_path_buf(),
                        source,
                    })?;
                }
                if target.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&target);
                }
                symlink(&link_target, &target).map_err(|source| GamerunError::Io {
                    path: target.clone(),
                    source,
                })?;
            }
            EntryType::Link => {
                let link_target = entry
                    .link_name()
                    .map_err(|e| GamerunError::Proton(format!("Invalid hardlink target: {e}")))?
                    .ok_or_else(|| {
                        GamerunError::Proton(format!(
                            "Hardlink '{}' missing target",
                            rel_path.display()
                        ))
                    })?
                    .into_owned();
                let Some(safe_link_rel) = sanitize_tar_rel_path(&link_target) else {
                    return Err(GamerunError::Proton(format!(
                        "Unsafe hardlink target rejected: {}",
                        link_target.display()
                    )));
                };
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|source| GamerunError::Io {
                        path: parent.to_path_buf(),
                        source,
                    })?;
                }
                let src = staging.join(safe_link_rel);
                if target.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&target);
                }
                if src.exists() {
                    fs::hard_link(&src, &target).map_err(|source| GamerunError::Io {
                        path: target.clone(),
                        source,
                    })?;
                }
            }
            // Skip PAX/GNU extended headers, FIFOs, device nodes, etc.
            _ => continue,
        }

        count += 1;
        if last_emit.elapsed() >= Duration::from_millis(120) {
            on_progress(count);
            last_emit = Instant::now();
        }
    }

    on_progress(count);
    Ok(())
}

/// Validates and normalizes an archive relative path against traversal (`..`, `/`, prefix).
fn sanitize_tar_rel_path(raw: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in raw.components() {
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

/// Ensures a symlink target is relative and resolves lexically inside the extraction root.
fn is_safe_symlink_target(link_rel_path: &Path, target: &Path) -> bool {
    if target.is_absolute() {
        return false;
    }
    let mut depth: isize = 0;
    if let Some(parent) = link_rel_path.parent() {
        for comp in parent.components() {
            if matches!(comp, Component::Normal(_)) {
                depth += 1;
            }
        }
    }
    for comp in target.components() {
        match comp {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

fn safe_single_segment(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return None;
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return None;
    }
    Some(trimmed.to_string())
}
