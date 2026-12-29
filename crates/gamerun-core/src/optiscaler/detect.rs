use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SCAN_DEPTH: usize = 6;
const MAX_VDF_BYTES: u64 = 256 * 1024;

const IGNORED_EXE_SUBSTRINGS: &[&str] = &[
    "crash",
    "redist",
    "setup",
    "launcher",
    "unrealcefsubprocess",
    "prerequisites",
    "unins",
    "vcredist",
    "dxsetup",
    "ue4prereq",
    "ueprereq",
    "easyanticheat",
    "beservice",
];

const UPSCALER_DLL_SUBSTRINGS: &[&str] = &[
    "nvngx",
    "dlss",
    "sl.interposer",
    "fsr",
    "xess",
    "amd_fidelityfx",
    "amdxcffx",
];

pub const ANTICHEAT_FILE_NAMES: &[&str] = &[
    "start_protected_game.exe",
    "easyanticheat_eos.exe",
    "easyanticheat_x64.dll",
    "easyanticheat.exe",
    "beservice.exe",
    "beservice_x64.exe",
    "beclient_x64.dll",
    "beclient.dll",
    "anticheatinstaller.exe",
    "elytra-setup.msi",
];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AntiCheatReport {
    pub detected: bool,
    pub indicators: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GameCapabilities {
    pub has_native_dlssg: bool,
    pub has_native_fsr3: bool,
    pub has_streamline: bool,
    pub has_xefg_deps: bool,
    pub has_fsrfg_deps: bool,
    pub has_dx12_hint: bool,
    pub anticheat: AntiCheatReport,
}

/// Checks if `path` resides directly inside a `.../Binaries/Win64` directory (Unreal Engine).
pub fn is_under_binaries_win64(exe_path: &Path) -> bool {
    let Some(win64) = exe_path.parent() else {
        return false;
    };
    let Some(win64_name) = win64.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if !win64_name.eq_ignore_ascii_case("win64") {
        return false;
    }
    win64
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("binaries"))
}

/// Scores `.exe` candidates under `install_dir` to find the real game executable directory.
pub fn detect_exe_dir(install_dir: &Path, game_name: &str) -> Option<PathBuf> {
    if !install_dir.is_dir() {
        return None;
    }

    let mut all_exes = Vec::new();
    collect_files_by_ext(install_dir, "exe", 0, MAX_SCAN_DEPTH, &mut all_exes);
    if all_exes.is_empty() {
        return Some(install_dir.to_path_buf());
    }

    let ue_exes: Vec<PathBuf> = all_exes
        .iter()
        .filter(|p| is_under_binaries_win64(p))
        .cloned()
        .collect();
    let candidates = if !ue_exes.is_empty() {
        &ue_exes
    } else {
        &all_exes
    };

    let norm_game = normalize_alnum(game_name);
    let mut best_score: i32 = -1;
    let mut best_dir: Option<PathBuf> = None;

    for exe in candidates {
        let Some(stem) = exe.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower_stem = stem.to_ascii_lowercase();
        if IGNORED_EXE_SUBSTRINGS
            .iter()
            .any(|bad| lower_stem.contains(bad))
        {
            continue;
        }

        let mut score: i32 = 0;

        let norm_exe = normalize_alnum(stem);
        if !norm_exe.is_empty()
            && !norm_game.is_empty()
            && (norm_exe.contains(&norm_game) || norm_game.contains(&norm_exe))
        {
            score += 15;
        }

        if is_under_binaries_win64(exe) {
            score += 5;
        }

        if let Ok(meta) = fs::metadata(exe)
            && meta.len() > 5 * 1024 * 1024
        {
            score += 10;
        }

        if let Some(dir) = exe.parent()
            && has_nearby_upscaler_dll(dir)
        {
            score += 25;
        }

        if score > best_score {
            best_score = score;
            best_dir = exe.parent().map(Path::to_path_buf);
        }
    }

    best_dir.or_else(|| {
        if ue_exes.len() == 1 {
            ue_exes[0].parent().map(Path::to_path_buf)
        } else {
            Some(install_dir.to_path_buf())
        }
    })
}

