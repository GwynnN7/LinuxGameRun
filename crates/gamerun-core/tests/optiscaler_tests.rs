use std::collections::BTreeMap;
use std::fs;

use gamerun_core::config::{Config, GameConfig};
use gamerun_core::optiscaler::catalog::{OptiScalerCatalog, fsr4_cache_dir, optiscaler_build_dir};
use gamerun_core::optiscaler::detect::{detect_anticheat, detect_exe_dir};
use gamerun_core::optiscaler::ini::{
    IniDocument, build_managed_ini_patches, format_vk_label, probe_ini_schema,
};
use gamerun_core::optiscaler::install::{
    SyncOutcome, load_manifest, resolve_optiscaler_ini_path, sync_game, uninstall_game,
};
use gamerun_core::optiscaler::{
    FakenvapiMode, FrameGenConfig, FrameGenMultiplier, FrameGenOutput, FrameGenOverride,
    FrameGenRoute, Fsr4Variant, NvngxReplacement, OptiScalerChannel, OptiScalerGameConfig,
    OutputUpscaler, ResolvedOptiScalerConfig, ShortcutKeysOverride, SpoofingMode, UpscalingQuality,
    merge_winedlloverrides,
};
use gamerun_core::resolve::{ResolveRequest, RuntimeContext, resolve_command};
use tempfile::tempdir;

