use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use gamerun_core::config::Config;
use gamerun_core::launchers::heroic::{
    clear_game_runner, read_all_game_runners, read_game_runner, set_game_proton_runner,
};
use gamerun_core::launchers::steam::{
    apply_compat_tool_mappings_unchecked, list_official_steam_proton_tools,
    read_compat_tool_mappings, read_global_compat_tool,
};
use gamerun_core::launchers::vdf::patch_steam_compat_tool_mapping;
use gamerun_core::launchers::{DiscoveredGame, LauncherKind};
use gamerun_core::proton::catalog::{
    ProtonCatalog, ProtonReleaseEntry, parse_x86_hwcaps_from_cpuinfo, strip_tar_archive_ext,
};
use gamerun_core::proton::install::{
    clean_version_string, find_heroic_games_using_tool, find_rolling_update,
    find_steam_games_using_tool, format_clean_display_name, infer_rolling_source,
    is_release_installed, list_installed_tools, parse_compatibilitytool_vdf,
    rename_tool_display_name, rewrite_compatibilitytool_vdf, uninstall_tool,
};
use gamerun_core::proton::{
    ProtonArchiveKind, ProtonSourceApiKind, ProtonSourceDef, builtin_proton_sources,
    detect_proton_targets,
};
use tempfile::TempDir;

#[test]
fn steam_config_vdf_compat_tool_mapping_patch_roundtrip() {
    let dir = TempDir::new().unwrap();
    let steam_root = dir.path().join("Steam");
    let backups = dir.path().join("backups");
    fs::create_dir_all(steam_root.join("config")).unwrap();

    // Intentionally use lowercase "valve" and unrelated keys to verify surgical preservation.
    let initial_vdf = r#""InstallConfigStore"
{
	"Software"
	{
		"valve"
		{
			"Steam"
			{
				"AutoUpdateWindowEnabled"		"0"
				"CompatToolMapping"
				{
					"0"
					{
						"name"		"proton_experimental"
						"config"		""
						"priority"		"75"
					}
					"1245620"
					{
						"name"		"GE-Proton9-20"
						"config"		""
						"priority"		"250"
					}
				}
			}
		}
	}
}
"#;
    fs::write(steam_root.join("config/config.vdf"), initial_vdf).unwrap();

    let mappings = read_compat_tool_mappings(&steam_root).unwrap();
    assert_eq!(
        mappings.get("0").map(String::as_str),
        Some("proton_experimental")
    );
    assert_eq!(
        mappings.get("1245620").map(String::as_str),
        Some("GE-Proton9-20")
    );
    assert_eq!(
        read_global_compat_tool(&steam_root).as_deref(),
        Some("proton_experimental")
    );

    // Update 1245620, add 1091500, and clear 0.
    let res = apply_compat_tool_mappings_unchecked(
        &steam_root,
        &[
            ("1245620".to_string(), Some("GE-Proton9-25".to_string())),
            ("1091500".to_string(), Some("Proton-EM-10".to_string())),
            ("0".to_string(), None),
        ],
        &backups,
    )
    .unwrap();

    assert!(res.backup_path.is_file());
    assert_eq!(res.patched_count, 3);

    let updated_text = fs::read_to_string(steam_root.join("config/config.vdf")).unwrap();
    assert!(updated_text.contains("\"AutoUpdateWindowEnabled\"\t\t\"0\""));

    let updated = read_compat_tool_mappings(&steam_root).unwrap();
    assert_eq!(updated.get("0"), None);
    assert_eq!(
        updated.get("1245620").map(String::as_str),
        Some("GE-Proton9-25")
    );
    assert_eq!(
        updated.get("1091500").map(String::as_str),
        Some("Proton-EM-10")
    );

    // Fresh config.vdf without CompatToolMapping creates the section cleanly.
    let fresh_vdf = r#""InstallConfigStore"
{
	"Software"
	{
		"Valve"
		{
			"Steam"
			{
				"Accounts"
				{
				}
			}
		}
	}
}
"#;
    let patched_fresh = patch_steam_compat_tool_mapping(
        fresh_vdf,
        &[("400".to_string(), Some("GE-Proton9-25".to_string()))],
    )
    .unwrap();
    assert!(patched_fresh.contains("\"CompatToolMapping\""));
    assert!(patched_fresh.contains("\"GE-Proton9-25\""));
}

