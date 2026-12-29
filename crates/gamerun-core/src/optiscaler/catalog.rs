use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::atomic_write;
use crate::error::{GamerunError, Result};
use crate::optiscaler::{Fsr4Variant, OptiScalerChannel};

pub const CATALOG_FILE_NAME: &str = "catalog.json";
pub const CATALOG_COOLDOWN_SECS: i64 = 15 * 60;

// Catalog listing caps (newest N releases kept per category).
pub const MAX_STABLE_CATALOG_ENTRIES: usize = 5;
pub const MAX_BETA_CATALOG_ENTRIES: usize = 5;
pub const MAX_NIGHTLY_CATALOG_ENTRIES: usize = 3;
// Higher cap for FSR 4 because a single release ships ~8–10 GPU/Lite/Exact variants.
pub const MAX_FSR4_CATALOG_ENTRIES: usize = 15;
pub const MAX_COMPONENT_CATALOG_ENTRIES: usize = 5;

// Local disk cache caps (older extracted directories are auto-pruned on new downloads).
pub const MAX_CACHED_RELEASES: usize = 2;
pub const MAX_CACHED_NIGHTLIES: usize = 1;
pub const MAX_CACHED_FSR4: usize = 3;
pub const MAX_CACHED_COMPONENTS: usize = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseEntry {
    pub tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    #[serde(default)]
    pub is_prerelease: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OptiScalerCatalog {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_unix: Option<i64>,
    #[serde(default)]
    pub stable: Vec<ReleaseEntry>,
    #[serde(default)]
    pub beta: Vec<ReleaseEntry>,
    #[serde(default)]
    pub nightly: Vec<ReleaseEntry>,
    #[serde(default)]
    pub fsr4_int8: Vec<ReleaseEntry>,
    #[serde(default)]
    pub fsr4_fp8: Vec<ReleaseEntry>,
    #[serde(default)]
    pub fakenvapi: Vec<ReleaseEntry>,
    #[serde(default)]
    pub optipatcher: Vec<ReleaseEntry>,
    #[serde(default)]
    pub nukem_fg: Vec<ReleaseEntry>,
    #[serde(default)]
    pub streamline: Vec<ReleaseEntry>,
    #[serde(default)]
    pub xefg_unlock: Vec<ReleaseEntry>,
    #[serde(default)]
    pub dlss_enabler: Vec<ReleaseEntry>,
}

impl OptiScalerCatalog {
    pub fn catalog_path(data_root: &Path) -> PathBuf {
        data_root.join(CATALOG_FILE_NAME)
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

    /// Truncates every release list to its configured cap so older releases never clutter the UI.
    pub fn enforce_caps(&mut self) {
        self.stable.truncate(MAX_STABLE_CATALOG_ENTRIES);
        self.beta.truncate(MAX_BETA_CATALOG_ENTRIES);
        self.nightly.truncate(MAX_NIGHTLY_CATALOG_ENTRIES);
        self.fsr4_int8.truncate(MAX_FSR4_CATALOG_ENTRIES);
        self.fsr4_fp8.truncate(MAX_FSR4_CATALOG_ENTRIES);
        self.fakenvapi.truncate(MAX_COMPONENT_CATALOG_ENTRIES);
        self.optipatcher.truncate(MAX_COMPONENT_CATALOG_ENTRIES);
        self.nukem_fg.truncate(MAX_COMPONENT_CATALOG_ENTRIES);
        self.streamline.truncate(MAX_COMPONENT_CATALOG_ENTRIES);
        self.xefg_unlock.truncate(MAX_COMPONENT_CATALOG_ENTRIES);
        self.dlss_enabler.truncate(MAX_COMPONENT_CATALOG_ENTRIES);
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
            .is_some_and(|last| now_unix.saturating_sub(last) < CATALOG_COOLDOWN_SECS)
    }

    pub fn channel_entries(&self, channel: OptiScalerChannel) -> &[ReleaseEntry] {
        match channel {
            OptiScalerChannel::Stable => &self.stable,
            OptiScalerChannel::Beta => &self.beta,
            OptiScalerChannel::Nightly => &self.nightly,
        }
    }

    pub fn fsr4_entries(&self, variant: Fsr4Variant) -> &[ReleaseEntry] {
        match variant {
            Fsr4Variant::Int8 => &self.fsr4_int8,
            Fsr4Variant::Fp8 => &self.fsr4_fp8,
        }
    }

    pub fn latest_optiscaler_tag(&self, channel: OptiScalerChannel) -> Option<&str> {
        let entries = self.channel_entries(channel);
        match channel {
            OptiScalerChannel::Stable => entries
                .iter()
                .find(|e| !e.is_prerelease)
                .or_else(|| entries.first())
                .map(|e| e.tag.as_str()),
            OptiScalerChannel::Beta | OptiScalerChannel::Nightly => {
                entries.first().map(|e| e.tag.as_str())
            }
        }
    }

    pub fn latest_fsr4_tag(&self, variant: Fsr4Variant) -> Option<&str> {
        self.fsr4_entries(variant).first().map(|e| e.tag.as_str())
    }

    pub fn latest_component_tag(&self, component: ComponentKind) -> Option<&str> {
        self.component_entries(component)
            .first()
            .map(|e| e.tag.as_str())
    }

    pub fn component_entries(&self, component: ComponentKind) -> &[ReleaseEntry] {
        match component {
            ComponentKind::Fakenvapi => &self.fakenvapi,
            ComponentKind::OptiPatcher => &self.optipatcher,
            ComponentKind::NukemFg => &self.nukem_fg,
            ComponentKind::Streamline => &self.streamline,
            ComponentKind::XeFgUnlock => &self.xefg_unlock,
            ComponentKind::DlssEnabler => &self.dlss_enabler,
        }
    }

    /// Replaces `nightly` with the newest releases capped to `max`
    /// so nightly builds don't accumulate endlessly in the catalog.
    pub fn replace_capped(existing: &mut Vec<ReleaseEntry>, fetched: Vec<ReleaseEntry>, max: usize) {
        if fetched.is_empty() {
            existing.truncate(max);
            return;
        }
        *existing = fetched.into_iter().take(max).collect();
    }

    /// Merges newly fetched releases into `existing`, keeping newly fetched order at the front
    /// while preserving previously cached tags that were not returned (e.g. older releases).
    pub fn merge_entries(existing: &mut Vec<ReleaseEntry>, fetched: Vec<ReleaseEntry>) {
        if fetched.is_empty() {
            return;
        }
        let mut merged = fetched;
        for old in existing.drain(..) {
            if !merged
                .iter()
                .any(|e| e.tag.eq_ignore_ascii_case(&old.tag))
            {
                merged.push(old);
            }
        }
        *existing = merged;
    }

    /// Resolves `"latest"` (or an explicit tag) for OptiScaler, checking remote catalog first
    /// and falling back to locally cached builds so offline launches always work.
    pub fn resolve_optiscaler_tag(
        &self,
        data_root: &Path,
        channel: OptiScalerChannel,
        requested: &str,
    ) -> Option<String> {
        let trimmed = requested.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
            return None;
        }
        if !trimmed.eq_ignore_ascii_case("latest") {
            return Some(trimmed.to_string());
        }
        // Prefer latest catalog tag if cached locally, else newest downloaded tag, else catalog latest.
        if let Some(latest) = self.latest_optiscaler_tag(channel) {
            if optiscaler_build_dir(data_root, channel, latest).is_dir() {
                return Some(latest.to_string());
            }
        }
        let downloaded = list_downloaded_optiscaler_tags(data_root, channel);
        if let Some(first_local) = downloaded.into_iter().next() {
            return Some(first_local);
        }
        self.latest_optiscaler_tag(channel).map(ToOwned::to_owned)
    }

    pub fn resolve_fsr4_tag(
        &self,
        data_root: &Path,
        variant: Fsr4Variant,
        requested: &str,
    ) -> Option<String> {
        let trimmed = requested.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
            return None;
        }
        if !trimmed.eq_ignore_ascii_case("latest") {
            return Some(trimmed.to_string());
        }
        if let Some(latest) = self.latest_fsr4_tag(variant) {
            if fsr4_cache_dir(data_root, variant, latest).is_dir() {
                return Some(latest.to_string());
            }
        }
        let downloaded = list_downloaded_fsr4_tags(data_root, variant);
        if let Some(first_local) = downloaded.into_iter().next() {
            return Some(first_local);
        }
        self.latest_fsr4_tag(variant).map(ToOwned::to_owned)
    }

    pub fn resolve_component_tag(
        &self,
        data_root: &Path,
        component: ComponentKind,
        requested: &str,
    ) -> Option<String> {
        let trimmed = requested.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
            return None;
        }
        if !trimmed.eq_ignore_ascii_case("latest") {
            return Some(trimmed.to_string());
        }
        if let Some(latest) = self.latest_component_tag(component) {
            if component_cache_dir(data_root, component, latest).is_dir() {
                return Some(latest.to_string());
            }
        }
        let downloaded = list_downloaded_component_tags(data_root, component);
        if let Some(first_local) = downloaded.into_iter().next() {
            return Some(first_local);
        }
        self.latest_component_tag(component).map(ToOwned::to_owned)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    Fakenvapi,
    OptiPatcher,
    NukemFg,
    Streamline,
    XeFgUnlock,
    DlssEnabler,
}