#[test]
fn optiscaler_config_toml_roundtrip_and_winedlloverrides_merge() {
    let mut cfg = Config::empty();
    cfg.optiscaler.channel = OptiScalerChannel::Nightly;
    cfg.optiscaler.fsr4_variant = Fsr4Variant::Int8;
    cfg.optiscaler.fsr4_version = "FSR_4.1.2_RX7000_Exact".to_string();
    cfg.optiscaler.output_upscaler = OutputUpscaler::Fsr4;
    cfg.optiscaler.upscaling_quality = UpscalingQuality::Quality;
    cfg.optiscaler.frame_gen = FrameGenConfig {
        output: FrameGenOutput::XeFg,
        multiplier: FrameGenMultiplier::X2,
        route: FrameGenRoute::DlssGStreamline,
        advanced_routes: false,
        nvngx_replacement: NvngxReplacement::None,
        streamline_version: "latest".to_string(),
        dynamic_target_fps: None,
    };
    cfg.optiscaler.shortcuts.menu = "0x24".to_string();

    let mut game = GameConfig::default();
    game.custom_env.insert(
        "WINEDLLOVERRIDES".to_string(),
        "dinput8=n,b;dxgi=b".to_string(),
    );
    game.optiscaler = Some(OptiScalerGameConfig {
        enabled: true,
        injection_dll: Some("winmm.dll".to_string()),
        fakenvapi: Some(FakenvapiMode::Enabled),
        frame_gen: Some(FrameGenOverride {
            multiplier: Some(FrameGenMultiplier::X3),
            ..Default::default()
        }),
        shortcuts: Some(ShortcutKeysOverride {
            fg_toggle: Some("0x79".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    });
    cfg.games.insert("steam:1091500".to_string(), game);

    let toml_text = cfg.to_toml_pretty().expect("serialize toml");
    let parsed = Config::from_toml_str(&toml_text, std::path::Path::new("config.toml"))
        .expect("deserialize toml");
    assert_eq!(parsed, cfg);

    let ctx = RuntimeContext::with_env_and_hz_provider(BTreeMap::new(), || Some(144));
    let resolved = resolve_command(
        &parsed,
        &ResolveRequest {
            game_override: Some("steam:1091500".to_string()),
            game_cmd: vec!["./game".to_string()],
            ..Default::default()
        },
        &ctx,
    );

    let opti = resolved.optiscaler.expect("optiscaler resolved");
    assert_eq!(opti.channel, OptiScalerChannel::Nightly);
    assert_eq!(opti.injection_dll, "winmm.dll");
    assert_eq!(opti.frame_gen.multiplier, FrameGenMultiplier::X3);
    assert_eq!(opti.frame_gen.summary_label(), "Intel XeFG x3");
    assert_eq!(opti.shortcuts.menu, "0x24");
    assert_eq!(opti.shortcuts.fg_toggle, "0x79");

    let overrides = resolved
        .merged_env
        .get("WINEDLLOVERRIDES")
        .expect("WINEDLLOVERRIDES present");
    assert_eq!(overrides, "dinput8=n,b;dxgi=b;winmm=n,b;nvapi64=n,b");

    // Verify merge deduplicates case-insensitively.
    assert_eq!(
        merge_winedlloverrides(Some("DXGI=b;dinput8=n,b"), &[("dxgi".to_string(), "n,b")]),
        "DXGI=n,b;dinput8=n,b"
    );
}

#[test]
fn exe_detection_and_anticheat_scan() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // Create a root launcher + Unreal Binaries/Win64 shipping exe with nearby DLSS DLL.
    fs::write(root.join("MyGameLauncher.exe"), vec![0u8; 1024]).unwrap();
    let win64 = root.join("GameProj/Binaries/Win64");
    fs::create_dir_all(&win64).unwrap();
    fs::write(win64.join("CrashReportClient.exe"), vec![0u8; 1024]).unwrap();
    fs::write(
        win64.join("CyberGame-Win64-Shipping.exe"),
        vec![0u8; 6 * 1024 * 1024],
    )
    .unwrap();
    fs::write(win64.join("nvngx_dlss.dll"), b"dll").unwrap();

    let detected = detect_exe_dir(root, "Cyber Game").expect("detect exe dir");
    assert_eq!(detected, win64);

    // Anti-cheat detection via VDF script + file.
    let ac_before = detect_anticheat(root);
    assert!(!ac_before.detected);
    fs::write(
        root.join("installscript.vdf"),
        "\"InstallScript\" { \"Run Process\" { \"Install Anti-Cheat\" {} } }",
    )
    .unwrap();
    fs::write(root.join("start_protected_game.exe"), b"eac").unwrap();
    let ac_after = detect_anticheat(root);
    assert!(ac_after.detected);
    assert!(ac_after.indicators.len() >= 2);
}

#[test]
fn ini_patcher_preserves_comments_and_handles_09_vs_010_schemas() {
    let template_nightly = "\
; Header comment
[Upscalers]
; Select Upscaler for Dx12 games
; xess, fsr21, fsr22, ffx (FSR 2.3; 3.1; 4.x), dlss
Dx11Upscaler=auto
Dx12Upscaler=auto
VulkanUpscaler=auto

[FrameGen]
Enabled=auto
FGInput=auto
FGOutput=auto
FGNvngxReplacement=auto

[Menu]
ShortcutKey=auto
FpsShortcutKey=auto
FpsCycleShortcutKey=auto
FGShortcutKey=auto
";

    let schema = probe_ini_schema(template_nightly);
    assert!(schema.uses_ffx_upscaler_names);
    assert!(schema.supports_nvngx_replacement);

    let mut global = gamerun_core::optiscaler::OptiScalerGlobalConfig {
        output_upscaler: OutputUpscaler::Fsr4,
        upscaling_quality: UpscalingQuality::Balanced,
        spoofing: SpoofingMode::False,
        ..Default::default()
    };
    global.frame_gen.output = FrameGenOutput::XeFg;
    global.frame_gen.multiplier = FrameGenMultiplier::X2;
    global.frame_gen.route = FrameGenRoute::DlssGStreamline;
    global.shortcuts.menu = "0x24".to_string();
    global.shortcuts.fg_toggle = "-1".to_string();

    let resolved = ResolvedOptiScalerConfig::resolve(
        &global,
        &OptiScalerGameConfig {
            enabled: true,
            ..Default::default()
        },
    );

    let mut doc = IniDocument::parse(template_nightly);
    for (s, k, v) in build_managed_ini_patches(&resolved, &schema, false) {
        doc.set(&s, &k, &v);
    }
    let rendered = doc.render();
    assert!(rendered.contains("; Header comment"));
    assert_eq!(doc.get("Upscalers", "Dx12Upscaler"), Some("ffx"));
    assert_eq!(doc.get("Upscalers", "Dx11Upscaler"), Some("ffx_12"));
    assert_eq!(doc.get("FrameGen", "Enabled"), Some("true"));
    assert_eq!(doc.get("FrameGen", "FGInput"), Some("dlssg"));
    assert_eq!(doc.get("FrameGen", "FGOutput"), Some("xefg"));
    assert_eq!(doc.get("XeFG", "InterpolationCount"), Some("1"));
    assert_eq!(
        doc.get("UpscaleRatio", "UpscaleRatioOverrideEnabled"),
        Some("true")
    );
    assert_eq!(
        doc.get("UpscaleRatio", "UpscaleRatioOverrideValue"),
        Some("1.7")
    );
    assert_eq!(doc.get("Spoofing", "Dxgi"), Some("false"));
    assert_eq!(doc.get("Menu", "ShortcutKey"), Some("0x24"));
    assert_eq!(doc.get("Menu", "FGShortcutKey"), Some("-1"));

    assert_eq!(format_vk_label("auto", "Insert"), "Default (Insert)");
    assert_eq!(format_vk_label("-1", "Insert"), "Disabled");
    assert_eq!(format_vk_label("0x24", "Insert"), "Home (0x24)");
}

#[test]
fn full_install_casing_fix_reshade_preserve_update_and_clean_uninstall() {
    let tmp = tempdir().unwrap();
    let data_root = tmp.path().join("data");
    let state_root = tmp.path().join("state");
    let game_dir = tmp.path().join("game");
    fs::create_dir_all(&game_dir).unwrap();

    // Pre-existing game files: ReShade at dxgi.dll and native FidelityFX DLL.
    fs::write(game_dir.join("dxgi.dll"), b"MZ...ReShade 6.0 binary...").unwrap();
    fs::write(game_dir.join("amdxcffx64.dll"), b"ORIGINAL_GAME_FSR").unwrap();

    // Populate a cached OptiScaler 0.9.5 build with lowercase `D3D12_Optiscaler`.
    let build_dir = optiscaler_build_dir(&data_root, OptiScalerChannel::Stable, "0.9.5");
    fs::create_dir_all(build_dir.join("D3D12_Optiscaler")).unwrap();
    fs::write(
        build_dir.join("OptiScaler.dll"),
        b"MZ...OptiScaler 0.9.5...",
    )
    .unwrap();
    fs::write(
        build_dir.join("D3D12_Optiscaler/D3D12Core.dll"),
        b"AGILITY_SDK",
    )
    .unwrap();
    fs::write(
        build_dir.join("OptiScaler.ini"),
        "[Upscalers]\nDx12Upscaler=auto\n[Menu]\nShortcutKey=auto\nShowFps=auto\n",
    )
    .unwrap();

    // Populate a cached FSR4 INT8 build.
    let fsr_dir = fsr4_cache_dir(&data_root, Fsr4Variant::Int8, "FSR_4.1.2");
    fs::create_dir_all(&fsr_dir).unwrap();
    fs::write(fsr_dir.join("amdxcffx64.dll"), b"NEW_FSR_4_1_2_INT8").unwrap();

    let catalog = OptiScalerCatalog::default();
    let mut global = gamerun_core::optiscaler::OptiScalerGlobalConfig {
        version: "0.9.5".to_string(),
        fsr4_version: "FSR_4.1.2".to_string(),
        output_upscaler: OutputUpscaler::Fsr4,
        ..Default::default()
    };
    global.shortcuts.menu = "0x24".to_string();

    let resolved = ResolvedOptiScalerConfig::resolve(
        &global,
        &OptiScalerGameConfig {
            enabled: true,
            ..Default::default()
        },
    );

    // 1. Fresh install.
    let out = sync_game(
        &data_root,
        &state_root,
        &catalog,
        "steam:999",
        &game_dir,
        &resolved,
        false,
    )
    .expect("install succeeds");
    assert!(matches!(out, SyncOutcome::Synced { .. }));

    // ReShade preserved as ReShade64.dll.
    assert!(game_dir.join("ReShade64.dll").is_file());
    assert_eq!(
        fs::read(game_dir.join("dxgi.dll")).unwrap(),
        b"MZ...OptiScaler 0.9.5..."
    );
    // Linux casing fix created `D3D12_OptiScaler/D3D12Core.dll`.
    assert!(game_dir.join("D3D12_OptiScaler/D3D12Core.dll").is_file());
    // FSR4 DLL swapped.
    assert_eq!(
        fs::read(game_dir.join("amdxcffx64.dll")).unwrap(),
        b"NEW_FSR_4_1_2_INT8"
    );

    // 2. Fast-path UpToDate check.
    let second = sync_game(
        &data_root,
        &state_root,
        &catalog,
        "steam:999",
        &game_dir,
        &resolved,
        false,
    )
    .expect("up to date check");
    assert_eq!(second, SyncOutcome::UpToDate);

    // 3. Simulate in-game menu edit (`ShowFps=true`), then force re-sync and verify preserved.
    let ini_path = resolve_optiscaler_ini_path(&game_dir);
    let mut edited = IniDocument::parse(&fs::read_to_string(&ini_path).unwrap());
    edited.set("Menu", "ShowFps", "true");
    fs::write(&ini_path, edited.render()).unwrap();

    let resync = sync_game(
        &data_root,
        &state_root,
        &catalog,
        "steam:999",
        &game_dir,
        &resolved,
        true,
    )
    .expect("resync succeeds");
    assert!(matches!(resync, SyncOutcome::Synced { .. }));
    let after_ini = IniDocument::parse(&fs::read_to_string(&ini_path).unwrap());
    assert_eq!(after_ini.get("Menu", "ShowFps"), Some("true"));
    assert_eq!(after_ini.get("Menu", "ShortcutKey"), Some("0x24"));

    // 4. Uninstall cleanly restores original game DLLs and removes OptiScaler files.
    assert!(load_manifest(&state_root, "steam:999").is_some());
    let un = uninstall_game(&state_root, "steam:999").expect("uninstall succeeds");
    assert!(un.restored_backups >= 2);
    assert!(load_manifest(&state_root, "steam:999").is_none());
    assert_eq!(
        fs::read(game_dir.join("amdxcffx64.dll")).unwrap(),
        b"ORIGINAL_GAME_FSR"
    );
    assert_eq!(
        fs::read(game_dir.join("dxgi.dll")).unwrap(),
        b"MZ...ReShade 6.0 binary..."
    );
    assert!(!game_dir.join("ReShade64.dll").exists());
    assert!(!game_dir.join("D3D12_OptiScaler").exists());
    assert!(!game_dir.join("OptiScaler.ini").exists());
}

#[test]
fn fsr4_swap_only_mode_skips_optiscaler_and_restores_cleanly() {
    let tmp = tempdir().unwrap();
    let data_root = tmp.path().join("data");
    let state_root = tmp.path().join("state");
    let game_dir = tmp.path().join("game");
    fs::create_dir_all(&game_dir).unwrap();
    fs::write(game_dir.join("amdxcffx64.dll"), b"STOCK_FSR").unwrap();

    let fsr_dir = fsr4_cache_dir(&data_root, Fsr4Variant::Fp8, "4.1.2");
    fs::create_dir_all(&fsr_dir).unwrap();
    fs::write(fsr_dir.join("amdxcffx64.dll"), b"FP8_FSR_4_1_2").unwrap();

    let global = gamerun_core::optiscaler::OptiScalerGlobalConfig {
        version: "none".to_string(),
        fsr4_variant: Fsr4Variant::Fp8,
        fsr4_version: "4.1.2".to_string(),
        ..Default::default()
    };

    let resolved = ResolvedOptiScalerConfig::resolve(
        &global,
        &OptiScalerGameConfig {
            enabled: true,
            ..Default::default()
        },
    );
    assert!(resolved.is_fsr4_swap_only());
    assert!(resolved.required_winedlloverrides().is_empty());

    let out = sync_game(
        &data_root,
        &state_root,
        &OptiScalerCatalog::default(),
        "steam:777",
        &game_dir,
        &resolved,
        false,
    )
    .expect("swap-only install");
    assert!(matches!(out, SyncOutcome::Synced { .. }));
    assert_eq!(
        fs::read(game_dir.join("amdxcffx64.dll")).unwrap(),
        b"FP8_FSR_4_1_2"
    );
    assert!(!game_dir.join("dxgi.dll").exists());
    assert!(!game_dir.join("OptiScaler.ini").exists());

    uninstall_game(&state_root, "steam:777").expect("swap-only uninstall");
    assert_eq!(
        fs::read(game_dir.join("amdxcffx64.dll")).unwrap(),
        b"STOCK_FSR"
    );
}

#[test]
fn catalog_caps_all_channels_and_prunes_older_entries() {
    use gamerun_core::optiscaler::catalog::{
        MAX_BETA_CATALOG_ENTRIES, MAX_COMPONENT_CATALOG_ENTRIES, MAX_FSR4_CATALOG_ENTRIES,
        MAX_NIGHTLY_CATALOG_ENTRIES, MAX_STABLE_CATALOG_ENTRIES, ReleaseEntry,
    };

    let tmp = tempdir().unwrap();
    let data_root = tmp.path();

    let make_many = |prefix: &str, count: usize| -> Vec<ReleaseEntry> {
        (1..=count)
            .map(|i| ReleaseEntry {
                tag: format!("{prefix}-{i:02}"),
                download_url: None,
                is_prerelease: false,
            })
            .collect()
    };

    let catalog = OptiScalerCatalog {
        stable: make_many("0.9", 25),
        beta: make_many("beta", 25),
        nightly: make_many("nightly", 25),
        fsr4_int8: make_many("FSR_4.1", 25),
        fakenvapi: make_many("fake", 25),
        ..Default::default()
    };
    catalog.save(data_root).unwrap();

    // load() enforces caps across all categories even for pre-existing catalog.json files.
    let reloaded = OptiScalerCatalog::load(data_root);
    assert_eq!(reloaded.stable.len(), MAX_STABLE_CATALOG_ENTRIES);
    assert_eq!(reloaded.beta.len(), MAX_BETA_CATALOG_ENTRIES);
    assert_eq!(reloaded.nightly.len(), MAX_NIGHTLY_CATALOG_ENTRIES);
    assert_eq!(reloaded.fsr4_int8.len(), MAX_FSR4_CATALOG_ENTRIES);
    assert_eq!(reloaded.fakenvapi.len(), MAX_COMPONENT_CATALOG_ENTRIES);
    assert_eq!(reloaded.stable[0].tag, "0.9-01");
}
