use std::collections::BTreeMap;

use crate::optiscaler::{
    FrameGenMultiplier, FrameGenOutput, FrameGenRoute, NvngxReplacement, OutputUpscaler,
    ResolvedOptiScalerConfig,
};

/// Comment- and formatting-preserving INI document for `OptiScaler.ini`.
#[derive(Debug, Clone)]
pub struct IniDocument {
    lines: Vec<String>,
    crlf: bool,
}

impl IniDocument {
    pub fn parse(content: &str) -> Self {
        let crlf = content.contains("\r\n");
        let lines = content
            .lines()
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect();
        Self { lines, crlf }
    }

    /// Reads the value of `(section, key)` (case-insensitive).
    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        let mut current_section = String::new();
        for line in &self.lines {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
                continue;
            }
            if let Some(sec) = parse_section_header(trimmed) {
                current_section = sec.to_string();
                continue;
            }
            if current_section.eq_ignore_ascii_case(section)
                && let Some((k, v)) = trimmed.split_once('=')
                && k.trim().eq_ignore_ascii_case(key)
            {
                return Some(v.trim());
            }
        }
        None
    }

    /// Sets `(section, key) = value`, updating an existing key in-place or inserting it
    /// cleanly at the end of the matching section (or appending a new section).
    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        let mut section_found = false;
        let mut section_last_content_idx: Option<usize> = None;

        for (idx, line) in self.lines.iter_mut().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
                continue;
            }
            if let Some(sec) = parse_section_header(trimmed) {
                if section_found {
                    break;
                }
                if sec.eq_ignore_ascii_case(section) {
                    section_found = true;
                    section_last_content_idx = Some(idx);
                }
                continue;
            }
            if section_found {
                section_last_content_idx = Some(idx);
                if let Some((k, _)) = trimmed.split_once('=')
                    && k.trim().eq_ignore_ascii_case(key)
                {
                    let original_key = k.trim();
                    *line = format!("{original_key}={value}");
                    return;
                }
            }
        }

        if let Some(insert_after) = section_last_content_idx {
            self.lines.insert(insert_after + 1, format!("{key}={value}"));
        } else {
            if !self.lines.is_empty() && !self.lines.last().is_some_and(|l| l.trim().is_empty()) {
                self.lines.push(String::new());
            }
            self.lines.push(format!("[{section}]"));
            self.lines.push(format!("{key}={value}"));
        }
    }

    /// Extracts all non-comment `section -> (key -> value)` entries.
    pub fn to_map(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        let mut map: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut current_section = String::new();
        for line in &self.lines {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
                continue;
            }
            if let Some(sec) = parse_section_header(trimmed) {
                current_section = sec.to_string();
                continue;
            }
            if !current_section.is_empty()
                && let Some((k, v)) = trimmed.split_once('=')
            {
                let key = k.trim();
                if !key.is_empty() {
                    map.entry(current_section.clone())
                        .or_default()
                        .insert(key.to_string(), v.trim().to_string());
                }
            }
        }
        map
    }

    pub fn render(&self) -> String {
        let nl = if self.crlf { "\r\n" } else { "\n" };
        let mut out = self.lines.join(nl);
        if !out.is_empty() {
            out.push_str(nl);
        }
        out
    }
}

fn parse_section_header(trimmed: &str) -> Option<&str> {
    if trimmed.starts_with('[')
        && let Some(end) = trimmed.find(']')
    {
        let inner = trimmed[1..end].trim();
        if !inner.is_empty() {
            return Some(inner);
        }
    }
    None
}

/// Capabilities probed directly from the cached OptiScaler release's `OptiScaler.ini`
/// so 0.9.x and 0.10+/nightly schemas are both written accurately without hardcoded version guesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IniSchemaInfo {
    /// True when the release uses `ffx` / `ffx_12` instead of `fsr31` / `fsr31_12` (0.10+/nightly).
    pub uses_ffx_upscaler_names: bool,
    /// True when the release supports `FGNvngxReplacement` and `[DLSSG]` DMFG keys (0.10+/nightly).
    pub supports_nvngx_replacement: bool,
}

pub fn probe_ini_schema(ini_text: &str) -> IniSchemaInfo {
    let lower = ini_text.to_ascii_lowercase();
    let supports_nvngx_replacement = lower.contains("fgnvngxreplacement");
    let uses_ffx_upscaler_names =
        lower.contains("ffx_12") || lower.contains("ffx (fsr 2.3; 3.1; 4.x)");
    IniSchemaInfo {
        uses_ffx_upscaler_names,
        supports_nvngx_replacement,
    }
}

