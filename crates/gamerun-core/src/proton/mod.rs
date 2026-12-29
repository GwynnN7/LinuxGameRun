pub mod catalog;
#[cfg(feature = "proton-net")]
pub mod download;
pub mod install;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{Config, home_dir_fallback};

pub const SOURCE_ID_GE_PROTON: &str = "ge-proton";
pub const SOURCE_ID_PROTON_CACHYOS: &str = "proton-cachyos";
pub const SOURCE_ID_PROTON_EM: &str = "proton-em";
pub const SOURCE_ID_DWPROTON: &str = "dwproton";

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProtonSourceApiKind {
    #[default]
    GithubReleases,
    GiteaReleases,
}

impl ProtonSourceApiKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::GithubReleases => "GitHub Releases",
            Self::GiteaReleases => "Gitea / Forgejo Releases",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProtonArchiveKind {
    #[default]
    Auto,
    TarGz,
    TarXz,
}

impl ProtonArchiveKind {
    pub fn extension_hint(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::TarGz => Some(".tar.gz"),
            Self::TarXz => Some(".tar.xz"),
        }
    }
}

/// Declarative definition of a Proton compatibility tool release source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtonSourceDef {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub api_kind: ProtonSourceApiKind,
    /// For `GithubReleases`: `"owner/repo"`.
    /// For `GiteaReleases`: full releases API URL, e.g. `"https://dawn.wine/api/v1/repos/dawn-winery/dwproton/releases"`.
    pub repo: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub info_base_url: String,
    #[serde(default)]
    pub archive_kind: ProtonArchiveKind,
    #[serde(default, skip_serializing_if = "is_false")]
    pub cachyos_hwcaps: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(skip)]
    pub is_builtin: bool,
}

impl ProtonSourceDef {
    /// Canonical rolling-slot name used when installing a source in "Track Latest" mode.
    pub fn latest_slot_name(&self) -> String {
        match self.id.as_str() {
            SOURCE_ID_GE_PROTON => "Proton-GE Latest".to_string(),
            SOURCE_ID_PROTON_CACHYOS => "Proton-CachyOS Latest".to_string(),
            SOURCE_ID_PROTON_EM => "Proton-EM Latest".to_string(),
            SOURCE_ID_DWPROTON => "dwproton Latest".to_string(),
            _ => format!("{} Latest", self.name.trim()),
        }
    }

    pub fn info_url_for_tag(&self, tag: &str) -> Option<String> {
        let base = self.info_base_url.trim();
        if !base.is_empty() {
            return Some(format!("{}{tag}", base));
        }
        match self.api_kind {
            ProtonSourceApiKind::GithubReleases => {
                let repo = self.repo.trim().trim_matches('/');
                if repo.contains('/') {
                    Some(format!("https://github.com/{repo}/releases/tag/{tag}"))
                } else {
                    None
                }
            }
            ProtonSourceApiKind::GiteaReleases => None,
        }
    }
}

pub fn builtin_proton_sources() -> Vec<ProtonSourceDef> {
    vec![
        ProtonSourceDef {
            id: SOURCE_ID_GE_PROTON.to_string(),
            name: "GE-Proton".to_string(),
            description: "GloriousEggroll's community Proton build with media codecs, game fixes, and latest Wine/DXVK/VKD3D updates.".to_string(),
            api_kind: ProtonSourceApiKind::GithubReleases,
            repo: "GloriousEggroll/proton-ge-custom".to_string(),
            info_base_url: "https://github.com/GloriousEggroll/proton-ge-custom/releases/tag/".to_string(),
            archive_kind: ProtonArchiveKind::TarGz,
            cachyos_hwcaps: false,
            enabled: true,
            is_builtin: true,
        },
        ProtonSourceDef {
            id: SOURCE_ID_PROTON_CACHYOS.to_string(),
            name: "Proton-CachyOS".to_string(),
            description: "CachyOS Steam Linux Runtime Proton builds optimized for x86_64 / x86_64_v3 / x86_64_v4 CPUs.".to_string(),
            api_kind: ProtonSourceApiKind::GithubReleases,
            repo: "CachyOS/proton-cachyos".to_string(),
            info_base_url: "https://github.com/CachyOS/proton-cachyos/releases/tag/".to_string(),
            archive_kind: ProtonArchiveKind::TarXz,
            cachyos_hwcaps: true,
            enabled: true,
            is_builtin: true,
        },
        ProtonSourceDef {
            id: SOURCE_ID_PROTON_EM.to_string(),
            name: "Proton-EM".to_string(),
            description: "Etaash-mathamsetty's Proton fork with Wine-Wayland and AMD FSR4 patches.".to_string(),
            api_kind: ProtonSourceApiKind::GithubReleases,
            repo: "Etaash-mathamsetty/Proton".to_string(),
            info_base_url: "https://github.com/Etaash-mathamsetty/Proton/releases/tag/".to_string(),
            archive_kind: ProtonArchiveKind::TarXz,
            cachyos_hwcaps: false,
            enabled: true,
            is_builtin: true,
        },
        ProtonSourceDef {
            id: SOURCE_ID_DWPROTON.to_string(),
            name: "dwproton".to_string(),
            description: "Dawn Winery's custom Proton fork with targeted fixes for modern titles.".to_string(),
            api_kind: ProtonSourceApiKind::GiteaReleases,
            repo: "https://dawn.wine/api/v1/repos/dawn-winery/dwproton/releases".to_string(),
            info_base_url: "https://dawn.wine/dawn-winery/dwproton/releases/tag/".to_string(),
            archive_kind: ProtonArchiveKind::TarXz,
            cachyos_hwcaps: false,
            enabled: true,
            is_builtin: true,
        },
    ]
}