impl ComponentKind {
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Fakenvapi => "fakenvapi",
            Self::OptiPatcher => "optipatcher",
            Self::NukemFg => "nukem_fg",
            Self::Streamline => "streamline",
            Self::XeFgUnlock => "xefg_unlock",
            Self::DlssEnabler => "dlss_enabler",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Fakenvapi => "Fakenvapi",
            Self::OptiPatcher => "OptiPatcher",
            Self::NukemFg => "Nukem DLSSG-to-FSR3",
            Self::Streamline => "NVIDIA Streamline",
            Self::XeFgUnlock => "XeFGUnlock",
            Self::DlssEnabler => "DLSS Enabler",
        }
    }
}

pub fn sanitize_tag_segment(tag: &str) -> String {
    let mut out = String::with_capacity(tag.len());
    for ch in tag.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('.').to_string();
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed
    }
}

pub fn optiscaler_build_dir(
    data_root: &Path,
    channel: OptiScalerChannel,
    tag: &str,
) -> PathBuf {
    if let Some(custom_name) = tag.strip_prefix("custom:") {
        return data_root
            .join("builds")
            .join("custom")
            .join(sanitize_tag_segment(custom_name));
    }
    data_root
        .join("builds")
        .join(channel.as_str())
        .join(sanitize_tag_segment(tag))
}