/// Launch-time fallback: inspects `argv` for an existing Windows `.exe` path and returns its parent dir.
pub fn detect_exe_dir_from_argv(argv: &[String]) -> Option<PathBuf> {
    for tok in argv {
        let trimmed = tok.trim();
        if trimmed.len() < 5 {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if !lower.ends_with(".exe") {
            continue;
        }
        let p = Path::new(trimmed);
        if p.is_file()
            && let Some(parent) = p.parent()
        {
            return Some(parent.to_path_buf());
        }
    }
    None
}

/// Scans `install_dir` for known anti-cheat executables/DLLs and Steam install scripts (`*.vdf`).
pub fn detect_anticheat(install_dir: &Path) -> AntiCheatReport {
    let mut report = AntiCheatReport::default();
    if !install_dir.is_dir() {
        return report;
    }

    let mut seen: HashSet<String> = HashSet::new();
    walk_anticheat(install_dir, 0, 5, &mut seen, &mut report.indicators);
    report.indicators.sort();
    report.detected = !report.indicators.is_empty();
    report
}

/// Scans the game folder for native upscaler / frame-gen DLLs and anti-cheat indicators.
pub fn scan_game_capabilities(game_dir: &Path, install_dir: Option<&Path>) -> GameCapabilities {
    let mut caps = GameCapabilities::default();
    let scan_root = install_dir.unwrap_or(game_dir);
    caps.anticheat = detect_anticheat(scan_root);

    if !game_dir.is_dir() {
        return caps;
    }

    let mut all_names: HashSet<String> = HashSet::new();
    let mut non_opti_names: HashSet<String> = HashSet::new();
    collect_lower_filenames(game_dir, 0, 3, false, &mut all_names, &mut non_opti_names);

    caps.has_native_dlssg = non_opti_names.contains("nvngx_dlssg.dll");
    caps.has_native_fsr3 = non_opti_names.contains("ffx_fsr3_api_x64.dll")
        || non_opti_names.contains("ffx_fsr3_api_dx12_x64.dll")
        || non_opti_names.contains("amd_fidelityfx_framegeneration_dx12.dll");
    caps.has_streamline = non_opti_names
        .iter()
        .any(|n| n.starts_with("sl.") || n.contains("streamline"));
    caps.has_xefg_deps =
        all_names.contains("libxess_fg.dll") && all_names.contains("libxell.dll");
    caps.has_fsrfg_deps = non_opti_names.contains("amd_fidelityfx_dx12.dll")
        || (non_opti_names.contains("amd_fidelityfx_loader_dx12.dll")
            && non_opti_names.contains("amd_fidelityfx_framegeneration_dx12.dll"));
    caps.has_dx12_hint = non_opti_names.contains("d3d12.dll")
        || non_opti_names.contains("d3d12core.dll")
        || caps.has_native_dlssg
        || caps.has_native_fsr3
        || caps.has_xefg_deps;

    caps
}

fn has_nearby_upscaler_dll(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".dll") {
            continue;
        }
        if UPSCALER_DLL_SUBSTRINGS.iter().any(|s| lower.contains(s)) {
            return true;
        }
    }
    false
}

fn normalize_alnum(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn collect_files_by_ext(
    dir: &Path,
    ext: &str,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            collect_files_by_ext(&path, ext, depth + 1, max_depth, out);
        } else if ft.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            out.push(path);
        }
    }
}

fn walk_anticheat(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    seen: &mut HashSet<String>,
    indicators: &mut Vec<String>,
) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();

        if ft.is_dir() {
            if lower == "easyanticheat" || lower == "battleye" {
                let tag = format!("Folder: {name}");
                if seen.insert(tag.clone()) {
                    indicators.push(tag);
                }
            }
            walk_anticheat(&path, depth + 1, max_depth, seen, indicators);
        } else if ft.is_file() {
            if ANTICHEAT_FILE_NAMES.iter().any(|ac| *ac == lower) {
                let tag = format!("File: {name}");
                if seen.insert(tag.clone()) {
                    indicators.push(tag);
                }
            } else if lower.ends_with(".vdf")
                && let Ok(meta) = entry.metadata()
                && meta.len() <= MAX_VDF_BYTES
                && let Ok(text) = fs::read_to_string(&path)
            {
                let lower_text = text.to_ascii_lowercase();
                if lower_text.contains("anticheat")
                    || lower_text.contains("anti-cheat")
                    || lower_text.contains("battleye")
                {
                    let tag = format!("Steam script: {name}");
                    if seen.insert(tag.clone()) {
                        indicators.push(tag);
                    }
                }
            }
        }
    }
}

fn collect_lower_filenames(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    inside_optiscaler_dir: bool,
    all_names: &mut HashSet<String>,
    non_opti_names: &mut HashSet<String>,
) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_ascii_lowercase) else {
            continue;
        };
        if ft.is_dir() {
            let child_opti = inside_optiscaler_dir || (depth == 0 && name == "optiscaler");
            collect_lower_filenames(
                &path,
                depth + 1,
                max_depth,
                child_opti,
                all_names,
                non_opti_names,
            );
        } else if ft.is_file() {
            if !inside_optiscaler_dir {
                non_opti_names.insert(name.clone());
            }
            all_names.insert(name);
        }
    }
}