/// Builds the ordered `(section, key, value)` INI patches for a resolved OptiScaler configuration.
pub fn build_managed_ini_patches(
    cfg: &ResolvedOptiScalerConfig,
    schema: &IniSchemaInfo,
    has_custom_rdna2_amdxc64: bool,
) -> Vec<(String, String, String)> {
    let mut patches: Vec<(String, String, String)> = Vec::new();
    let mut push = |sec: &str, key: &str, val: &str| {
        patches.push((sec.to_string(), key.to_string(), val.to_string()));
    };

    // 1. Output Upscaler ([Upscalers] + [FSR] UpscalerIndex)
    let (fsr_dx12, fsr_12) = if schema.uses_ffx_upscaler_names {
        ("ffx", "ffx_12")
    } else {
        ("fsr31", "fsr31_12")
    };
    let (dx11, dx12, vk, upscaler_idx) = match cfg.output_upscaler {
        OutputUpscaler::Default => ("auto", "auto", "auto", "auto"),
        OutputUpscaler::Fsr2 => ("fsr22", "fsr22", "fsr22", "auto"),
        OutputUpscaler::Fsr3 => (fsr_12, fsr_dx12, fsr_12, "1"),
        OutputUpscaler::Fsr4 => (fsr_12, fsr_dx12, fsr_12, "auto"),
        OutputUpscaler::XeSS => ("xess", "xess", "xess", "auto"),
        OutputUpscaler::Dlss => ("dlss", "dlss", "dlss", "auto"),
    };
    push("Upscalers", "Dx11Upscaler", dx11);
    push("Upscalers", "Dx12Upscaler", dx12);
    push("Upscalers", "VulkanUpscaler", vk);
    push("FSR", "UpscalerIndex", upscaler_idx);

    // 2. Upscaling Quality ([UpscaleRatio])
    if let Some(ratio) = cfg
        .upscaling_quality
        .ratio_str(cfg.upscaling_quality_ratio.as_deref())
    {
        push("UpscaleRatio", "UpscaleRatioOverrideEnabled", "true");
        push("UpscaleRatio", "UpscaleRatioOverrideValue", &ratio);
    } else {
        push("UpscaleRatio", "UpscaleRatioOverrideEnabled", "false");
        push("UpscaleRatio", "UpscaleRatioOverrideValue", "auto");
    }

    // 3. Spoofing ([Spoofing]) — never auto-promote to true on Linux/Proton
    let spoof = cfg.spoofing.ini_value();
    push("Spoofing", "Dxgi", spoof);
    push("Spoofing", "StreamlineSpoofing", spoof);
    push("Spoofing", "Vulkan", spoof);
    push("Spoofing", "VulkanExtensionSpoofing", spoof);

    // 4. Frame Generation ([FrameGen], [XeFG], [DLSSG], [HUDFix])
    let fg = &cfg.frame_gen;
    if !fg.is_active() {
        push("FrameGen", "Enabled", "false");
    } else {
        push("FrameGen", "Enabled", "true");

        let effective_route = if fg.output == FrameGenOutput::Nukem {
            FrameGenRoute::Nukem
        } else {
            fg.route
        };

        let fg_input = match effective_route {
            FrameGenRoute::Auto => "auto",
            FrameGenRoute::Disabled => "nofg",
            FrameGenRoute::DlssGStreamline => "dlssg",
            FrameGenRoute::Nukem => {
                if schema.supports_nvngx_replacement {
                    "nvngxfg"
                } else {
                    "nukems"
                }
            }
            FrameGenRoute::Fsr31 => "fsrfg",
            FrameGenRoute::Fsr30 => "fsrfg30",
            FrameGenRoute::OptiFg => "upscaler",
        };
        let fg_output = match fg.output {
            FrameGenOutput::Disabled => "nofg",
            FrameGenOutput::Auto => "auto",
            FrameGenOutput::FsrFg => "fsrfg",
            FrameGenOutput::XeFg => "xefg",
            FrameGenOutput::Nukem => {
                if schema.supports_nvngx_replacement {
                    "nvngxfg"
                } else {
                    "nukems"
                }
            }
            FrameGenOutput::DlssG => "dlssg",
            FrameGenOutput::DlssGWithNvngx => "dlssgwithnvngx",
        };
        push("FrameGen", "FGInput", fg_input);
        push("FrameGen", "FGOutput", fg_output);

        if schema.supports_nvngx_replacement {
            if effective_route == FrameGenRoute::Nukem || fg.output == FrameGenOutput::Nukem {
                push("FrameGen", "FGNvngxReplacement", "Nukems");
            } else if fg.output == FrameGenOutput::DlssG
                && fg.nvngx_replacement != NvngxReplacement::None
            {
                push(
                    "FrameGen",
                    "FGNvngxReplacement",
                    fg.nvngx_replacement.ini_value(),
                );
            }
        }

        if fg.output == FrameGenOutput::XeFg {
            let count = fg.multiplier.interpolation_count().unwrap_or("auto");
            push("XeFG", "InterpolationCount", count);
        }

        if fg.output == FrameGenOutput::DlssG
            && matches!(
                fg.nvngx_replacement,
                NvngxReplacement::Arturs | NvngxReplacement::Combo
            )
        {
            if fg.multiplier == FrameGenMultiplier::Dynamic && schema.supports_nvngx_replacement {
                push("DLSSG", "ForceDMFG", "true");
                let target = fg
                    .dynamic_target_fps
                    .filter(|fps| *fps > 0)
                    .map(|fps| fps.to_string())
                    .unwrap_or_else(|| "auto".to_string());
                push("DLSSG", "FramerateTargetDMFG", &target);
            } else {
                let count = fg.multiplier.interpolation_count().unwrap_or("auto");
                push("DLSSG", "InterpolationCount", count);
            }
        }

        if effective_route == FrameGenRoute::OptiFg
            && matches!(fg.output, FrameGenOutput::FsrFg | FrameGenOutput::DlssG)
        {
            push("HUDFix", "HUDFix", "true");
        }
    }

    // 5. Shortcut Keys ([Menu])
    let keys = &cfg.shortcuts;
    push("Menu", "ShortcutKey", normalize_shortcut(&keys.menu));
    push(
        "Menu",
        "FpsShortcutKey",
        normalize_shortcut(&keys.fps_overlay),
    );
    push(
        "Menu",
        "FpsCycleShortcutKey",
        normalize_shortcut(&keys.fps_cycle),
    );
    push("Menu", "FGShortcutKey", normalize_shortcut(&keys.fg_toggle));

    // 6. Optional legacy FSR 4 INT8 forcing keys (for non-RDNA4 GPUs)
    if cfg.fsr4_int8_force_fallback {
        push("FSR", "UpscalerIndex", "0");
        push("FSR", "Fsr4ForceModel", "2");
        push("FSR", "Fsr4ForceEnableInt8", "true");
        push("FSR", "Fsr4Update", "true");
        if has_custom_rdna2_amdxc64 {
            push("Plugins", "LoadCustomAmdxc64OnRdna2", "true");
        }
    }

    patches
}