pub fn fsr4_cache_dir(data_root: &Path, variant: Fsr4Variant, tag: &str) -> PathBuf {
    if let Some(custom_name) = tag.strip_prefix("custom:") {
        return data_root
            .join("fsr4")
            .join("custom")
            .join(sanitize_tag_segment(custom_name));
    }
    data_root
        .join("fsr4")
        .join(variant.as_str())
        .join(sanitize_tag_segment(tag))
}

pub fn component_cache_dir(data_root: &Path, component: ComponentKind, tag: &str) -> PathBuf {
    data_root
        .join(component.dir_name())
        .join(sanitize_tag_segment(tag))
}

pub fn list_downloaded_optiscaler_tags(
    data_root: &Path,
    channel: OptiScalerChannel,
) -> Vec<String> {
    let mut tags = list_nonempty_subdirs(&data_root.join("builds").join(channel.as_str()));
    for custom in list_nonempty_subdirs(&data_root.join("builds").join("custom")) {
        tags.push(format!("custom:{custom}"));
    }
    tags
}

pub fn list_downloaded_fsr4_tags(data_root: &Path, variant: Fsr4Variant) -> Vec<String> {
    let mut tags = list_nonempty_subdirs(&data_root.join("fsr4").join(variant.as_str()));
    for custom in list_nonempty_subdirs(&data_root.join("fsr4").join("custom")) {
        tags.push(format!("custom:{custom}"));
    }
    tags
}