#[test]
fn heroic_game_runner_read_set_and_clear() {
    let dir = TempDir::new().unwrap();
    let heroic_dir = dir.path().join("heroic");
    let games_cfg = heroic_dir.join("GamesConfig");
    let proton_dir = heroic_dir.join("tools/proton/GE-Proton9-25");
    fs::create_dir_all(&games_cfg).unwrap();
    fs::create_dir_all(&proton_dir).unwrap();

    // Existing Heroic config using a Wine runner with Wine-specific keys + unrelated game setting.
    let existing = r#"{
  "CyberApp": {
    "autoInstallDxvk": true,
    "wineVersion": {
      "bin": "/home/user/.config/heroic/tools/wine/Wine-GE-8-26/bin/wine",
      "name": "Wine - Wine-GE-8-26",
      "type": "wine",
      "lib": "/some/lib64",
      "lib32": "/some/lib",
      "wineserver": "/some/wineserver"
    }
  },
  "version": "v0",
  "explicit": true
}"#;
    fs::write(games_cfg.join("CyberApp.json"), existing).unwrap();

    let before = read_game_runner(&heroic_dir, "CyberApp").unwrap();
    assert_eq!(before.runner_type, "wine");
    assert_eq!(before.dir_name.as_deref(), Some("Wine-GE-8-26"));

    // Switch to Proton build — Wine-specific keys must be cleaned up while autoInstallDxvk stays.
    set_game_proton_runner(
        &heroic_dir,
        "CyberApp",
        &proton_dir,
        "Proton - GE-Proton9-25",
    )
    .unwrap();

    let raw_after = fs::read_to_string(games_cfg.join("CyberApp.json")).unwrap();
    assert!(raw_after.contains("\"autoInstallDxvk\": true"));
    assert!(!raw_after.contains("wineserver"));
    assert!(!raw_after.contains("lib32"));

    let after = read_game_runner(&heroic_dir, "CyberApp").unwrap();
    assert_eq!(after.runner_type, "proton");
    assert!(after.matches_tool_folder("GE-Proton9-25"));

    // Also works when creating a brand-new GamesConfig file for an app without one.
    set_game_proton_runner(
        &heroic_dir,
        "BrandNewApp",
        &proton_dir,
        "Proton - GE-Proton9-25",
    )
    .unwrap();
    let all = read_all_game_runners(&heroic_dir);
    assert_eq!(all.len(), 2);

    // Clear runner resets back to Heroic default.
    clear_game_runner(&heroic_dir, "CyberApp").unwrap();
    assert!(read_game_runner(&heroic_dir, "CyberApp").is_none());
}

