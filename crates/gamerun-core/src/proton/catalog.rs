use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::atomic_write;
use crate::error::{GamerunError, Result};

pub const PROTON_CATALOG_FILE_NAME: &str = "catalog.json";
pub const PROTON_CATALOG_COOLDOWN_SECS: i64 = 15 * 60;
pub const MAX_PROTON_RELEASES_PER_SOURCE: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtonReleaseEntry {
    /// Display/selection tag (e.g. `GE-Proton9-25` or `10.0-20260201-x86_64_v3`).
    pub tag: String,
    /// Actual upstream GitHub/Gitea release tag name (for release notes links).
    pub release_tag: String,
    /// Asset filename (e.g. `GE-Proton9-25.tar.gz`).
    pub asset_name: String,
    /// Expected extracted directory name (asset name minus `.tar.gz`/`.tar.xz`).
    pub expected_dir_name: String,
    pub download_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProtonCatalog {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_unix: Option<i64>,
    #[serde(default)]
    pub sources: BTreeMap<String, Vec<ProtonReleaseEntry>>,
}

impl ProtonCatalog {
    pub fn catalog_path(data_root: &Path) -> PathBuf {
        data_root.join(PROTON_CATALOG_FILE_NAME)
    }

    pub fn load(data_root: &Path) -> Self {
        let path = Self::catalog_path(data_root);
        let Ok(content) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut catalog: Self = serde_json::from_str(&content).unwrap_or_default();
        catalog.enforce_caps();
        catalog
    }

    pub fn enforce_caps(&mut self) {
        for entries in self.sources.values_mut() {
            entries.truncate(MAX_PROTON_RELEASES_PER_SOURCE);
        }
    }

    pub fn save(&self, data_root: &Path) -> Result<()> {
        let path = Self::catalog_path(data_root);
        let bytes = serde_json::to_vec_pretty(self).map_err(|source| GamerunError::JsonParse {
            path: path.clone(),
            source,
        })?;
        atomic_write(&path, &bytes)
    }

    pub fn is_within_cooldown(&self, now_unix: i64) -> bool {
        self.last_checked_unix
            .is_some_and(|last| now_unix.saturating_sub(last) < PROTON_CATALOG_COOLDOWN_SECS)
    }

    pub fn entries_for_source(&self, source_id: &str) -> &[ProtonReleaseEntry] {
        self.sources
            .get(source_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn total_release_count(&self) -> usize {
        self.sources.values().map(Vec::len).sum()
    }
}

/// Strips `.tar.gz`, `.tar.xz`, `.tgz`, `.txz` suffix from an archive asset filename.
pub fn strip_tar_archive_ext(filename: &str) -> String {
    let lower = filename.to_ascii_lowercase();
    for ext in [".tar.gz", ".tar.xz", ".tgz", ".txz"] {
        if lower.ends_with(ext) {
            return filename[..filename.len() - ext.len()].to_string();
        }
    }
    filename.to_string()
}

/// Parses x86-64 microarchitecture capability levels (`x86_64`, `x86_64_v2`, `x86_64_v3`, `x86_64_v4`)
/// from Linux `/proc/cpuinfo` text.
pub fn parse_x86_hwcaps_from_cpuinfo(cpuinfo: &str) -> HashSet<String> {
    let mut caps = HashSet::new();
    caps.insert("x86_64".to_string());

    let mut flags: HashSet<&str> = HashSet::new();
    for line in cpuinfo.lines() {
        if let Some(rest) = line.strip_prefix("flags")
            && let Some((_, rhs)) = rest.split_once(':')
        {
            for tok in rhs.split_whitespace() {
                flags.insert(tok);
            }
            break;
        }
    }

    let has_all = |req: &[&str]| req.iter().all(|f| flags.contains(f));
    let v2 = ["sse4_1", "sse4_2", "ssse3"];
    let v3 = ["sse4_1", "sse4_2", "ssse3", "avx", "avx2"];
    let v4 = [
        "sse4_1", "sse4_2", "ssse3", "avx", "avx2", "avx512f", "avx512bw", "avx512cd", "avx512dq",
        "avx512vl",
    ];

    if has_all(&v2) {
        caps.insert("x86_64_v2".to_string());
    }
    if has_all(&v3) {
        caps.insert("x86_64_v3".to_string());
    }
    if has_all(&v4) {
        caps.insert("x86_64_v4".to_string());
    }
    caps
}

pub fn detect_system_x86_hwcaps() -> HashSet<String> {
    match fs::read_to_string("/proc/cpuinfo") {
        Ok(content) => parse_x86_hwcaps_from_cpuinfo(&content),
        Err(_) => HashSet::from(["x86_64".to_string()]),
    }
}

pub fn is_aarch64_host() -> bool {
    cfg!(target_arch = "aarch64")
}