pub fn list_downloaded_component_tags(data_root: &Path, component: ComponentKind) -> Vec<String> {
    list_nonempty_subdirs(&data_root.join(component.dir_name()))
}

fn list_nonempty_subdirs(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items: Vec<(std::time::SystemTime, String)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let has_files = fs::read_dir(&path)
            .ok()
            .and_then(|mut it| it.next())
            .is_some();
        if !has_files {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        items.push((mtime, name));
    }
    // Newest modified first.
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    items.into_iter().map(|(_, n)| n).collect()
}

/// Formats raw GitHub FSR 4 tags (e.g. `FSR_4.1.2_RX7000_Exact`) into clean labels
/// (`FSR 4.1.2 RX7000 Exact`).
pub fn format_fsr4_display_label(tag: &str) -> String {
    if let Some(custom) = tag.strip_prefix("custom:") {
        return format!("Custom: {custom}");
    }
    tag.replace('_', " ").trim().to_string()
}

/// Imports a user-supplied local folder as a `custom:<name>` OptiScaler build.
pub fn import_custom_optiscaler_dir(
    data_root: &Path,
    name: &str,
    source_dir: &Path,
) -> Result<String> {
    let clean = sanitize_tag_segment(name);
    let tag = format!("custom:{clean}");
    let dest = optiscaler_build_dir(data_root, OptiScalerChannel::Stable, &tag);
    if dest.exists() {
        let _ = fs::remove_dir_all(&dest);
    }
    copy_dir_recursive(source_dir, &dest)?;
    Ok(tag)
}

/// Imports a user-supplied local `.dll` file (or folder of DLLs) as a `custom:<name>` FSR 4 override.
pub fn import_custom_fsr4_path(
    data_root: &Path,
    name: &str,
    source_path: &Path,
) -> Result<String> {
    let clean = sanitize_tag_segment(name);
    let tag = format!("custom:{clean}");
    let dest = fsr4_cache_dir(data_root, Fsr4Variant::Int8, &tag);
    if dest.exists() {
        let _ = fs::remove_dir_all(&dest);
    }
    fs::create_dir_all(&dest).map_err(|source| GamerunError::Io {
        path: dest.clone(),
        source,
    })?;
    if source_path.is_dir() {
        copy_dir_recursive(source_path, &dest)?;
    } else if source_path.is_file() {
        let fname = source_path
            .file_name()
            .ok_or_else(|| GamerunError::OptiScaler("Invalid FSR 4 DLL path".to_string()))?;
        let target = dest.join(fname);
        fs::copy(source_path, &target).map_err(|source| GamerunError::Io {
            path: target,
            source,
        })?;
    } else {
        return Err(GamerunError::OptiScaler(format!(
            "Source path does not exist: {}",
            source_path.display()
        )));
    }
    Ok(tag)
}

pub(crate) fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst).map_err(|source| GamerunError::Io {
        path: dst.to_path_buf(),
        source,
    })?;
    let entries = fs::read_dir(src).map_err(|source| GamerunError::Io {
        path: src.to_path_buf(),
        source,
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else if path.is_file() {
            fs::copy(&path, &target).map_err(|source| GamerunError::Io {
                path: target,
                source,
            })?;
        }
    }
    Ok(())
}