fn normalize_shortcut(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() { "auto" } else { trimmed }
}

/// Common Windows Virtual-Key hex codes supported by OptiScaler's `[Menu]` shortcut settings.
pub const VK_PRESET_KEYS: &[(&str, &str)] = &[
    ("auto", "Default (Auto)"),
    ("-1", "Disabled"),
    ("0x2D", "Insert"),
    ("0x24", "Home"),
    ("0x23", "End"),
    ("0x21", "Page Up"),
    ("0x22", "Page Down"),
    ("0x2E", "Delete"),
    ("0x08", "Backspace"),
    ("0x70", "F1"),
    ("0x71", "F2"),
    ("0x72", "F3"),
    ("0x73", "F4"),
    ("0x74", "F5"),
    ("0x75", "F6"),
    ("0x76", "F7"),
    ("0x77", "F8"),
    ("0x78", "F9"),
    ("0x79", "F10"),
    ("0x7A", "F11"),
    ("0x7B", "F12"),
    ("0x60", "Numpad 0"),
    ("0x61", "Numpad 1"),
    ("0x62", "Numpad 2"),
    ("0x63", "Numpad 3"),
    ("0x64", "Numpad 4"),
    ("0x65", "Numpad 5"),
    ("0x66", "Numpad 6"),
    ("0x67", "Numpad 7"),
    ("0x68", "Numpad 8"),
    ("0x69", "Numpad 9"),
    ("0x6A", "Numpad *"),
    ("0x6B", "Numpad +"),
    ("0x6D", "Numpad -"),
    ("0x6E", "Numpad ."),
    ("0x6F", "Numpad /"),
    ("0x13", "Pause"),
    ("0x91", "Scroll Lock"),
    ("0xC0", "Grave (~)"),
];

/// Formats a Windows Virtual-Key code string into a friendly UI label.
pub fn format_vk_label(raw: &str, auto_default_name: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return format!("Default ({auto_default_name})");
    }
    if trimmed == "-1" {
        return "Disabled".to_string();
    }
    for (code, name) in VK_PRESET_KEYS {
        if code.eq_ignore_ascii_case(trimmed) {
            return format!("{name} ({code})");
        }
    }
    // Check ASCII A-Z (0x41..=0x5A) and 0-9 (0x30..=0x39).
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        && let Ok(val) = u32::from_str_radix(hex, 16)
    {
        if (0x41..=0x5A).contains(&val) || (0x30..=0x39).contains(&val) {
            let ch = char::from_u32(val).unwrap_or('?');
            return format!("{ch} (0x{val:02X})");
        }
    }
    trimmed.to_string()
}