/// Persisted under `[proton]` in `config.toml`.
/// Scalar fields precede array-of-tables (`custom_sources`) to satisfy TOML serialization order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProtonConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_install_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_sources: Vec<ProtonSourceDef>,
}

impl ProtonConfig {
    pub fn is_default(&self) -> bool {
        self.github_token_trimmed().is_none()
            && self.custom_install_dir_path().is_none()
            && self.custom_sources.is_empty()
    }

    pub fn github_token_trimmed(&self) -> Option<&str> {
        self.github_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn custom_install_dir_path(&self) -> Option<PathBuf> {
        self.custom_install_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }

    /// Returns built-in sources merged with any user `custom_sources`.
    /// A custom source with the same `id` overrides the built-in entry.
    pub fn effective_sources(&self) -> Vec<ProtonSourceDef> {
        let mut sources = builtin_proton_sources();
        for custom in &self.custom_sources {
            if let Some(existing) = sources
                .iter_mut()
                .find(|s| s.id.eq_ignore_ascii_case(&custom.id))
            {
                let mut replacement = custom.clone();
                replacement.is_builtin = false;
                *existing = replacement;
            } else {
                let mut added = custom.clone();
                added.is_builtin = false;
                sources.push(added);
            }
        }
        sources
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtonTargetKind {
    Steam,
    Heroic,
    Custom,
}

impl ProtonTargetKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Steam => "steam",
            Self::Heroic => "heroic",
            Self::Custom => "custom",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Heroic => "Heroic",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtonTarget {
    pub kind: ProtonTargetKind,
    pub label: String,
    pub install_dir: PathBuf,
    pub exists: bool,
}

/// Persistent data root for Proton catalog metadata (`~/.local/share/gamerun/proton`).
pub fn proton_data_root() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| home_dir_fallback().join(".local/share"))
        .join("gamerun")
        .join("proton")
}

/// Detects available Proton installation targets for Steam, Heroic, and any configured custom dir.
pub fn detect_proton_targets(
    config: &Config,
    steam_root: Option<&Path>,
    heroic_config: Option<&Path>,
) -> Vec<ProtonTarget> {
    let mut targets = Vec::new();

    if let Some(steam) = steam_root {
        let dir = steam.join("compatibilitytools.d");
        targets.push(ProtonTarget {
            kind: ProtonTargetKind::Steam,
            label: "Steam".to_string(),
            exists: dir.is_dir(),
            install_dir: dir,
        });
    }

    if let Some(heroic) = heroic_config {
        let dir = heroic.join("tools").join("proton");
        targets.push(ProtonTarget {
            kind: ProtonTargetKind::Heroic,
            label: "Heroic Proton".to_string(),
            exists: dir.is_dir(),
            install_dir: dir,
        });
    }

    if let Some(custom_dir) = config.proton.custom_install_dir_path() {
        targets.push(ProtonTarget {
            kind: ProtonTargetKind::Custom,
            label: "Custom Directory".to_string(),
            exists: custom_dir.is_dir(),
            install_dir: custom_dir,
        });
    }

    targets
}
