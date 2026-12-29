pub mod catalog;
pub mod detect;
#[cfg(feature = "optiscaler-net")]
pub mod download;
pub mod ini;
pub mod install;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{default_data_dir, default_state_dir, sanitize_slug};

pub const PROXY_DLL_OPTIONS: &[&str] = &[
    "dxgi.dll",
    "winmm.dll",
    "version.dll",
    "d3d12.dll",
    "dbghelp.dll",
    "wininet.dll",
    "winhttp.dll",
];

pub const DEFAULT_SOURCE_STABLE: &str = "optiscaler/OptiScaler";
pub const DEFAULT_SOURCE_BETA: &str = "Optiscaler-Client/OptiScaler-Betas";
pub const DEFAULT_SOURCE_NIGHTLY: &str = "optiscaler/OptiScaler-nightly";
pub const DEFAULT_SOURCE_FSR4_INT8: &str = "Optiscaler-Client/OptiScaler-Extras";
pub const DEFAULT_SOURCE_FSR4_FP8: &str = "Optiscaler-Client/Optiscaler-Extras-FP8";
pub const DEFAULT_SOURCE_FAKENVAPI: &str = "optiscaler/fakenvapi";
pub const DEFAULT_SOURCE_OPTIPATCHER: &str = "optiscaler/OptiPatcher";
pub const DEFAULT_SOURCE_NUKEM_FG: &str = "Nukem9/dlssg-to-fsr3";
pub const DEFAULT_SOURCE_STREAMLINE: &str = "NVIDIA-RTX/Streamline";
pub const DEFAULT_SOURCE_XEFG_UNLOCK: &str = "Optiscaler-Client/Optiscaler-MFG-Extras";
pub const DEFAULT_SOURCE_DLSS_ENABLER: &str = "Optiscaler-Client/OptiScaler-DlssEnabler";

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn default_latest() -> String {
    "latest".to_string()
}

fn is_latest(s: &str) -> bool {
    s.eq_ignore_ascii_case("latest")
}

fn default_none_str() -> String {
    "none".to_string()
}

fn is_none_str(s: &str) -> bool {
    s.is_empty() || s.eq_ignore_ascii_case("none")
}

fn default_auto_str() -> String {
    "auto".to_string()
}

fn is_auto_str(s: &str) -> bool {
    s.is_empty() || s.eq_ignore_ascii_case("auto")
}

fn default_injection_dll() -> String {
    "dxgi.dll".to_string()
}