#[test]
fn installed_tools_scanning_vdf_sorting_usage_and_safe_uninstall() {
    let dir = TempDir::new().unwrap();
    let compat_dir = dir.path().join("compatibilitytools.d");
    let outside_dir = dir.path().join("outside_folder");
    fs::create_dir_all(&compat_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();

    // Hidden staging dir must be ignored.
    fs::create_dir_all(compat_dir.join(".proton_stage_123")).unwrap();

    for (folder, internal, display, version_txt) in [
        ("GE-Proton9-4", "GE-Proton9-4", "GE-Proton9-4", Some("9-4")),
        (
            "GE-Proton9-25",
            "GE-Proton9-25",
            "GE-Proton9-25",
            Some("9-25"),
        ),
        (
            "proton-cachyos-10.0-slr",
            "proton-cachyos-10.0-slr",
            "Proton-CachyOS 10.0",
            None,
        ),
        ("GE-Proton10-1", "GE-Proton10-1", "GE-Proton10-1", None),
    ] {
        let p = compat_dir.join(folder);
        fs::create_dir_all(&p).unwrap();
        let vdf = format!(
            r#""compatibilitytools"
{{
  "compat_tools"
  {{
    "{internal}"
    {{
      "install_path" "."
      "display_name" "{display}"
      "from_oslist"  "windows"
      "to_oslist"    "linux"
    }}
  }}
}}
"#
        );
        fs::write(p.join("compatibilitytool.vdf"), vdf).unwrap();
        fs::write(p.join("proton"), b"#!/usr/bin/env python3\n").unwrap();
        if let Some(vt) = version_txt {
            fs::write(p.join("VERSION.txt"), format!("{vt}\n")).unwrap();
        }
    }

    let parsed = parse_compatibilitytool_vdf(
        &fs::read_to_string(compat_dir.join("proton-cachyos-10.0-slr/compatibilitytool.vdf"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        parsed,
        (
            "proton-cachyos-10.0-slr".to_string(),
            "Proton-CachyOS 10.0".to_string()
        )
    );

    let tools = list_installed_tools(&compat_dir);
    assert_eq!(tools.len(), 4);
    // Natural descending sort puts GE-Proton10-1 before GE-Proton9-25 before GE-Proton9-4.
    let ge_order: Vec<&str> = tools
        .iter()
        .filter(|t| t.dir_name.starts_with("GE-Proton"))
        .map(|t| t.dir_name.as_str())
        .collect();
    assert_eq!(
        ge_order,
        vec!["GE-Proton10-1", "GE-Proton9-25", "GE-Proton9-4"]
    );

    let sample_release = ProtonReleaseEntry {
        tag: "GE-Proton9-25".to_string(),
        release_tag: "GE-Proton9-25".to_string(),
        asset_name: "GE-Proton9-25.tar.gz".to_string(),
        expected_dir_name: strip_tar_archive_ext("GE-Proton9-25.tar.gz"),
        download_url: "https://example.invalid/GE-Proton9-25.tar.gz".to_string(),
        checksum_url: None,
        size_bytes: Some(1234),
        published_date: Some("2025-02-14".to_string()),
        info_url: None,
    };
    assert!(is_release_installed(&tools, &sample_release));

    // Game usage matching
    let games = vec![
        DiscoveredGame {
            key: "steam:1245620".to_string(),
            launcher: LauncherKind::Steam,
            raw_id: "1245620".to_string(),
            name: "Elden Ring".to_string(),
            install_dir: None,
            size_on_disk: None,
            cover_art_path: None,
            is_tool: false,
            existing_launch_options: None,
            has_gamerun_launch_option: false,
            runner_tag: None,
        },
        DiscoveredGame {
            key: "heroic:CyberApp".to_string(),
            launcher: LauncherKind::Heroic,
            raw_id: "CyberApp".to_string(),
            name: "Cyberpunk 2077".to_string(),
            install_dir: None,
            size_on_disk: None,
            cover_art_path: None,
            is_tool: false,
            existing_launch_options: None,
            has_gamerun_launch_option: false,
            runner_tag: Some("GOG".to_string()),
        },
    ];
    let mut steam_map = BTreeMap::new();
    steam_map.insert("0".to_string(), "GE-Proton9-25".to_string());
    steam_map.insert("1245620".to_string(), "GE-Proton9-25".to_string());
    let steam_used =
        find_steam_games_using_tool(&steam_map, &games, "GE-Proton9-25", "GE-Proton9-25");
    assert_eq!(
        steam_used,
        vec![("1245620".to_string(), "Elden Ring".to_string())]
    );

    let mut heroic_map = BTreeMap::new();
    heroic_map.insert(
        "CyberApp".to_string(),
        gamerun_core::launchers::heroic::HeroicRunnerRef {
            name: "Proton - GE-Proton9-25".to_string(),
            bin: PathBuf::from("/tmp/tools/proton/GE-Proton9-25/proton"),
            runner_type: "proton".to_string(),
            dir_name: Some("GE-Proton9-25".to_string()),
        },
    );
    let heroic_used = find_heroic_games_using_tool(&heroic_map, &games, "GE-Proton9-25");
    assert_eq!(
        heroic_used,
        vec![("CyberApp".to_string(), "Cyberpunk 2077".to_string())]
    );

    // Uninstall refuses anything outside compat_dir!
    assert!(uninstall_tool(&compat_dir, &outside_dir).is_err());
    assert!(outside_dir.exists());

    // Valid direct child uninstall succeeds.
    uninstall_tool(&compat_dir, &compat_dir.join("GE-Proton9-4")).unwrap();
    assert!(!compat_dir.join("GE-Proton9-4").exists());
}

#[test]
fn official_steam_proton_discovery() {
    let dir = TempDir::new().unwrap();
    let steam_root = dir.path().join("Steam");
    let steamapps = steam_root.join("steamapps");
    fs::create_dir_all(steamapps.join("common/Proton - Experimental")).unwrap();
    fs::create_dir_all(steamapps.join("common/Proton 9.0")).unwrap();

    fs::write(
        steamapps.join("appmanifest_1493710.acf"),
        r#""AppState" { "appid" "1493710" "name" "Proton - Experimental" "installdir" "Proton - Experimental" }"#,
    )
    .unwrap();
    fs::write(
        steamapps.join("appmanifest_2805730.acf"),
        r#""AppState" { "appid" "2805730" "name" "Proton 9.0" "installdir" "Proton 9.0" }"#,
    )
    .unwrap();
    // Anti-cheat runtime must not be listed as a selectable Proton version.
    fs::write(
        steamapps.join("appmanifest_1826330.acf"),
        r#""AppState" { "appid" "1826330" "name" "Proton EasyAntiCheat Runtime" "installdir" "Proton EasyAntiCheat Runtime" }"#,
    )
    .unwrap();

    let official = list_official_steam_proton_tools(&steam_root);
    assert_eq!(official.len(), 2);
    assert_eq!(official[0].internal_name, "proton_experimental");
    assert_eq!(official[1].internal_name, "proton_9");
}

#[test]
fn proton_config_toml_roundtrip_and_targets() {
    let empty = Config::empty();
    let empty_toml = empty.to_toml_pretty().unwrap();
    assert!(!empty_toml.contains("[proton]"));

    let mut cfg = Config::empty();
    cfg.proton.github_token = Some("ghp_example123".to_string());
    cfg.proton.custom_install_dir = Some("/tmp/custom-proton".to_string());
    cfg.proton.custom_sources.push(ProtonSourceDef {
        id: "my-fork".to_string(),
        name: "My Proton Fork".to_string(),
        description: "Test fork".to_string(),
        api_kind: ProtonSourceApiKind::GithubReleases,
        repo: "someone/proton-fork".to_string(),
        info_base_url: String::new(),
        archive_kind: ProtonArchiveKind::TarXz,
        cachyos_hwcaps: false,
        enabled: true,
        is_builtin: false,
    });

    let serialized = cfg.to_toml_pretty().unwrap();
    let parsed = Config::from_toml_str(&serialized, Path::new("config.toml")).unwrap();
    assert_eq!(
        parsed.proton.github_token.as_deref(),
        Some("ghp_example123")
    );
    assert_eq!(
        parsed.proton.custom_install_dir.as_deref(),
        Some("/tmp/custom-proton")
    );
    assert_eq!(parsed.proton.custom_sources.len(), 1);
    assert_eq!(parsed.proton.effective_sources().len(), 5);

    let targets = detect_proton_targets(
        &parsed,
        Some(Path::new("/fake/steam")),
        Some(Path::new("/fake/heroic")),
    );
    assert_eq!(targets.len(), 3);

    // Catalog save/load roundtrip
    let dir = TempDir::new().unwrap();
    let mut cat = ProtonCatalog {
        last_checked_unix: Some(1_700_000_000),
        ..Default::default()
    };
    cat.sources.insert(
        "ge-proton".to_string(),
        vec![ProtonReleaseEntry {
            tag: "GE-Proton9-25".to_string(),
            release_tag: "GE-Proton9-25".to_string(),
            asset_name: "GE-Proton9-25.tar.gz".to_string(),
            expected_dir_name: "GE-Proton9-25".to_string(),
            download_url: "https://example.invalid/a.tar.gz".to_string(),
            checksum_url: None,
            size_bytes: Some(500_000_000),
            published_date: Some("2025-02-14".to_string()),
            info_url: None,
        }],
    );
    cat.save(dir.path()).unwrap();
    let loaded = ProtonCatalog::load(dir.path());
    assert_eq!(loaded, cat);
}

#[test]
fn cpuinfo_hwcaps_parsing() {
    let v3_cpuinfo = "processor\t: 0\nflags\t\t: fpu sse4_1 sse4_2 ssse3 avx avx2\n";
    let caps = parse_x86_hwcaps_from_cpuinfo(v3_cpuinfo);
    assert!(caps.contains("x86_64"));
    assert!(caps.contains("x86_64_v2"));
    assert!(caps.contains("x86_64_v3"));
    assert!(!caps.contains("x86_64_v4"));

    let v4_cpuinfo =
        "flags : ssse3 sse4_1 sse4_2 avx avx2 avx512f avx512bw avx512cd avx512dq avx512vl\n";
    let caps4 = parse_x86_hwcaps_from_cpuinfo(v4_cpuinfo);
    assert!(caps4.contains("x86_64_v4"));
}

#[cfg(feature = "proton-net")]
#[test]
fn sha512_verification_and_safe_tar_extraction() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::AtomicBool;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use gamerun_core::proton::download::{extract_tar_archive_safely, verify_sha512_file};
    use sha2::{Digest, Sha512};

    let dir = TempDir::new().unwrap();
    let archive_path = dir.path().join("GE-Proton9-25.tar.gz");
    let dest_dir = dir.path().join("compatibilitytools.d");

    // 1. Build a valid .tar.gz with top-level dir, executable file, and safe relative symlink.
    {
        let file = fs::File::create(&archive_path).unwrap();
        let gz = GzEncoder::new(file, Compression::default());
        let mut tar = tar::Builder::new(gz);

        let mut dir_hdr = tar::Header::new_gnu();
        dir_hdr.set_entry_type(tar::EntryType::Directory);
        dir_hdr.set_size(0);
        dir_hdr.set_mode(0o755);
        dir_hdr.set_cksum();
        tar.append_data(&mut dir_hdr, "GE-Proton9-25", &[][..])
            .unwrap();

        let script = b"#!/bin/sh\necho proton\n";
        let mut file_hdr = tar::Header::new_gnu();
        file_hdr.set_entry_type(tar::EntryType::Regular);
        file_hdr.set_size(script.len() as u64);
        file_hdr.set_mode(0o755);
        file_hdr.set_cksum();
        tar.append_data(&mut file_hdr, "GE-Proton9-25/proton", &script[..])
            .unwrap();

        let mut link_hdr = tar::Header::new_gnu();
        link_hdr.set_entry_type(tar::EntryType::Symlink);
        link_hdr.set_size(0);
        link_hdr.set_mode(0o777);
        tar.append_link(&mut link_hdr, "GE-Proton9-25/proton-link", "proton")
            .unwrap();

        let gz = tar.into_inner().unwrap();
        gz.finish().unwrap();
    }

    // Verify SHA-512 check passes on matching digest and fails on wrong digest.
    let bytes = fs::read(&archive_path).unwrap();
    let hex: String = Sha512::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    verify_sha512_file(&archive_path, &format!("{hex}  GE-Proton9-25.tar.gz\n")).unwrap();
    assert!(verify_sha512_file(&archive_path, &"0".repeat(128)).is_err());

    // Extract safely and verify executable mode + relative symlink preserved.
    let cancel = AtomicBool::new(false);
    let mut progress_hits = 0usize;
    let installed_path = extract_tar_archive_safely(
        &archive_path,
        &dest_dir,
        "GE-Proton9-25",
        None,
        false,
        &cancel,
        &mut |n| progress_hits = n,
    )
    .unwrap();
    assert_eq!(installed_path, dest_dir.join("GE-Proton9-25"));
    assert!(progress_hits >= 3);
    let mode = fs::metadata(installed_path.join("proton"))
        .unwrap()
        .permissions()
        .mode();
    assert_ne!(mode & 0o111, 0, "executable bit should be preserved");
    assert_eq!(
        fs::read_link(installed_path.join("proton-link")).unwrap(),
        Path::new("proton")
    );

    // Extract into a rolling "Proton-GE Latest" slot and verify atomic rename + metadata.
    let rolling_path = extract_tar_archive_safely(
        &archive_path,
        &dest_dir,
        "GE-Proton9-25",
        Some("Proton-GE Latest"),
        false,
        &cancel,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(rolling_path, dest_dir.join("Proton-GE Latest"));
    assert!(rolling_path.join("proton").is_file());

    // 2. Verify an escaping symlink is rejected cleanly without touching destination.
    let bad_archive = dir.path().join("evil.tar.gz");
    {
        let file = fs::File::create(&bad_archive).unwrap();
        let gz = GzEncoder::new(file, Compression::default());
        let mut tar = tar::Builder::new(gz);
        let mut link_hdr = tar::Header::new_gnu();
        link_hdr.set_entry_type(tar::EntryType::Symlink);
        link_hdr.set_size(0);
        link_hdr.set_mode(0o777);
        tar.append_link(&mut link_hdr, "EvilProton/escape", "../../etc/passwd")
            .unwrap();
        let mut gz = tar.into_inner().unwrap();
        gz.flush().unwrap();
        gz.finish().unwrap();
    }
    assert!(
        extract_tar_archive_safely(
            &bad_archive,
            &dest_dir,
            "EvilProton",
            None,
            false,
            &cancel,
            &mut |_| {}
        )
        .is_err()
    );
    assert!(!dest_dir.join("EvilProton").exists());
}

#[test]
fn rolling_latest_detection_clean_names_and_rename() {
    assert_eq!(
        clean_version_string("1797275376 GE-Proton11-19"),
        "GE-Proton11-19"
    );
    assert_eq!(
        clean_version_string("1797455141 cachyos-11.0-20261204-slr"),
        "cachyos-11.0-20261204-slr"
    );
    assert_eq!(
        format_clean_display_name("proton-cachyos-11.0-20261204-slr-x86_64_v3"),
        "Proton-CachyOS 11.0-20261204 (v3)"
    );
    assert_eq!(
        format_clean_display_name("proton-cachyos-11.0-20261204-slr-x86_64"),
        "Proton-CachyOS 11.0-20261204"
    );
    assert_eq!(
        format_clean_display_name("GE-Proton11-19"),
        "GE-Proton11-19"
    );

    let dir = TempDir::new().unwrap();
    let compat_dir = dir.path().join("compatibilitytools.d");
    let ge_latest = compat_dir.join("Proton-GE Latest");
    let cachy_pinned = compat_dir.join("proton-cachyos-11.0-20261204-slr-x86_64_v3");
    fs::create_dir_all(&ge_latest).unwrap();
    fs::create_dir_all(&cachy_pinned).unwrap();

    // Pre-existing Proton-GE Latest (no .gamerun-proton.json, timestamped `version` file)
    fs::write(ge_latest.join("version"), "1797275376 GE-Proton11-19\n").unwrap();
    rewrite_compatibilitytool_vdf(&ge_latest, Some("Proton-GE Latest"), "Proton-GE Latest")
        .unwrap();

    // Pinned CachyOS build whose display_name we rename while preserving Steam internal ID
    rewrite_compatibilitytool_vdf(
        &cachy_pinned,
        Some("proton-cachyos-11.0-20261204-slr-x86_64_v3"),
        "proton-cachyos-11.0-20261204-slr-x86_64_v3",
    )
    .unwrap();
    rename_tool_display_name(&cachy_pinned, "Proton-CachyOS 11.0 (v3)").unwrap();

    let (internal, display) = parse_compatibilitytool_vdf(
        &fs::read_to_string(cachy_pinned.join("compatibilitytool.vdf")).unwrap(),
    )
    .unwrap();
    assert_eq!(internal, "proton-cachyos-11.0-20261204-slr-x86_64_v3");
    assert_eq!(display, "Proton-CachyOS 11.0 (v3)");

    let installed = list_installed_tools(&compat_dir);
    assert_eq!(installed.len(), 2);
    // Rolling "Latest" slot sorts first.
    assert_eq!(installed[0].display_name, "Proton-GE Latest");
    assert_eq!(installed[0].version_text.as_deref(), Some("GE-Proton11-19"));

    let sources = builtin_proton_sources();
    let inferred = infer_rolling_source(&installed[0], &sources).unwrap();
    assert_eq!(inferred.id, "ge-proton");

    let mut cat = ProtonCatalog::default();
    cat.sources.insert(
        "ge-proton".to_string(),
        vec![ProtonReleaseEntry {
            tag: "GE-Proton11-20".to_string(),
            release_tag: "GE-Proton11-20".to_string(),
            asset_name: "GE-Proton11-20.tar.gz".to_string(),
            expected_dir_name: "GE-Proton11-20".to_string(),
            download_url: "https://example.invalid/GE-Proton11-20.tar.gz".to_string(),
            checksum_url: None,
            size_bytes: Some(500_000_000),
            published_date: Some("2026-12-20".to_string()),
            info_url: None,
        }],
    );

    let upd = find_rolling_update(&installed[0], inferred, &cat).unwrap();
    assert_eq!(upd.tag, "GE-Proton11-20");
}