fn is_default_injection_dll(s: &str) -> bool {
    s.eq_ignore_ascii_case("dxgi.dll")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OptiScalerChannel {
    #[default]
    Stable,
    Beta,
    Nightly,
}

impl OptiScalerChannel {
    pub const ALL: [Self; 3] = [Self::Stable, Self::Beta, Self::Nightly];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
            Self::Nightly => "nightly",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Beta => "Beta",
            Self::Nightly => "Nightly",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Stable
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Fsr4Variant {
    #[default]
    Int8,
    Fp8,
}

impl Fsr4Variant {
    pub const ALL: [Self; 2] = [Self::Int8, Self::Fp8];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Int8 => "int8",
            Self::Fp8 => "fp8",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Int8 => "INT8",
            Self::Fp8 => "FP8",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Int8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FakenvapiMode {
    #[default]
    Auto,
    Enabled,
    Disabled,
}

impl FakenvapiMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Enabled, Self::Disabled];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Enabled => "Enabled",
            Self::Disabled => "Disabled",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OutputUpscaler {
    #[default]
    Default,
    Fsr2,
    Fsr3,
    Fsr4,
    XeSS,
    Dlss,
}

impl OutputUpscaler {
    pub const ALL: [Self; 6] = [
        Self::Default,
        Self::Fsr2,
        Self::Fsr3,
        Self::Fsr4,
        Self::XeSS,
        Self::Dlss,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Default => "Default (Auto)",
            Self::Fsr2 => "FSR 2",
            Self::Fsr3 => "FSR 3",
            Self::Fsr4 => "FSR 4",
            Self::XeSS => "XeSS",
            Self::Dlss => "DLSS",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Default
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpscalingQuality {
    #[default]
    Game,
    UltraQuality,
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
    Custom,
}

impl UpscalingQuality {
    pub const ALL: [Self; 7] = [
        Self::Game,
        Self::UltraQuality,
        Self::Quality,
        Self::Balanced,
        Self::Performance,
        Self::UltraPerformance,
        Self::Custom,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Game => "Game controlled",
            Self::UltraQuality => "Ultra Quality (1.3x)",
            Self::Quality => "Quality (1.5x)",
            Self::Balanced => "Balanced (1.7x)",
            Self::Performance => "Performance (2.0x)",
            Self::UltraPerformance => "Ultra Performance (3.0x)",
            Self::Custom => "Custom ratio",
        }
    }

    pub fn ratio_str(self, custom_ratio: Option<&str>) -> Option<String> {
        match self {
            Self::Game => None,
            Self::UltraQuality => Some("1.3".to_string()),
            Self::Quality => Some("1.5".to_string()),
            Self::Balanced => Some("1.7".to_string()),
            Self::Performance => Some("2.0".to_string()),
            Self::UltraPerformance => Some("3.0".to_string()),
            Self::Custom => {
                let parsed = custom_ratio
                    .and_then(|s| s.trim().parse::<f64>().ok())
                    .map(|v| v.clamp(1.0, 6.0))
                    .unwrap_or(1.5);
                Some(format!("{parsed:.2}"))
            }
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Game
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpoofingMode {
    #[default]
    Auto,
    True,
    False,
}

impl SpoofingMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::True, Self::False];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::True => "Enabled (True)",
            Self::False => "Disabled (False)",
        }
    }

    pub fn ini_value(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::True => "true",
            Self::False => "false",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FrameGenOutput {
    #[default]
    Disabled,
    Auto,
    XeFg,
    FsrFg,
    Nukem,
    DlssG,
    DlssGWithNvngx,
}

impl FrameGenOutput {
    pub const ALL: [Self; 7] = [
        Self::Disabled,
        Self::Auto,
        Self::XeFg,
        Self::FsrFg,
        Self::Nukem,
        Self::DlssG,
        Self::DlssGWithNvngx,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Auto => "Auto",
            Self::XeFg => "Intel Xe Frame Generation",
            Self::FsrFg => "AMD FSR Frame Generation",
            Self::Nukem => "Nukem FSR 3 FG",
            Self::DlssG => "DLSS-G",
            Self::DlssGWithNvngx => "DLSS-G (with NVNGX)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Auto => "Auto",
            Self::XeFg => "Intel XeFG",
            Self::FsrFg => "FSR FG",
            Self::Nukem => "Nukem FG",
            Self::DlssG => "DLSS-G",
            Self::DlssGWithNvngx => "DLSS-G NVNGX",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Disabled
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FrameGenMultiplier {
    #[default]
    Auto,
    X2,
    X3,
    X4,
    X5,
    X6,
    Dynamic,
}

impl FrameGenMultiplier {
    pub const ALL: [Self; 7] = [
        Self::Auto,
        Self::X2,
        Self::X3,
        Self::X4,
        Self::X5,
        Self::X6,
        Self::Dynamic,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::X2 => "x2",
            Self::X3 => "x3",
            Self::X4 => "x4",
            Self::X5 => "x5",
            Self::X6 => "x6",
            Self::Dynamic => "Dynamic (Nightly)",
        }
    }

    pub fn interpolation_count(self) -> Option<&'static str> {
        match self {
            Self::Auto => Some("auto"),
            Self::X2 => Some("1"),
            Self::X3 => Some("2"),
            Self::X4 => Some("3"),
            Self::X5 => Some("4"),
            Self::X6 => Some("5"),
            Self::Dynamic => None,
        }
    }

    pub fn needs_xefg_unlock(self) -> bool {
        matches!(self, Self::X3 | Self::X4 | Self::X5 | Self::X6)
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FrameGenRoute {
    #[default]
    Auto,
    Disabled,
    DlssGStreamline,
    Nukem,
    Fsr31,
    Fsr30,
    OptiFg,
}

impl FrameGenRoute {
    pub const BASIC: [Self; 5] = [
        Self::Auto,
        Self::Disabled,
        Self::DlssGStreamline,
        Self::Nukem,
        Self::Fsr31,
    ];

    pub const ALL: [Self; 7] = [
        Self::Auto,
        Self::Disabled,
        Self::DlssGStreamline,
        Self::Nukem,
        Self::Fsr31,
        Self::Fsr30,
        Self::OptiFg,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Disabled => "Disabled",
            Self::DlssGStreamline => "DLSS-G via Streamline",
            Self::Nukem => "Nukem (DLSS-G to FSR 3)",
            Self::Fsr31 => "FSR 3.1 Native",
            Self::Fsr30 => "FSR 3.0 Native (Advanced)",
            Self::OptiFg => "OptiFG / Upscaler (Advanced)",
        }
    }

    pub fn is_advanced(self) -> bool {
        matches!(self, Self::Fsr30 | Self::OptiFg)
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NvngxReplacement {
    #[default]
    None,
    Nukems,
    Ffx,
    Arturs,
    Combo,
}

impl NvngxReplacement {
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Nukems,
        Self::Ffx,
        Self::Arturs,
        Self::Combo,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Nukems => "Nukems (FSR 3 FG)",
            Self::Ffx => "FFX (FSR 3/4 FG)",
            Self::Arturs => "Arturs (DLSS Enabler MFG)",
            Self::Combo => "Combo (FFX + DLSS Enabler)",
        }
    }

    pub fn ini_value(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Nukems => "Nukems",
            Self::Ffx => "FFX",
            Self::Arturs => "Arturs",
            Self::Combo => "Combo",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameGenConfig {
    #[serde(default, skip_serializing_if = "FrameGenOutput::is_default")]
    pub output: FrameGenOutput,
    #[serde(default, skip_serializing_if = "FrameGenMultiplier::is_default")]
    pub multiplier: FrameGenMultiplier,
    #[serde(default, skip_serializing_if = "FrameGenRoute::is_default")]
    pub route: FrameGenRoute,
    #[serde(default, skip_serializing_if = "is_false")]
    pub advanced_routes: bool,
    #[serde(default, skip_serializing_if = "NvngxReplacement::is_default")]
    pub nvngx_replacement: NvngxReplacement,
    #[serde(default = "default_latest", skip_serializing_if = "is_latest")]
    pub streamline_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_target_fps: Option<u32>,
}

impl Default for FrameGenConfig {
    fn default() -> Self {
        Self {
            output: FrameGenOutput::Disabled,
            multiplier: FrameGenMultiplier::Auto,
            route: FrameGenRoute::Auto,
            advanced_routes: false,
            nvngx_replacement: NvngxReplacement::None,
            streamline_version: default_latest(),
            dynamic_target_fps: None,
        }
    }
}

impl FrameGenConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.output != FrameGenOutput::Disabled && self.route != FrameGenRoute::Disabled
    }

    pub fn summary_label(&self) -> String {
        if !self.is_active() {
            return "Disabled".to_string();
        }
        let out = self.output.short_label();
        match self.multiplier {
            FrameGenMultiplier::Auto => out.to_string(),
            FrameGenMultiplier::Dynamic => match self.dynamic_target_fps {
                Some(fps) if fps > 0 => format!("{out} Dynamic ({fps} FPS)"),
                _ => format!("{out} Dynamic"),
            },
            m => format!("{out} {}", m.display_name()),
        }
    }

    pub fn requires_streamline(&self) -> bool {
        if !self.is_active() {
            return false;
        }
        self.route == FrameGenRoute::DlssGStreamline || self.output == FrameGenOutput::DlssG
    }

    pub fn requires_nukem_fg(&self) -> bool {
        if !self.is_active() {
            return false;
        }
        self.route == FrameGenRoute::Nukem
            || self.output == FrameGenOutput::Nukem
            || (self.output == FrameGenOutput::DlssG
                && self.nvngx_replacement == NvngxReplacement::Nukems)
    }

    pub fn requires_xefg_unlock(&self) -> bool {
        self.is_active()
            && self.output == FrameGenOutput::XeFg
            && self.multiplier.needs_xefg_unlock()
    }

    pub fn requires_dlss_enabler(&self) -> bool {
        self.is_active()
            && self.output == FrameGenOutput::DlssG
            && matches!(
                self.nvngx_replacement,
                NvngxReplacement::Arturs | NvngxReplacement::Combo
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FrameGenOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<FrameGenOutput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiplier: Option<FrameGenMultiplier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<FrameGenRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advanced_routes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nvngx_replacement: Option<NvngxReplacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streamline_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_target_fps: Option<u32>,
}

impl FrameGenOverride {
    pub fn is_empty(&self) -> bool {
        self.output.is_none()
            && self.multiplier.is_none()
            && self.route.is_none()
            && self.advanced_routes.is_none()
            && self.nvngx_replacement.is_none()
            && self.streamline_version.is_none()
            && self.dynamic_target_fps.is_none()
    }

    pub fn apply_onto(&self, base: &FrameGenConfig) -> FrameGenConfig {
        FrameGenConfig {
            output: self.output.unwrap_or(base.output),
            multiplier: self.multiplier.unwrap_or(base.multiplier),
            route: self.route.unwrap_or(base.route),
            advanced_routes: self.advanced_routes.unwrap_or(base.advanced_routes),
            nvngx_replacement: self.nvngx_replacement.unwrap_or(base.nvngx_replacement),
            streamline_version: self
                .streamline_version
                .clone()
                .unwrap_or_else(|| base.streamline_version.clone()),
            dynamic_target_fps: self.dynamic_target_fps.or(base.dynamic_target_fps),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutKeysConfig {
    #[serde(default = "default_auto_str", skip_serializing_if = "is_auto_str")]
    pub menu: String,
    #[serde(default = "default_auto_str", skip_serializing_if = "is_auto_str")]
    pub fps_overlay: String,
    #[serde(default = "default_auto_str", skip_serializing_if = "is_auto_str")]
    pub fps_cycle: String,
    #[serde(default = "default_auto_str", skip_serializing_if = "is_auto_str")]
    pub fg_toggle: String,
}

impl Default for ShortcutKeysConfig {
    fn default() -> Self {
        Self {
            menu: default_auto_str(),
            fps_overlay: default_auto_str(),
            fps_cycle: default_auto_str(),
            fg_toggle: default_auto_str(),
        }
    }
}

impl ShortcutKeysConfig {
    pub fn is_default(&self) -> bool {
        is_auto_str(&self.menu)
            && is_auto_str(&self.fps_overlay)
            && is_auto_str(&self.fps_cycle)
            && is_auto_str(&self.fg_toggle)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ShortcutKeysOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_overlay: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_cycle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg_toggle: Option<String>,
}

impl ShortcutKeysOverride {
    pub fn is_empty(&self) -> bool {
        self.menu.is_none()
            && self.fps_overlay.is_none()
            && self.fps_cycle.is_none()
            && self.fg_toggle.is_none()
    }

    pub fn apply_onto(&self, base: &ShortcutKeysConfig) -> ShortcutKeysConfig {
        ShortcutKeysConfig {
            menu: self.menu.clone().unwrap_or_else(|| base.menu.clone()),
            fps_overlay: self
                .fps_overlay
                .clone()
                .unwrap_or_else(|| base.fps_overlay.clone()),
            fps_cycle: self
                .fps_cycle
                .clone()
                .unwrap_or_else(|| base.fps_cycle.clone()),
            fg_toggle: self
                .fg_toggle
                .clone()
                .unwrap_or_else(|| base.fg_toggle.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OptiScalerSourcesConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beta: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nightly: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsr4_int8: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsr4_fp8: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fakenvapi: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optipatcher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nukem_fg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streamline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xefg_unlock: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dlss_enabler: Option<String>,
}

impl OptiScalerSourcesConfig {
    pub fn is_empty(&self) -> bool {
        self.stable.is_none()
            && self.beta.is_none()
            && self.nightly.is_none()
            && self.fsr4_int8.is_none()
            && self.fsr4_fp8.is_none()
            && self.fakenvapi.is_none()
            && self.optipatcher.is_none()
            && self.nukem_fg.is_none()
            && self.streamline.is_none()
            && self.xefg_unlock.is_none()
            && self.dlss_enabler.is_none()
    }

    pub fn stable_repo(&self) -> &str {
        self.stable.as_deref().unwrap_or(DEFAULT_SOURCE_STABLE)
    }

    pub fn beta_repo(&self) -> &str {
        self.beta.as_deref().unwrap_or(DEFAULT_SOURCE_BETA)
    }

    pub fn nightly_repo(&self) -> &str {
        self.nightly.as_deref().unwrap_or(DEFAULT_SOURCE_NIGHTLY)
    }

    pub fn fsr4_int8_repo(&self) -> &str {
        self.fsr4_int8
            .as_deref()
            .unwrap_or(DEFAULT_SOURCE_FSR4_INT8)
    }

    pub fn fsr4_fp8_repo(&self) -> &str {
        self.fsr4_fp8.as_deref().unwrap_or(DEFAULT_SOURCE_FSR4_FP8)
    }

    pub fn fakenvapi_repo(&self) -> &str {
        self.fakenvapi
            .as_deref()
            .unwrap_or(DEFAULT_SOURCE_FAKENVAPI)
    }

    pub fn optipatcher_repo(&self) -> &str {
        self.optipatcher
            .as_deref()
            .unwrap_or(DEFAULT_SOURCE_OPTIPATCHER)
    }

    pub fn nukem_fg_repo(&self) -> &str {
        self.nukem_fg.as_deref().unwrap_or(DEFAULT_SOURCE_NUKEM_FG)
    }

    pub fn streamline_repo(&self) -> &str {
        self.streamline
            .as_deref()
            .unwrap_or(DEFAULT_SOURCE_STREAMLINE)
    }

    pub fn xefg_unlock_repo(&self) -> &str {
        self.xefg_unlock
            .as_deref()
            .unwrap_or(DEFAULT_SOURCE_XEFG_UNLOCK)
    }

    pub fn dlss_enabler_repo(&self) -> &str {
        self.dlss_enabler
            .as_deref()
            .unwrap_or(DEFAULT_SOURCE_DLSS_ENABLER)
    }
}

/// Global `[optiscaler]` configuration stored in `config.toml`.
/// Scalar fields strictly precede nested tables so `toml::to_string_pretty` never fails.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptiScalerGlobalConfig {
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub sync_on_launch: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub preserve_ingame_ini: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub auto_winedlloverrides: bool,
    #[serde(default, skip_serializing_if = "OptiScalerChannel::is_default")]
    pub channel: OptiScalerChannel,
    #[serde(default = "default_latest", skip_serializing_if = "is_latest")]
    pub version: String,
    #[serde(default, skip_serializing_if = "Fsr4Variant::is_default")]
    pub fsr4_variant: Fsr4Variant,
    #[serde(default = "default_none_str", skip_serializing_if = "is_none_str")]
    pub fsr4_version: String,
    #[serde(
        default = "default_injection_dll",
        skip_serializing_if = "is_default_injection_dll"
    )]
    pub injection_dll: String,
    #[serde(default = "default_none_str", skip_serializing_if = "is_none_str")]
    pub optipatcher: String,
    #[serde(default, skip_serializing_if = "FakenvapiMode::is_default")]
    pub fakenvapi: FakenvapiMode,
    #[serde(default = "default_latest", skip_serializing_if = "is_latest")]
    pub fakenvapi_version: String,
    #[serde(default, skip_serializing_if = "OutputUpscaler::is_default")]
    pub output_upscaler: OutputUpscaler,
    #[serde(default, skip_serializing_if = "UpscalingQuality::is_default")]
    pub upscaling_quality: UpscalingQuality,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upscaling_quality_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "SpoofingMode::is_default")]
    pub spoofing: SpoofingMode,
    #[serde(default, skip_serializing_if = "is_false")]
    pub fsr4_int8_force_fallback: bool,

    // Nested tables must follow all scalar fields.
    #[serde(default, skip_serializing_if = "FrameGenConfig::is_default")]
    pub frame_gen: FrameGenConfig,
    #[serde(default, skip_serializing_if = "ShortcutKeysConfig::is_default")]
    pub shortcuts: ShortcutKeysConfig,
    #[serde(default, skip_serializing_if = "OptiScalerSourcesConfig::is_empty")]
    pub sources: OptiScalerSourcesConfig,
}

impl Default for OptiScalerGlobalConfig {
    fn default() -> Self {
        Self {
            sync_on_launch: true,
            preserve_ingame_ini: true,
            auto_winedlloverrides: true,
            channel: OptiScalerChannel::Stable,
            version: default_latest(),
            fsr4_variant: Fsr4Variant::Int8,
            fsr4_version: default_none_str(),
            injection_dll: default_injection_dll(),
            optipatcher: default_none_str(),
            fakenvapi: FakenvapiMode::Auto,
            fakenvapi_version: default_latest(),
            output_upscaler: OutputUpscaler::Default,
            upscaling_quality: UpscalingQuality::Game,
            upscaling_quality_ratio: None,
            spoofing: SpoofingMode::Auto,
            fsr4_int8_force_fallback: false,
            frame_gen: FrameGenConfig::default(),
            shortcuts: ShortcutKeysConfig::default(),
            sources: OptiScalerSourcesConfig::default(),
        }
    }
}

impl OptiScalerGlobalConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Per-game `[games.<key>.optiscaler]` configuration.
/// Unset `Option<...>` fields inherit from `[optiscaler]`.
/// Scalar fields strictly precede nested tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OptiScalerGameConfig {
    #[serde(default, skip_serializing_if = "is_false")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserve_ingame_ini: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_winedlloverrides: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<OptiScalerChannel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsr4_variant: Option<Fsr4Variant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsr4_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injection_dll: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optipatcher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fakenvapi: Option<FakenvapiMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fakenvapi_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_upscaler: Option<OutputUpscaler>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upscaling_quality: Option<UpscalingQuality>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upscaling_quality_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spoofing: Option<SpoofingMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsr4_int8_force_fallback: Option<bool>,

    // Nested tables must follow all scalar fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_gen: Option<FrameGenOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcuts: Option<ShortcutKeysOverride>,
}

impl OptiScalerGameConfig {
    pub fn is_empty(&self) -> bool {
        !self.enabled
            && self.target_dir.is_none()
            && self.preserve_ingame_ini.is_none()
            && self.auto_winedlloverrides.is_none()
            && self.channel.is_none()
            && self.version.is_none()
            && self.fsr4_variant.is_none()
            && self.fsr4_version.is_none()
            && self.injection_dll.is_none()
            && self.optipatcher.is_none()
            && self.fakenvapi.is_none()
            && self.fakenvapi_version.is_none()
            && self.output_upscaler.is_none()
            && self.upscaling_quality.is_none()
            && self.upscaling_quality_ratio.is_none()
            && self.spoofing.is_none()
            && self.fsr4_int8_force_fallback.is_none()
            && self
                .frame_gen
                .as_ref()
                .is_none_or(FrameGenOverride::is_empty)
            && self
                .shortcuts
                .as_ref()
                .is_none_or(ShortcutKeysOverride::is_empty)
    }

    pub fn is_none_or_empty(opt: &Option<Self>) -> bool {
        opt.as_ref().is_none_or(Self::is_empty)
    }
}

/// Effective OptiScaler configuration for a single game after merging `[optiscaler]`
/// and `[games.<key>.optiscaler]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedOptiScalerConfig {
    pub enabled: bool,
    pub sync_on_launch: bool,
    pub target_dir: Option<PathBuf>,
    pub preserve_ingame_ini: bool,
    pub auto_winedlloverrides: bool,
    pub channel: OptiScalerChannel,
    pub version: String,
    pub fsr4_variant: Fsr4Variant,
    pub fsr4_version: String,
    pub injection_dll: String,
    pub optipatcher: String,
    pub fakenvapi: FakenvapiMode,
    pub fakenvapi_version: String,
    pub output_upscaler: OutputUpscaler,
    pub upscaling_quality: UpscalingQuality,
    pub upscaling_quality_ratio: Option<String>,
    pub spoofing: SpoofingMode,
    pub fsr4_int8_force_fallback: bool,
    pub frame_gen: FrameGenConfig,
    pub shortcuts: ShortcutKeysConfig,
}

impl ResolvedOptiScalerConfig {
    pub fn resolve(global: &OptiScalerGlobalConfig, game: &OptiScalerGameConfig) -> Self {
        let frame_gen = match &game.frame_gen {
            Some(ov) => ov.apply_onto(&global.frame_gen),
            None => global.frame_gen.clone(),
        };
        let shortcuts = match &game.shortcuts {
            Some(ov) => ov.apply_onto(&global.shortcuts),
            None => global.shortcuts.clone(),
        };
        Self {
            enabled: game.enabled,
            sync_on_launch: global.sync_on_launch,
            target_dir: game
                .target_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
            preserve_ingame_ini: game
                .preserve_ingame_ini
                .unwrap_or(global.preserve_ingame_ini),
            auto_winedlloverrides: game
                .auto_winedlloverrides
                .unwrap_or(global.auto_winedlloverrides),
            channel: game.channel.unwrap_or(global.channel),
            version: game
                .version
                .clone()
                .unwrap_or_else(|| global.version.clone()),
            fsr4_variant: game.fsr4_variant.unwrap_or(global.fsr4_variant),
            fsr4_version: game
                .fsr4_version
                .clone()
                .unwrap_or_else(|| global.fsr4_version.clone()),
            injection_dll: game
                .injection_dll
                .clone()
                .unwrap_or_else(|| global.injection_dll.clone()),
            optipatcher: game
                .optipatcher
                .clone()
                .unwrap_or_else(|| global.optipatcher.clone()),
            fakenvapi: game.fakenvapi.unwrap_or(global.fakenvapi),
            fakenvapi_version: game
                .fakenvapi_version
                .clone()
                .unwrap_or_else(|| global.fakenvapi_version.clone()),
            output_upscaler: game.output_upscaler.unwrap_or(global.output_upscaler),
            upscaling_quality: game.upscaling_quality.unwrap_or(global.upscaling_quality),
            upscaling_quality_ratio: game
                .upscaling_quality_ratio
                .clone()
                .or_else(|| global.upscaling_quality_ratio.clone()),
            spoofing: game.spoofing.unwrap_or(global.spoofing),
            fsr4_int8_force_fallback: game
                .fsr4_int8_force_fallback
                .unwrap_or(global.fsr4_int8_force_fallback),
            frame_gen,
            shortcuts,
        }
    }

    /// True when OptiScaler itself should be installed (i.e., `version` is not `"none"`).
    pub fn uses_optiscaler(&self) -> bool {
        !is_none_str(&self.version)
    }

    /// True when an FSR 4 DLL swap is selected.
    pub fn uses_fsr4_swap(&self) -> bool {
        !is_none_str(&self.fsr4_version)
    }

    /// True when only FSR 4 DLLs are swapped without installing OptiScaler.
    pub fn is_fsr4_swap_only(&self) -> bool {
        !self.uses_optiscaler() && self.uses_fsr4_swap()
    }

    pub fn uses_optipatcher(&self) -> bool {
        self.uses_optiscaler() && !is_none_str(&self.optipatcher)
    }

    pub fn should_install_fakenvapi(&self) -> bool {
        if !self.uses_optiscaler() {
            return false;
        }
        match self.fakenvapi {
            FakenvapiMode::Enabled => true,
            FakenvapiMode::Disabled => false,
            // Auto: install fakenvapi when XeFG or DLSS-G/Nukem FG is active (needs Reflex/NVAPI).
            FakenvapiMode::Auto => {
                self.frame_gen.is_active()
                    && matches!(
                        self.frame_gen.output,
                        FrameGenOutput::XeFg
                            | FrameGenOutput::Nukem
                            | FrameGenOutput::DlssG
                            | FrameGenOutput::DlssGWithNvngx
                    )
            }
        }
    }

    /// Returns `(dll_stem, mode)` pairs required for `WINEDLLOVERRIDES`.
    pub fn required_winedlloverrides(&self) -> Vec<(String, &'static str)> {
        if !self.enabled || !self.auto_winedlloverrides || !self.uses_optiscaler() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let stem = self
            .injection_dll
            .trim()
            .strip_suffix(".dll")
            .or_else(|| self.injection_dll.trim().strip_suffix(".DLL"))
            .unwrap_or(self.injection_dll.trim());
        if !stem.is_empty() {
            out.push((stem.to_ascii_lowercase(), "n,b"));
        }
        if self.should_install_fakenvapi() {
            out.push(("nvapi64".to_string(), "n,b"));
        }
        out
    }

    /// Stable SHA-256 fingerprint of this resolved config + concrete resolved version tags
    /// so launch-time sync can tell in microseconds whether re-staging is required.
    pub fn compute_fingerprint(
        &self,
        resolved_opti_tag: Option<&str>,
        resolved_fsr4_tag: Option<&str>,
        resolved_optipatcher_tag: Option<&str>,
        resolved_fakenvapi_tag: Option<&str>,
        resolved_streamline_tag: Option<&str>,
    ) -> String {
        let mut h = Sha256::new();
        let payload = format!(
            "v1|opti={:?}:{:?}|fsr4={:?}:{:?}|dll={}|patcher={:?}|fake={:?}:{:?}|up={:?}|q={:?}:{:?}|spoof={:?}|int8fb={}|fg={:?}:{:?}:{:?}:{:?}:{:?}:{:?}|keys={}:{}:{}:{}",
            self.channel,
            resolved_opti_tag,
            self.fsr4_variant,
            resolved_fsr4_tag,
            self.injection_dll.to_ascii_lowercase(),
            resolved_optipatcher_tag,
            self.fakenvapi,
            resolved_fakenvapi_tag,
            self.output_upscaler,
            self.upscaling_quality,
            self.upscaling_quality_ratio,
            self.spoofing,
            self.fsr4_int8_force_fallback,
            self.frame_gen.output,
            self.frame_gen.multiplier,
            self.frame_gen.route,
            self.frame_gen.nvngx_replacement,
            resolved_streamline_tag,
            self.frame_gen.dynamic_target_fps,
            self.shortcuts.menu,
            self.shortcuts.fps_overlay,
            self.shortcuts.fps_cycle,
            self.shortcuts.fg_toggle,
        );
        h.update(payload.as_bytes());
        hex_encode(&h.finalize())
    }
}

/// Semicolon-aware merger for `WINEDLLOVERRIDES`.
/// Preserves existing user overrides and only appends/updates keys in `additions`
/// without duplicating entries (case-insensitive DLL name matching).
pub fn merge_winedlloverrides(existing: Option<&str>, additions: &[(String, &str)]) -> String {
    let mut entries: Vec<(String, String)> = Vec::new();
    if let Some(raw) = existing {
        for part in raw.split(';') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim().to_string();
                let val = v.trim().to_string();
                if let Some(slot) = entries
                    .iter_mut()
                    .find(|(ek, _)| ek.eq_ignore_ascii_case(&key))
                {
                    slot.1 = val;
                } else {
                    entries.push((key, val));
                }
            } else {
                entries.push((trimmed.to_string(), String::new()));
            }
        }
    }

    for (dll, mode) in additions {
        let key = dll.trim();
        if key.is_empty() {
            continue;
        }
        if let Some(slot) = entries
            .iter_mut()
            .find(|(ek, _)| ek.eq_ignore_ascii_case(key))
        {
            slot.1 = (*mode).to_string();
        } else {
            entries.push((key.to_string(), (*mode).to_string()));
        }
    }

    entries
        .into_iter()
        .map(|(k, v)| if v.is_empty() { k } else { format!("{k}={v}") })
        .collect::<Vec<_>>()
        .join(";")
}

pub fn optiscaler_data_root() -> PathBuf {
    default_data_dir().join("optiscaler")
}

pub fn optiscaler_state_root() -> PathBuf {
    default_state_dir().join("optiscaler")
}

pub fn game_state_dir(state_root: &std::path::Path, game_key: &str) -> PathBuf {
    let slug = sanitize_slug(game_key);
    let safe = if slug.is_empty() {
        "game".to_string()
    } else {
        slug
    };
    state_root.join("games").join(safe)
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
