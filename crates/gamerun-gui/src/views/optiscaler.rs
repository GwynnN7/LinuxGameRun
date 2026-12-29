use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use adw::prelude::*;
use gamerun_core::launchers::LauncherKind;
use gamerun_core::optiscaler::catalog::{
    ComponentKind, OptiScalerCatalog, format_fsr4_display_label, fsr4_cache_dir,
    import_custom_fsr4_path, import_custom_optiscaler_dir, list_downloaded_component_tags,
    list_downloaded_fsr4_tags, list_downloaded_optiscaler_tags, optiscaler_build_dir,
};
use gamerun_core::optiscaler::detect::{detect_anticheat, detect_exe_dir};
use gamerun_core::optiscaler::download::{
    ensure_resolved_components_cached, import_custom_archive, refresh_catalog,
};
use gamerun_core::optiscaler::ini::{VK_PRESET_KEYS, format_vk_label};
use gamerun_core::optiscaler::install::{
    InstallManifest, SyncOutcome, list_installed_manifests, load_manifest,
    resolve_optiscaler_ini_path, sync_game, uninstall_game,
};
use gamerun_core::optiscaler::{
    DEFAULT_SOURCE_BETA, DEFAULT_SOURCE_DLSS_ENABLER, DEFAULT_SOURCE_FAKENVAPI,
    DEFAULT_SOURCE_FSR4_FP8, DEFAULT_SOURCE_FSR4_INT8, DEFAULT_SOURCE_NIGHTLY,
    DEFAULT_SOURCE_NUKEM_FG, DEFAULT_SOURCE_OPTIPATCHER, DEFAULT_SOURCE_STABLE,
    DEFAULT_SOURCE_STREAMLINE, DEFAULT_SOURCE_XEFG_UNLOCK, FakenvapiMode, FrameGenConfig,
    FrameGenMultiplier, FrameGenOutput, FrameGenOverride, FrameGenRoute, Fsr4Variant,
    OptiScalerChannel, OptiScalerGameConfig, OutputUpscaler, PROXY_DLL_OPTIONS,
    ResolvedOptiScalerConfig, ShortcutKeysOverride, SpoofingMode, UpscalingQuality,
    optiscaler_data_root, optiscaler_state_root,
};
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use libadwaita as adw;

use crate::sidebar;
use crate::state::AppController;
use crate::style::{
    WidePreferencesPage, build_clean_combo_row, esc, make_icon_label_button, make_pill,
};

/// Builds the global **OptiScaler & FSR4** sidebar page.
pub fn build(ctrl: &Rc<AppController>) -> gtk::Widget {
    let page = WidePreferencesPage::new();
    let data_root = optiscaler_data_root();
    let state_root = optiscaler_state_root();
    let catalog = OptiScalerCatalog::load(&data_root);
    let installed_manifests = list_installed_manifests(&state_root);
    let global = ctrl.state.borrow().config.optiscaler.clone();

    // ── 1. Releases, Cache & Behavior ────────────────────────────────────────
    let cache_group = adw::PreferencesGroup::builder()
        .title(esc("Releases & Local Cache"))
        .description("Downloads are located in ~/.local/share/gamerun/optiscaler/.")
        .build();

    let status_sub = format!(
        "Catalog: {} stable · {} beta · {} nightly · {} FSR4 INT8 · {} FSR4 FP8",
        catalog.stable.len(),
        catalog.beta.len(),
        catalog.nightly.len(),
        catalog.fsr4_int8.len(),
        catalog.fsr4_fp8.len()
    );
    let refresh_row = adw::ActionRow::builder()
        .title("GitHub Releases")
        .subtitle(esc(&status_sub))
        .build();

    let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    btn_box.set_valign(gtk::Align::Center);
    let refresh_btn = make_icon_label_button("view-refresh-symbolic", "Refresh Releases");
    let dl_defaults_btn = make_icon_label_button("folder-download-symbolic", "Download Defaults");
    dl_defaults_btn.add_css_class("suggested-action");
    btn_box.append(&refresh_btn);
    btn_box.append(&dl_defaults_btn);
    refresh_row.add_suffix(&btn_box);

    {
        let c = ctrl.clone();
        let btn = refresh_btn.clone();
        refresh_btn.connect_clicked(move |_| {
            let sources = c.state.borrow().config.optiscaler.sources.clone();
            let dr = optiscaler_data_root();
            btn.set_sensitive(false);
            c.begin_activity("Fetching OptiScaler & FSR4 releases from GitHub...");
            run_background(move || refresh_catalog(&dr, &sources, true), {
                let c = c.clone();
                let btn = btn.clone();
                move |res: gamerun_core::Result<
                    gamerun_core::optiscaler::download::CatalogRefreshResult,
                >| {
                    btn.set_sensitive(true);
                    c.end_activity();
                    match res {
                        Ok(r) => {
                            if r.warnings.is_empty() {
                                c.toast("OptiScaler releases updated");
                            } else {
                                c.toast(&format!(
                                    "Catalog updated with {} warning(s): {}",
                                    r.warnings.len(),
                                    r.warnings[0]
                                ));
                            }
                            c.rebuild_current_view();
                        }
                        Err(err) => c.toast(&format!("Catalog refresh failed: {err}")),
                    }
                }
            });
        });
    }

    {
        let c = ctrl.clone();
        let btn = dl_defaults_btn.clone();
        dl_defaults_btn.connect_clicked(move |_| {
            let g = c.state.borrow().config.optiscaler.clone();
            let resolved = ResolvedOptiScalerConfig::resolve(
                &g,
                &OptiScalerGameConfig {
                    enabled: true,
                    ..Default::default()
                },
            );
            let sources = g.sources.clone();
            let dr = optiscaler_data_root();
            btn.set_sensitive(false);
            c.begin_activity("Downloading selected default OptiScaler components...");
            run_background(
                move || ensure_resolved_components_cached(&dr, &sources, &resolved),
                {
                    let c = c.clone();
                    let btn = btn.clone();
                    move |res: gamerun_core::Result<(OptiScalerCatalog, Vec<String>)>| {
                        btn.set_sensitive(true);
                        c.end_activity();
                        match res {
                            Ok((_, warnings)) => {
                                if warnings.is_empty() {
                                    c.toast("Default OptiScaler components downloaded");
                                } else {
                                    c.toast(&format!("Downloaded with warning: {}", warnings[0]));
                                }
                                c.rebuild_current_view();
                            }
                            Err(err) => c.toast(&format!("Download failed: {err}")),
                        }
                    }
                },
            );
        });
    }
    cache_group.add(&refresh_row);

    // Global Update All Installed OptiScaler games row
    let installed_count = installed_manifests.len();
    let update_all_sub = if installed_count == 0 {
        "No games have OptiScaler installed yet".to_string()
    } else if installed_count == 1 {
        "Refresh releases, download updates, and sync 1 installed game".to_string()
    } else {
        format!(
            "Refresh releases, download updates, and sync all {installed_count} installed games"
        )
    };
    let update_all_row = adw::ActionRow::builder()
        .title("Installed Games")
        .subtitle(esc(&update_all_sub))
        .build();
    let update_all_label = if installed_count > 0 {
        format!("Update All ({installed_count})")
    } else {
        "Update All".to_string()
    };
    let update_all_btn =
        make_icon_label_button("software-update-available-symbolic", &update_all_label);
    update_all_btn.set_valign(gtk::Align::Center);
    update_all_btn.set_sensitive(installed_count > 0);
    if installed_count > 0 {
        update_all_btn.add_css_class("suggested-action");
    }
    {
        let c = ctrl.clone();
        let btn = update_all_btn.clone();
        update_all_btn.connect_clicked(move |_| {
            let (cfg_snapshot, game_names) = {
                let st = c.state.borrow();
                let mut names = std::collections::HashMap::new();
                for g in &st.discovery.games {
                    names.insert(g.key.clone(), g.name.clone());
                }
                (st.config.clone(), names)
            };
            let dr = optiscaler_data_root();
            let sr = optiscaler_state_root();
            let manifests = list_installed_manifests(&sr);
            if manifests.is_empty() {
                c.toast("No installed OptiScaler games to update");
                return;
            }

            btn.set_sensitive(false);
            c.begin_activity("Refreshing release catalog for Update All...");

            let (tx, rx) = mpsc::channel::<BulkUpdateMsg>();
            std::thread::spawn(move || {
                let total = manifests.len();
                let _ = tx.send(BulkUpdateMsg::Progress(
                    "Refreshing releases from GitHub...".to_string(),
                    None,
                ));
                let _ = refresh_catalog(&dr, &cfg_snapshot.optiscaler.sources, true);

                let mut updated = 0usize;
                let mut failed: Vec<String> = Vec::new();

                for (idx, manifest) in manifests.into_iter().enumerate() {
                    let gname = game_names
                        .get(&manifest.game_key)
                        .cloned()
                        .unwrap_or_else(|| manifest.game_key.clone());
                    let frac = (idx as f64) / (total as f64);
                    let _ = tx.send(BulkUpdateMsg::Progress(
                        format!("Updating {gname} ({}/{total})...", idx + 1),
                        Some(frac),
                    ));

                    let game_opti = cfg_snapshot
                        .games
                        .get(&manifest.game_key)
                        .and_then(|g| g.optiscaler.clone())
                        .unwrap_or(OptiScalerGameConfig {
                            enabled: true,
                            ..Default::default()
                        });
                    let mut effective_game = game_opti;
                    effective_game.enabled = true;
                    let resolved = ResolvedOptiScalerConfig::resolve(
                        &cfg_snapshot.optiscaler,
                        &effective_game,
                    );
                    let target_dir = resolved
                        .target_dir
                        .clone()
                        .unwrap_or_else(|| manifest.target_dir.clone());

                    match ensure_resolved_components_cached(
                        &dr,
                        &cfg_snapshot.optiscaler.sources,
                        &resolved,
                    )
                    .and_then(|(cat, _)| {
                        sync_game(
                            &dr,
                            &sr,
                            &cat,
                            &manifest.game_key,
                            &target_dir,
                            &resolved,
                            true,
                        )
                    }) {
                        Ok(SyncOutcome::Synced { .. } | SyncOutcome::UpToDate) => updated += 1,
                        Ok(SyncOutcome::Skipped(reason)) => {
                            failed.push(format!("{gname}: {reason}"));
                        }
                        Err(err) => failed.push(format!("{gname}: {err}")),
                    }
                }
                let _ = tx.send(BulkUpdateMsg::Progress(
                    "Finishing...".to_string(),
                    Some(1.0),
                ));
                let _ = tx.send(BulkUpdateMsg::Done { updated, failed });
            });

            let c2 = c.clone();
            let btn2 = btn.clone();
            glib::timeout_add_local(Duration::from_millis(60), move || {
                loop {
                    match rx.try_recv() {
                        Ok(BulkUpdateMsg::Progress(msg, frac)) => {
                            c2.update_activity(&msg, frac);
                        }
                        Ok(BulkUpdateMsg::Done { updated, failed }) => {
                            btn2.set_sensitive(true);
                            c2.end_activity();
                            if failed.is_empty() {
                                c2.toast(&format!("Updated {updated} OptiScaler installation(s)"));
                            } else {
                                c2.toast(&format!(
                                    "Updated {updated}, {} failed ({})",
                                    failed.len(),
                                    failed[0]
                                ));
                            }
                            sidebar::rebuild_games_list(&c2);
                            c2.rebuild_current_view();
                            return glib::ControlFlow::Break;
                        }
                        Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            btn2.set_sensitive(true);
                            c2.end_activity();
                            return glib::ControlFlow::Break;
                        }
                    }
                }
            });
        });
    }
    update_all_row.add_suffix(&update_all_btn);
    cache_group.add(&update_all_row);

    // Import Local Custom Build / FSR4 DLL row
    let import_row = adw::ActionRow::builder()
        .title("Import Local Build or FSR4 DLL")
        .build();
    let import_btns = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    import_btns.set_valign(gtk::Align::Center);
    let import_opti_btn = make_icon_label_button("document-open-symbolic", "Import OptiScaler…");
    let import_fsr4_btn = make_icon_label_button("document-open-symbolic", "Import FSR4 DLL…");
    import_btns.append(&import_opti_btn);
    import_btns.append(&import_fsr4_btn);
    import_row.add_suffix(&import_btns);

    {
        let c = ctrl.clone();
        import_opti_btn.connect_clicked(move |_| show_import_local_dialog(&c, false));
    }
    {
        let c = ctrl.clone();
        import_fsr4_btn.connect_clicked(move |_| show_import_local_dialog(&c, true));
    }
    cache_group.add(&import_row);

    // Global behavior switches
    let sync_row = adw::SwitchRow::builder()
        .title("Automatically sync enabled games on launch")
        .active(global.sync_on_launch)
        .build();
    {
        let c = ctrl.clone();
        sync_row.connect_active_notify(move |sw| {
            c.state.borrow_mut().config.optiscaler.sync_on_launch = sw.is_active();
            c.mark_dirty();
        });
    }
    cache_group.add(&sync_row);

    let preserve_row = adw::SwitchRow::builder()
        .title("Preserve overrides made in OptiScaler.ini")
        .subtitle("Keep changes made via the in-game overlay when updating or syncing OptiScaler")
        .active(global.preserve_ingame_ini)
        .build();
    {
        let c = ctrl.clone();
        preserve_row.connect_active_notify(move |sw| {
            c.state.borrow_mut().config.optiscaler.preserve_ingame_ini = sw.is_active();
            c.mark_dirty();
        });
    }
    cache_group.add(&preserve_row);

    let winedll_row = adw::SwitchRow::builder()
        .title("Automatically merge WINEDLLOVERRIDES")
        .subtitle(esc(
            "Appends <proxy>=n,b (and nvapi64=n,b when Fakenvapi is active) without overwriting user overrides",
        ))
        .active(global.auto_winedlloverrides)
        .build();
    {
        let c = ctrl.clone();
        winedll_row.connect_active_notify(move |sw| {
            c.state.borrow_mut().config.optiscaler.auto_winedlloverrides = sw.is_active();
            c.mark_dirty();
        });
    }
    cache_group.add(&winedll_row);

    let int8_fb_row = adw::SwitchRow::builder()
        .title("Force legacy FSR4 INT8 fallback keys")
        .subtitle("Enable this only on non-RDNA4 GPUs using legacy INT8 builds")
        .active(global.fsr4_int8_force_fallback)
        .build();
    {
        let c = ctrl.clone();
        int8_fb_row.connect_active_notify(move |sw| {
            c.state
                .borrow_mut()
                .config
                .optiscaler
                .fsr4_int8_force_fallback = sw.is_active();
            c.mark_dirty();
        });
    }
    cache_group.add(&int8_fb_row);

    page.add(&cache_group);

    // ── 2. Global Default Configuration (matching Screenshot 2 & 3) ──────────
    let defaults_group = adw::PreferencesGroup::builder()
        .title("Global Default Configuration")
        .description("Inherited by every game with OptiScaler enabled.")
        .build();

    // OptiScaler Channel (Stable | Beta | Nightly)
    let chan_row = adw::ActionRow::builder()
        .title("OptiScaler Channel")
        .subtitle("Choose Stable, Beta, or Nightly builds")
        .build();
    let chan_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    chan_box.add_css_class("linked");
    chan_box.set_valign(gtk::Align::Center);
    let mut first_chan_btn: Option<gtk::ToggleButton> = None;
    for ch in OptiScalerChannel::ALL {
        let btn = gtk::ToggleButton::builder()
            .label(ch.display_name())
            .active(global.channel == ch)
            .build();
        if let Some(ref group_btn) = first_chan_btn {
            btn.set_group(Some(group_btn));
        } else {
            first_chan_btn = Some(btn.clone());
        }
        let c = ctrl.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                let changed = {
                    let mut st = c.state.borrow_mut();
                    if st.config.optiscaler.channel != ch {
                        st.config.optiscaler.channel = ch;
                        st.config.optiscaler.version = "latest".to_string();
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    c.mark_dirty();
                    let c2 = c.clone();
                    glib::idle_add_local_once(move || c2.rebuild_current_view());
                }
            }
        });
        chan_box.append(&btn);
    }
    chan_row.add_suffix(&chan_box);
    defaults_group.add(&chan_row);

    // OptiScaler Version dropdown
    let (opti_ids, opti_labels) =
        build_optiscaler_version_choices(&data_root, &catalog, global.channel, None);
    let opti_sel = opti_ids
        .iter()
        .position(|id| id.eq_ignore_ascii_case(&global.version))
        .unwrap_or(0);
    let opti_ver_row = build_clean_combo_row(
        "OptiScaler Version",
        Some("Pin a specific release, track Latest, or select None for FSR4 swap-only"),
        &opti_labels,
        opti_sel as u32,
    );
    {
        let c = ctrl.clone();
        let ids = opti_ids.clone();
        opti_ver_row.connect_selected_notify(move |combo| {
            if let Some(val) = ids.get(combo.selected() as usize) {
                let was_none = c
                    .state
                    .borrow()
                    .config
                    .optiscaler
                    .version
                    .eq_ignore_ascii_case("none");
                let is_none = val.eq_ignore_ascii_case("none");
                c.state.borrow_mut().config.optiscaler.version = val.clone();
                c.mark_dirty();
                if was_none != is_none {
                    let c2 = c.clone();
                    glib::idle_add_local_once(move || c2.rebuild_current_view());
                }
            }
        });
    }
    defaults_group.add(&opti_ver_row);

    // FSR4 Variant (INT8 | FP8)
    let fsr_var_row = adw::ActionRow::builder()
        .title("FSR4 DLL Variant (Swap)")
        .subtitle(esc("INT8 or FP8"))
        .build();
    let fsr_var_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    fsr_var_box.add_css_class("linked");
    fsr_var_box.set_valign(gtk::Align::Center);
    let mut first_var_btn: Option<gtk::ToggleButton> = None;
    for var in Fsr4Variant::ALL {
        let btn = gtk::ToggleButton::builder()
            .label(var.display_name())
            .active(global.fsr4_variant == var)
            .build();
        if let Some(ref gbtn) = first_var_btn {
            btn.set_group(Some(gbtn));
        } else {
            first_var_btn = Some(btn.clone());
        }
        let c = ctrl.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                let changed = {
                    let mut st = c.state.borrow_mut();
                    if st.config.optiscaler.fsr4_variant != var {
                        st.config.optiscaler.fsr4_variant = var;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    c.mark_dirty();
                    let c2 = c.clone();
                    glib::idle_add_local_once(move || c2.rebuild_current_view());
                }
            }
        });
        fsr_var_box.append(&btn);
    }
    fsr_var_row.add_suffix(&fsr_var_box);
    defaults_group.add(&fsr_var_row);

    // FSR4 Version dropdown (Screenshot 3!)
    let (fsr_ids, fsr_labels) =
        build_fsr4_version_choices(&data_root, &catalog, global.fsr4_variant, None);
    let fsr_sel = fsr_ids
        .iter()
        .position(|id| id.eq_ignore_ascii_case(&global.fsr4_version))
        .unwrap_or(0);
    let fsr_ver_row = build_clean_combo_row(
        "FSR4 DLL Version",
        Some("Pick None, Latest, or a specific release"),
        &fsr_labels,
        fsr_sel as u32,
    );
    {
        let c = ctrl.clone();
        let ids = fsr_ids.clone();
        fsr_ver_row.connect_selected_notify(move |combo| {
            if let Some(val) = ids.get(combo.selected() as usize) {
                c.state.borrow_mut().config.optiscaler.fsr4_version = val.clone();
                c.mark_dirty();
            }
        });
    }
    defaults_group.add(&fsr_ver_row);

    let global_uses_optiscaler =
        !global.version.trim().is_empty() && !global.version.trim().eq_ignore_ascii_case("none");

    // OptiScaler-only global defaults (hidden when OptiScaler Version is None / FSR4 swap-only)
    if global_uses_optiscaler {
        // Injection Proxy DLL
        let dll_labels: Vec<String> = PROXY_DLL_OPTIONS.iter().map(|s| s.to_string()).collect();
        let dll_sel = PROXY_DLL_OPTIONS
            .iter()
            .position(|d| d.eq_ignore_ascii_case(&global.injection_dll))
            .unwrap_or(0);
        let dll_row = build_clean_combo_row(
            "Injection (Proxy DLL)",
            Some("How OptiScaler.dll is deployed as"),
            &dll_labels,
            dll_sel as u32,
        );
        {
            let c = ctrl.clone();
            dll_row.connect_selected_notify(move |combo| {
                if let Some(dll) = PROXY_DLL_OPTIONS.get(combo.selected() as usize) {
                    c.state.borrow_mut().config.optiscaler.injection_dll = (*dll).to_string();
                    c.mark_dirty();
                }
            });
        }
        defaults_group.add(&dll_row);

        // OptiPatcher
        let (patcher_ids, patcher_labels) = build_component_version_choices(
            &data_root,
            &catalog,
            ComponentKind::OptiPatcher,
            true,
            None,
        );
        let patcher_sel = patcher_ids
            .iter()
            .position(|id| id.eq_ignore_ascii_case(&global.optipatcher))
            .unwrap_or(0);
        let patcher_row = build_clean_combo_row(
            "OptiPatcher",
            Some("Optional ASI plugin"),
            &patcher_labels,
            patcher_sel as u32,
        );
        {
            let c = ctrl.clone();
            let ids = patcher_ids.clone();
            patcher_row.connect_selected_notify(move |combo| {
                if let Some(val) = ids.get(combo.selected() as usize) {
                    c.state.borrow_mut().config.optiscaler.optipatcher = val.clone();
                    c.mark_dirty();
                }
            });
        }
        defaults_group.add(&patcher_row);

        // Fakenvapi
        let fake_labels: Vec<String> = FakenvapiMode::ALL
            .iter()
            .map(|m| m.display_name().to_string())
            .collect();
        let fake_sel = FakenvapiMode::ALL
            .iter()
            .position(|m| *m == global.fakenvapi)
            .unwrap_or(0);
        let fake_row = build_clean_combo_row(
            "Fakenvapi (NVAPI / Reflex)",
            Some("Auto installs nvapi64.dll when XeFG or DLSS-G/Nukem FrameGen is active"),
            &fake_labels,
            fake_sel as u32,
        );
        {
            let c = ctrl.clone();
            fake_row.connect_selected_notify(move |combo| {
                if let Some(mode) = FakenvapiMode::ALL.get(combo.selected() as usize) {
                    c.state.borrow_mut().config.optiscaler.fakenvapi = *mode;
                    c.mark_dirty();
                }
            });
        }
        defaults_group.add(&fake_row);

        // Output Upscaler
        let up_labels: Vec<String> = OutputUpscaler::ALL
            .iter()
            .map(|u| u.display_name().to_string())
            .collect();
        let up_sel = OutputUpscaler::ALL
            .iter()
            .position(|u| *u == global.output_upscaler)
            .unwrap_or(0);
        let up_row = build_clean_combo_row("Output Upscaler", None, &up_labels, up_sel as u32);
        {
            let c = ctrl.clone();
            up_row.connect_selected_notify(move |combo| {
                if let Some(u) = OutputUpscaler::ALL.get(combo.selected() as usize) {
                    c.state.borrow_mut().config.optiscaler.output_upscaler = *u;
                    c.mark_dirty();
                }
            });
        }
        defaults_group.add(&up_row);

        // Upscaling Quality
        let qual_labels: Vec<String> = UpscalingQuality::ALL
            .iter()
            .map(|q| q.display_name().to_string())
            .collect();
        let qual_sel = UpscalingQuality::ALL
            .iter()
            .position(|q| *q == global.upscaling_quality)
            .unwrap_or(0);
        let qual_row =
            build_clean_combo_row("Upscaling Quality", None, &qual_labels, qual_sel as u32);
        {
            let c = ctrl.clone();
            qual_row.connect_selected_notify(move |combo| {
                if let Some(q) = UpscalingQuality::ALL.get(combo.selected() as usize) {
                    let prev = c.state.borrow().config.optiscaler.upscaling_quality;
                    c.state.borrow_mut().config.optiscaler.upscaling_quality = *q;
                    c.mark_dirty();
                    if (prev == UpscalingQuality::Custom) != (*q == UpscalingQuality::Custom) {
                        let c2 = c.clone();
                        glib::idle_add_local_once(move || c2.rebuild_current_view());
                    }
                }
            });
        }
        defaults_group.add(&qual_row);

        if global.upscaling_quality == UpscalingQuality::Custom {
            let ratio_row = adw::EntryRow::builder()
                .title("Custom Upscale Ratio (1.0 – 6.0)")
                .text(global.upscaling_quality_ratio.as_deref().unwrap_or("1.50"))
                .build();
            let c = ctrl.clone();
            ratio_row.connect_changed(move |er| {
                let txt = er.text().trim().to_string();
                c.state
                    .borrow_mut()
                    .config
                    .optiscaler
                    .upscaling_quality_ratio = if txt.is_empty() { None } else { Some(txt) };
                c.mark_dirty();
            });
            defaults_group.add(&ratio_row);
        }

        // Frame Generation button row
        let fg_row = adw::ActionRow::builder().title("Frame Generation").build();
        let fg_pill_cls = if global.frame_gen.is_active() {
            Some("gamerun-pill-accent")
        } else {
            None
        };
        fg_row.add_suffix(&make_pill(&global.frame_gen.summary_label(), fg_pill_cls));
        let fg_btn = gtk::Button::builder()
            .label("Configure…")
            .valign(gtk::Align::Center)
            .build();
        {
            let c = ctrl.clone();
            let cur_fg = global.frame_gen.clone();
            fg_btn.connect_clicked(move |_| {
                let c_save = c.clone();
                show_frame_gen_dialog(
                    &c,
                    cur_fg.clone(),
                    Rc::new(move |new_fg| {
                        c_save.state.borrow_mut().config.optiscaler.frame_gen = new_fg;
                        c_save.mark_dirty();
                        c_save.rebuild_current_view();
                    }),
                );
            });
        }
        fg_row.add_suffix(&fg_btn);
        defaults_group.add(&fg_row);

        // Spoofing
        let spoof_labels: Vec<String> = SpoofingMode::ALL
            .iter()
            .map(|s| s.display_name().to_string())
            .collect();
        let spoof_sel = SpoofingMode::ALL
            .iter()
            .position(|s| *s == global.spoofing)
            .unwrap_or(0);
        let spoof_row = build_clean_combo_row("Spoofing", None, &spoof_labels, spoof_sel as u32);
        {
            let c = ctrl.clone();
            spoof_row.connect_selected_notify(move |combo| {
                if let Some(s) = SpoofingMode::ALL.get(combo.selected() as usize) {
                    c.state.borrow_mut().config.optiscaler.spoofing = *s;
                    c.mark_dirty();
                }
            });
        }
        defaults_group.add(&spoof_row);
    }

    page.add(&defaults_group);

    // ── 3. Shortcut Keys ([Menu]) ────────────────────────────────────────────
    let keys_group = adw::PreferencesGroup::builder()
        .title("Shortcut Keys")
        .build();

    let shortcut_specs: [(&str, &str, &str, &str); 4] = [
        (
            "Open Overlay Menu",
            "ShortcutKey",
            "Insert",
            &global.shortcuts.menu,
        ),
        (
            "FPS Overlay Toggle",
            "FpsShortcutKey",
            "Page Up",
            &global.shortcuts.fps_overlay,
        ),
        (
            "FPS Overlay Mode Cycle",
            "FpsCycleShortcutKey",
            "Page Down",
            &global.shortcuts.fps_cycle,
        ),
        (
            "Frame Generation Toggle",
            "FGShortcutKey",
            "End",
            &global.shortcuts.fg_toggle,
        ),
    ];

    for (idx, (title, _ini_key, def_name, cur_val)) in shortcut_specs.iter().enumerate() {
        let row = adw::ActionRow::builder().title(*title).build();
        let is_custom = !cur_val.trim().is_empty() && !cur_val.eq_ignore_ascii_case("auto");
        row.add_suffix(&make_pill(
            &format_vk_label(cur_val, def_name),
            if is_custom {
                Some("gamerun-pill-accent")
            } else {
                None
            },
        ));
        let btn = gtk::Button::builder()
            .label("Change…")
            .valign(gtk::Align::Center)
            .build();
        let c = ctrl.clone();
        let t = (*title).to_string();
        let dn = (*def_name).to_string();
        let cv = (*cur_val).to_string();
        btn.connect_clicked(move |_| {
            let c_save = c.clone();
            show_shortcut_key_dialog(
                &c,
                &t,
                &dn,
                &cv,
                Rc::new(move |new_code| {
                    {
                        let mut st = c_save.state.borrow_mut();
                        let s = &mut st.config.optiscaler.shortcuts;
                        match idx {
                            0 => s.menu = new_code,
                            1 => s.fps_overlay = new_code,
                            2 => s.fps_cycle = new_code,
                            _ => s.fg_toggle = new_code,
                        }
                    }
                    c_save.mark_dirty();
                    c_save.rebuild_current_view();
                }),
            );
        });
        row.add_suffix(&btn);
        keys_group.add(&row);
    }

    page.add(&keys_group);

    // ── 4. Upstream GitHub Sources (Advanced) ────────────────────────────────
    let sources_group = adw::PreferencesGroup::builder()
        .title("Upstream Repositories")
        .description("Leave empty to use built-in defaults (format: owner/repo).")
        .build();
    let sources_exp = adw::ExpanderRow::builder()
        .title("Customize GitHub Release Sources")
        .subtitle("Override any mirror or upstream repo URL without rebuilding")
        .build();

    let source_fields: [(&str, &str, Option<String>, usize); 11] = [
        (
            "Stable Repo",
            DEFAULT_SOURCE_STABLE,
            global.sources.stable.clone(),
            0,
        ),
        (
            "Beta Repo",
            DEFAULT_SOURCE_BETA,
            global.sources.beta.clone(),
            1,
        ),
        (
            "Nightly Repo",
            DEFAULT_SOURCE_NIGHTLY,
            global.sources.nightly.clone(),
            2,
        ),
        (
            "FSR4 INT8 Repo",
            DEFAULT_SOURCE_FSR4_INT8,
            global.sources.fsr4_int8.clone(),
            3,
        ),
        (
            "FSR4 FP8 Repo",
            DEFAULT_SOURCE_FSR4_FP8,
            global.sources.fsr4_fp8.clone(),
            4,
        ),
        (
            "Fakenvapi Repo",
            DEFAULT_SOURCE_FAKENVAPI,
            global.sources.fakenvapi.clone(),
            5,
        ),
        (
            "OptiPatcher Repo",
            DEFAULT_SOURCE_OPTIPATCHER,
            global.sources.optipatcher.clone(),
            6,
        ),
        (
            "Nukem FG Repo",
            DEFAULT_SOURCE_NUKEM_FG,
            global.sources.nukem_fg.clone(),
            7,
        ),
        (
            "Streamline Repo",
            DEFAULT_SOURCE_STREAMLINE,
            global.sources.streamline.clone(),
            8,
        ),
        (
            "XeFGUnlock Repo",
            DEFAULT_SOURCE_XEFG_UNLOCK,
            global.sources.xefg_unlock.clone(),
            9,
        ),
        (
            "DLSS Enabler Repo",
            DEFAULT_SOURCE_DLSS_ENABLER,
            global.sources.dlss_enabler.clone(),
            10,
        ),
    ];

    for (label, default_repo, current, slot_idx) in source_fields {
        let entry = adw::EntryRow::builder()
            .title(format!("{label} (default: {default_repo})"))
            .text(current.as_deref().unwrap_or(""))
            .build();
        let c = ctrl.clone();
        entry.connect_changed(move |er| {
            let val = er.text().trim().to_string();
            let opt = if val.is_empty() { None } else { Some(val) };
            let mut st = c.state.borrow_mut();
            let s = &mut st.config.optiscaler.sources;
            match slot_idx {
                0 => s.stable = opt,
                1 => s.beta = opt,
                2 => s.nightly = opt,
                3 => s.fsr4_int8 = opt,
                4 => s.fsr4_fp8 = opt,
                5 => s.fakenvapi = opt,
                6 => s.optipatcher = opt,
                7 => s.nukem_fg = opt,
                8 => s.streamline = opt,
                9 => s.xefg_unlock = opt,
                _ => s.dlss_enabler = opt,
            }
            drop(st);
            c.mark_dirty();
        });
        sources_exp.add_row(&entry);
    }

    sources_group.add(&sources_exp);
    page.add(&sources_group);

    page.upcast()
}

/// Builds the per-game **OptiScaler** section embedded in `views/game.rs`.
pub fn build_game_section(
    ctrl: &Rc<AppController>,
    game_key: &str,
    display_name: &str,
    launcher: LauncherKind,
    install_dir: Option<&Path>,
) -> gtk::Widget {
    let data_root = optiscaler_data_root();
    let state_root = optiscaler_state_root();
    let catalog = OptiScalerCatalog::load(&data_root);

    let (global, game_opti) = {
        let st = ctrl.state.borrow();
        let g = st.config.optiscaler.clone();
        let go = st
            .config
            .games
            .get(game_key)
            .and_then(|gc| gc.optiscaler.clone())
            .unwrap_or_default();
        (g, go)
    };
    let resolved = ResolvedOptiScalerConfig::resolve(&global, &game_opti);
    let manifest = load_manifest(&state_root, game_key);

    let detected_target_dir: Option<PathBuf> = resolved
        .target_dir
        .clone()
        .or_else(|| install_dir.and_then(|dir| detect_exe_dir(dir, display_name)));

    let container = gtk::Box::new(gtk::Orientation::Vertical, 10);

    // 1. Header + Primary Action Bar first (OptiScaler [Installed] + Apply/Install + Uninstall)
    let top_group = adw::PreferencesGroup::builder()
        .title("OptiScaler")
        .description("Install OptiScaler into this game to automatically.")
        .build();

    let action_bar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    action_bar.add_css_class("gamerun-opti-action-bar");

    let status_col = gtk::Box::new(gtk::Orientation::Vertical, 3);
    status_col.set_hexpand(true);
    status_col.set_valign(gtk::Align::Center);

    let status_top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let (status_title, status_detail) = if let Some(ref m) = manifest {
        ("OptiScaler".to_string(), format_manifest_details(m))
    } else {
        (
            "Not Installed".to_string(),
            format!(
                "Will use: {} · {} · {}",
                resolved.channel.display_name(),
                resolved.version,
                resolved.injection_dll
            ),
        )
    };
    let status_title_lbl = gtk::Label::builder()
        .label(&status_title)
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    status_top.append(&status_title_lbl);
    if manifest.is_some() {
        status_top.append(&make_pill("Installed", Some("gamerun-pill-success")));
    }
    let status_detail_lbl = gtk::Label::builder()
        .label(&status_detail)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .tooltip_text(&status_detail)
        .css_classes(["caption", "dim-label"])
        .build();
    status_col.append(&status_top);
    status_col.append(&status_detail_lbl);
    action_bar.append(&status_col);

    let act_btns = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    act_btns.set_valign(gtk::Align::Center);

    let apply_label = if manifest.is_some() {
        "Apply / Update"
    } else {
        "Install OptiScaler"
    };
    let apply_btn = make_icon_label_button("emblem-ok-symbolic", apply_label);
    apply_btn.add_css_class("suggested-action");
    apply_btn.set_sensitive(detected_target_dir.is_some());
    {
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.to_string();
        let tdir = detected_target_dir.clone();
        let mut res_cfg = resolved.clone();
        res_cfg.enabled = true;
        let sources = global.sources.clone();
        let btn = apply_btn.clone();
        apply_btn.connect_clicked(move |_| {
            let Some(target) = tdir.clone() else {
                c.toast("Select a target executable directory first");
                return;
            };
            let dr = optiscaler_data_root();
            let sr = optiscaler_state_root();
            let gk = gkey.clone();
            let dn = dname.clone();
            let cfg = res_cfg.clone();
            let srcs = sources.clone();
            btn.set_sensitive(false);
            c.begin_activity(&format!("Installing / syncing OptiScaler for {dn}..."));
            run_background(
                move || {
                    let (cat, mut dl_warnings) =
                        ensure_resolved_components_cached(&dr, &srcs, &cfg)?;
                    let outcome = sync_game(&dr, &sr, &cat, &gk, &target, &cfg, true)?;
                    Ok::<(SyncOutcome, Vec<String>), gamerun_core::GamerunError>((
                        outcome,
                        std::mem::take(&mut dl_warnings),
                    ))
                },
                {
                    let c = c.clone();
                    let btn = btn.clone();
                    let gk = gkey.clone();
                    let dn = dname.clone();
                    move |res| {
                        btn.set_sensitive(true);
                        c.end_activity();
                        match res {
                            Ok((
                                SyncOutcome::Synced {
                                    files_written,
                                    mut warnings,
                                    ..
                                },
                                dl_w,
                            )) => {
                                mutate_game_opti(&c, &gk, &dn, launcher, |o| o.enabled = true);
                                warnings.extend(dl_w);
                                if warnings.is_empty() {
                                    c.toast(&format!(
                                        "OptiScaler installed ({files_written} files synced)"
                                    ));
                                } else {
                                    c.toast(&format!(
                                        "Installed ({files_written} files) — warning: {}",
                                        warnings[0]
                                    ));
                                }
                                sidebar::rebuild_games_list(&c);
                                c.rebuild_current_view();
                            }
                            Ok((SyncOutcome::UpToDate, _)) => {
                                mutate_game_opti(&c, &gk, &dn, launcher, |o| o.enabled = true);
                                c.toast("OptiScaler is up to date");
                                sidebar::rebuild_games_list(&c);
                                c.rebuild_current_view();
                            }
                            Ok((SyncOutcome::Skipped(msg), _)) => c.toast(&msg),
                            Err(err) => c.toast(&format!("OptiScaler install failed: {err}")),
                        }
                    }
                },
            );
        });
    }
    act_btns.append(&apply_btn);

    if manifest.is_some() {
        let uninstall_btn = make_icon_label_button("user-trash-symbolic", "Uninstall");
        uninstall_btn.add_css_class("destructive-action");
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.to_string();
        uninstall_btn.connect_clicked(move |_| {
            let sr = optiscaler_state_root();
            match uninstall_game(&sr, &gkey) {
                Ok(out) => {
                    mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.enabled = false);
                    c.toast(&format!(
                        "Uninstalled OptiScaler ({} removed, {} backups restored)",
                        out.removed_files, out.restored_backups
                    ));
                    sidebar::rebuild_games_list(&c);
                    c.rebuild_current_view();
                }
                Err(err) => c.toast(&format!("Uninstall failed: {err}")),
            }
        });
        act_btns.append(&uninstall_btn);
    }

    action_bar.append(&act_btns);
    top_group.add(&action_bar);
    container.append(&top_group);

    // 2. Settings card below (Anti-cheat warning, Target Exe Directory, OptiScaler.ini, Per-Game Overrides)
    let group = adw::PreferencesGroup::new();

    // Anti-cheat warning row if detected
    if let Some(dir) = install_dir {
        let ac = detect_anticheat(dir);
        if ac.detected {
            let ac_row = adw::ActionRow::builder()
                .title("Anti-Cheat Detected, use with caution")
                .subtitle(esc(&format!(
                    "Found: {}. DLL injection or FrameGen may trigger kicks or bans in online games.",
                    ac.indicators.join(", ")
                )))
                .build();
            ac_row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
            ac_row.add_suffix(&make_pill("Anti-Cheat", Some("gamerun-pill-warning")));
            group.add(&ac_row);
        }
    }

    // Target Executable Folder row
    let target_sub = match (&game_opti.target_dir, &detected_target_dir) {
        (Some(custom), _) => format!("Custom: {custom}"),
        (None, Some(auto)) => format!("Auto-detected: {}", auto.display()),
        (None, None) => "Could not auto-detect game executable folder, click Browse…".to_string(),
    };
    let dir_row = adw::ActionRow::builder()
        .title("Target Executable Directory")
        .subtitle(esc(&target_sub))
        .build();
    let dir_btns = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    dir_btns.set_valign(gtk::Align::Center);
    let browse_btn = make_icon_label_button("folder-open-symbolic", "Browse…");
    dir_btns.append(&browse_btn);
    if game_opti.target_dir.is_some() {
        let reset_dir_btn = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text("Reset to auto-detected directory")
            .css_classes(["flat"])
            .build();
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.to_string();
        reset_dir_btn.connect_clicked(move |_| {
            mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.target_dir = None);
            c.rebuild_current_view();
        });
        dir_btns.append(&reset_dir_btn);
    }
    {
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.to_string();
        let initial_dir = detected_target_dir
            .clone()
            .or_else(|| install_dir.map(Path::to_path_buf));
        browse_btn.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::builder()
                .title("Select Game Executable Directory")
                .build();
            if let Some(ref init) = initial_dir
                && init.is_dir()
            {
                dialog.set_initial_folder(Some(&gio::File::for_path(init)));
            }
            let c2 = c.clone();
            let gk = gkey.clone();
            let dn = dname.clone();
            dialog.select_folder(Some(&c.window), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    let p_str = path.to_string_lossy().into_owned();
                    mutate_game_opti(&c2, &gk, &dn, launcher, |o| o.target_dir = Some(p_str));
                    c2.rebuild_current_view();
                }
            });
        });
    }
    dir_row.add_suffix(&dir_btns);
    group.add(&dir_row);

    // Edit OptiScaler.ini row (shown when OptiScaler.ini exists in the game folder)
    if let Some(ref tdir) = detected_target_dir {
        let ini_path = resolve_optiscaler_ini_path(tdir);
        if ini_path.is_file() {
            let ini_row = adw::ActionRow::builder()
                .title("OptiScaler.ini")
                .subtitle(esc(&ini_path.display().to_string()))
                .build();
            let open_ini_btn = make_icon_label_button("document-edit-symbolic", "Edit…");
            open_ini_btn.set_valign(gtk::Align::Center);
            let c = ctrl.clone();
            open_ini_btn.connect_clicked(move |_| {
                c.open_path_externally(&ini_path, "OptiScaler.ini");
            });
            ini_row.add_suffix(&open_ini_btn);
            group.add(&ini_row);
        }
    }

    // ── Per-Game Overrides Expander ──────────────────────────────────────────
    let ov_exp = adw::ExpanderRow::builder()
        .title("Per-Game OptiScaler Overrides")
        .subtitle(esc(&format!(
            "{} · {} · FSR4: {} · FG: {}",
            resolved.channel.display_name(),
            resolved.version,
            if resolved.uses_fsr4_swap() {
                format_fsr4_display_label(&resolved.fsr4_version)
            } else {
                "None".to_string()
            },
            resolved.frame_gen.summary_label()
        )))
        .expanded(false)
        .build();

    // Channel override
    let chan_labels = vec![
        format!("Use Global ({})", global.channel.display_name()),
        "Stable".to_string(),
        "Beta".to_string(),
        "Nightly".to_string(),
    ];
    let chan_sel = match game_opti.channel {
        None => 0,
        Some(OptiScalerChannel::Stable) => 1,
        Some(OptiScalerChannel::Beta) => 2,
        Some(OptiScalerChannel::Nightly) => 3,
    };
    let g_chan_row = build_clean_combo_row("OptiScaler Channel", None, &chan_labels, chan_sel);
    {
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.to_string();
        g_chan_row.connect_selected_notify(move |combo| {
            let ch = match combo.selected() {
                1 => Some(OptiScalerChannel::Stable),
                2 => Some(OptiScalerChannel::Beta),
                3 => Some(OptiScalerChannel::Nightly),
                _ => None,
            };
            mutate_game_opti(&c, &gkey, &dname, launcher, |o| {
                o.channel = ch;
                if ch.is_some() {
                    o.version = Some("latest".to_string());
                } else {
                    o.version = None;
                }
            });
            let c2 = c.clone();
            glib::idle_add_local_once(move || c2.rebuild_current_view());
        });
    }
    ov_exp.add_row(&g_chan_row);

    // OptiScaler Version override
    let (g_opti_ids, g_opti_labels) = build_optiscaler_version_choices(
        &data_root,
        &catalog,
        resolved.channel,
        Some(&global.version),
    );
    let g_opti_sel = match &game_opti.version {
        None => 0,
        Some(v) => g_opti_ids
            .iter()
            .position(|id| id.eq_ignore_ascii_case(v))
            .unwrap_or(0),
    };
    let g_opti_ver_row = build_clean_combo_row(
        "OptiScaler Version",
        Some("Set to None for FSR4 DLL Swap-Only mode"),
        &g_opti_labels,
        g_opti_sel as u32,
    );
    {
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.to_string();
        let ids = g_opti_ids.clone();
        let global_uses = !global.version.trim().is_empty()
            && !global.version.trim().eq_ignore_ascii_case("none");
        let prev_uses = resolved.uses_optiscaler();
        g_opti_ver_row.connect_selected_notify(move |combo| {
            let idx = combo.selected() as usize;
            let val = if idx == 0 {
                None
            } else {
                ids.get(idx).cloned()
            };
            let next_uses = match val.as_deref() {
                None => global_uses,
                Some(v) => !v.trim().is_empty() && !v.trim().eq_ignore_ascii_case("none"),
            };
            mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.version = val);
            if next_uses != prev_uses {
                let c2 = c.clone();
                glib::idle_add_local_once(move || c2.rebuild_current_view());
            }
        });
    }
    ov_exp.add_row(&g_opti_ver_row);

    // FSR4 Variant override
    let fsr_var_labels = vec![
        format!("Use Global ({})", global.fsr4_variant.display_name()),
        "INT8".to_string(),
        "FP8".to_string(),
    ];
    let fsr_var_sel = match game_opti.fsr4_variant {
        None => 0,
        Some(Fsr4Variant::Int8) => 1,
        Some(Fsr4Variant::Fp8) => 2,
    };
    let g_fsr_var_row =
        build_clean_combo_row("FSR4 DLL Variant", None, &fsr_var_labels, fsr_var_sel);
    {
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.to_string();
        g_fsr_var_row.connect_selected_notify(move |combo| {
            let v = match combo.selected() {
                1 => Some(Fsr4Variant::Int8),
                2 => Some(Fsr4Variant::Fp8),
                _ => None,
            };
            mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.fsr4_variant = v);
            let c2 = c.clone();
            glib::idle_add_local_once(move || c2.rebuild_current_view());
        });
    }
    ov_exp.add_row(&g_fsr_var_row);

    // FSR4 Version override
    let (g_fsr_ids, g_fsr_labels) = build_fsr4_version_choices(
        &data_root,
        &catalog,
        resolved.fsr4_variant,
        Some(&global.fsr4_version),
    );
    let g_fsr_sel = match &game_opti.fsr4_version {
        None => 0,
        Some(v) => g_fsr_ids
            .iter()
            .position(|id| id.eq_ignore_ascii_case(v))
            .unwrap_or(0),
    };
    let g_fsr_ver_row = build_clean_combo_row(
        "FSR4 DLL Version (Swap)",
        None,
        &g_fsr_labels,
        g_fsr_sel as u32,
    );
    {
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.to_string();
        let ids = g_fsr_ids.clone();
        g_fsr_ver_row.connect_selected_notify(move |combo| {
            let idx = combo.selected() as usize;
            let val = if idx == 0 {
                None
            } else {
                ids.get(idx).cloned()
            };
            mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.fsr4_version = val);
        });
    }
    ov_exp.add_row(&g_fsr_ver_row);

    // OptiScaler-only per-game overrides (hidden in FSR4 swap-only mode)
    if resolved.uses_optiscaler() {
        // Injection DLL override
        let mut g_dll_labels = vec![format!("Use Global ({})", global.injection_dll)];
        g_dll_labels.extend(PROXY_DLL_OPTIONS.iter().map(|s| s.to_string()));
        let g_dll_sel = match &game_opti.injection_dll {
            None => 0,
            Some(d) => PROXY_DLL_OPTIONS
                .iter()
                .position(|p| p.eq_ignore_ascii_case(d))
                .map(|i| i + 1)
                .unwrap_or(0),
        };
        let g_dll_row = build_clean_combo_row(
            "Injection (Proxy DLL)",
            None,
            &g_dll_labels,
            g_dll_sel as u32,
        );
        {
            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.to_string();
            g_dll_row.connect_selected_notify(move |combo| {
                let idx = combo.selected() as usize;
                let val = if idx == 0 {
                    None
                } else {
                    PROXY_DLL_OPTIONS.get(idx - 1).map(|s| (*s).to_string())
                };
                mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.injection_dll = val);
            });
        }
        ov_exp.add_row(&g_dll_row);

        // OptiPatcher override
        let (g_patch_ids, g_patch_labels) = build_component_version_choices(
            &data_root,
            &catalog,
            ComponentKind::OptiPatcher,
            true,
            Some(&global.optipatcher),
        );
        let g_patch_sel = match &game_opti.optipatcher {
            None => 0,
            Some(v) => g_patch_ids
                .iter()
                .position(|id| id.eq_ignore_ascii_case(v))
                .unwrap_or(0),
        };
        let g_patch_row =
            build_clean_combo_row("OptiPatcher", None, &g_patch_labels, g_patch_sel as u32);
        {
            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.to_string();
            let ids = g_patch_ids.clone();
            g_patch_row.connect_selected_notify(move |combo| {
                let idx = combo.selected() as usize;
                let val = if idx == 0 {
                    None
                } else {
                    ids.get(idx).cloned()
                };
                mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.optipatcher = val);
            });
        }
        ov_exp.add_row(&g_patch_row);

        // Output Upscaler override
        let mut g_up_labels = vec![format!(
            "Use Global ({})",
            global.output_upscaler.display_name()
        )];
        g_up_labels.extend(
            OutputUpscaler::ALL
                .iter()
                .map(|u| u.display_name().to_string()),
        );
        let g_up_sel = match game_opti.output_upscaler {
            None => 0,
            Some(u) => OutputUpscaler::ALL
                .iter()
                .position(|x| *x == u)
                .map(|i| i + 1)
                .unwrap_or(0),
        };
        let g_up_row =
            build_clean_combo_row("Output Upscaler", None, &g_up_labels, g_up_sel as u32);
        {
            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.to_string();
            g_up_row.connect_selected_notify(move |combo| {
                let idx = combo.selected() as usize;
                let val = if idx == 0 {
                    None
                } else {
                    OutputUpscaler::ALL.get(idx - 1).copied()
                };
                mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.output_upscaler = val);
            });
        }
        ov_exp.add_row(&g_up_row);

        // Upscaling Quality override
        let mut g_q_labels = vec![format!(
            "Use Global ({})",
            global.upscaling_quality.display_name()
        )];
        g_q_labels.extend(
            UpscalingQuality::ALL
                .iter()
                .map(|q| q.display_name().to_string()),
        );
        let g_q_sel = match game_opti.upscaling_quality {
            None => 0,
            Some(q) => UpscalingQuality::ALL
                .iter()
                .position(|x| *x == q)
                .map(|i| i + 1)
                .unwrap_or(0),
        };
        let g_q_row = build_clean_combo_row("Upscaling Quality", None, &g_q_labels, g_q_sel as u32);
        {
            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.to_string();
            g_q_row.connect_selected_notify(move |combo| {
                let idx = combo.selected() as usize;
                let val = if idx == 0 {
                    None
                } else {
                    UpscalingQuality::ALL.get(idx - 1).copied()
                };
                mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.upscaling_quality = val);
            });
        }
        ov_exp.add_row(&g_q_row);

        // Frame Generation override row
        let fg_is_overridden = game_opti
            .frame_gen
            .as_ref()
            .is_some_and(|fg| !fg.is_empty());
        let g_fg_row = adw::ActionRow::builder()
            .title("Frame Generation")
            .subtitle(if fg_is_overridden {
                "Per-game override active"
            } else {
                "Inheriting global Frame Generation settings"
            })
            .build();
        g_fg_row.add_suffix(&make_pill(
            &resolved.frame_gen.summary_label(),
            if fg_is_overridden {
                Some("gamerun-pill-accent")
            } else {
                None
            },
        ));
        let g_fg_btn = gtk::Button::builder()
            .label("Configure…")
            .valign(gtk::Align::Center)
            .build();
        {
            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.to_string();
            let cur_fg = resolved.frame_gen.clone();
            g_fg_btn.connect_clicked(move |_| {
                let c_save = c.clone();
                let gk = gkey.clone();
                let dn = dname.clone();
                show_frame_gen_dialog(
                    &c,
                    cur_fg.clone(),
                    Rc::new(move |new_fg| {
                        mutate_game_opti(&c_save, &gk, &dn, launcher, |o| {
                            o.frame_gen = Some(FrameGenOverride {
                                output: Some(new_fg.output),
                                multiplier: Some(new_fg.multiplier),
                                route: Some(new_fg.route),
                                ..Default::default()
                            });
                        });
                        c_save.rebuild_current_view();
                    }),
                );
            });
        }
        g_fg_row.add_suffix(&g_fg_btn);
        if fg_is_overridden {
            let reset_fg = gtk::Button::builder()
                .icon_name("edit-undo-symbolic")
                .tooltip_text("Reset Frame Generation to global default")
                .css_classes(["flat"])
                .valign(gtk::Align::Center)
                .build();
            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.to_string();
            reset_fg.connect_clicked(move |_| {
                mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.frame_gen = None);
                c.rebuild_current_view();
            });
            g_fg_row.add_suffix(&reset_fg);
        }
        ov_exp.add_row(&g_fg_row);

        // Spoofing override
        let mut g_sp_labels = vec![format!("Use Global ({})", global.spoofing.display_name())];
        g_sp_labels.extend(
            SpoofingMode::ALL
                .iter()
                .map(|s| s.display_name().to_string()),
        );
        let g_sp_sel = match game_opti.spoofing {
            None => 0,
            Some(s) => SpoofingMode::ALL
                .iter()
                .position(|x| *x == s)
                .map(|i| i + 1)
                .unwrap_or(0),
        };
        let g_sp_row = build_clean_combo_row("Spoofing", None, &g_sp_labels, g_sp_sel as u32);
        {
            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.to_string();
            g_sp_row.connect_selected_notify(move |combo| {
                let idx = combo.selected() as usize;
                let val = if idx == 0 {
                    None
                } else {
                    SpoofingMode::ALL.get(idx - 1).copied()
                };
                mutate_game_opti(&c, &gkey, &dname, launcher, |o| o.spoofing = val);
            });
        }
        ov_exp.add_row(&g_sp_row);

        // Per-game Menu Shortcut override (most commonly customized per game)
        let menu_ov = game_opti.shortcuts.as_ref().and_then(|s| s.menu.as_deref());
        let g_key_row = adw::ActionRow::builder()
            .title("Menu Shortcut Key")
            .subtitle(if menu_ov.is_some() {
                "Per-game override ([Menu] ShortcutKey)"
            } else {
                "Inheriting global menu shortcut"
            })
            .build();
        g_key_row.add_suffix(&make_pill(
            &format_vk_label(&resolved.shortcuts.menu, "Insert"),
            if menu_ov.is_some() {
                Some("gamerun-pill-accent")
            } else {
                None
            },
        ));
        let g_key_btn = gtk::Button::builder()
            .label("Change…")
            .valign(gtk::Align::Center)
            .build();
        {
            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.to_string();
            let cur = resolved.shortcuts.menu.clone();
            g_key_btn.connect_clicked(move |_| {
                let c_save = c.clone();
                let gk = gkey.clone();
                let dn = dname.clone();
                show_shortcut_key_dialog(
                    &c,
                    "Menu Shortcut Key (Per-Game)",
                    "Insert",
                    &cur,
                    Rc::new(move |new_code| {
                        mutate_game_opti(&c_save, &gk, &dn, launcher, |o| {
                            let sc = o
                                .shortcuts
                                .get_or_insert_with(ShortcutKeysOverride::default);
                            sc.menu = Some(new_code);
                        });
                        c_save.rebuild_current_view();
                    }),
                );
            });
        }
        g_key_row.add_suffix(&g_key_btn);
        if menu_ov.is_some() {
            let reset_k = gtk::Button::builder()
                .icon_name("edit-undo-symbolic")
                .tooltip_text("Reset shortcut to global default")
                .css_classes(["flat"])
                .valign(gtk::Align::Center)
                .build();
            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.to_string();
            reset_k.connect_clicked(move |_| {
                mutate_game_opti(&c, &gkey, &dname, launcher, |o| {
                    if let Some(sc) = o.shortcuts.as_mut() {
                        sc.menu = None;
                        if sc.is_empty() {
                            o.shortcuts = None;
                        }
                    }
                });
                c.rebuild_current_view();
            });
            g_key_row.add_suffix(&reset_k);
        }
        ov_exp.add_row(&g_key_row);
    }

    group.add(&ov_exp);
    container.append(&group);
    container.upcast()
}

/// Modal Frame Generation editor dialog: FG Output, FG Input, and FG Multiplier.
pub fn show_frame_gen_dialog(
    ctrl: &Rc<AppController>,
    initial: FrameGenConfig,
    on_save: Rc<dyn Fn(FrameGenConfig)>,
) {
    let dialog = adw::Dialog::builder()
        .title("Frame Generation")
        .content_width(440)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel_btn = gtk::Button::with_label("Cancel");
    let save_btn = gtk::Button::builder()
        .label("Save")
        .css_classes(["suggested-action"])
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&save_btn);
    toolbar.add_top_bar(&header);

    let state = Rc::new(RefCell::new(initial.clone()));
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();

    let out_labels: Vec<String> = FrameGenOutput::ALL
        .iter()
        .map(|o| o.display_name().to_string())
        .collect();
    let out_sel = FrameGenOutput::ALL
        .iter()
        .position(|o| *o == initial.output)
        .unwrap_or(0);
    let out_row = build_clean_combo_row("FG Output", None, &out_labels, out_sel as u32);
    group.add(&out_row);

    let fg_active_init = initial.output != FrameGenOutput::Disabled;

    let route_labels: Vec<String> = FrameGenRoute::ALL
        .iter()
        .map(|r| r.display_name().to_string())
        .collect();
    let route_sel = FrameGenRoute::ALL
        .iter()
        .position(|r| *r == initial.route)
        .unwrap_or(0);
    let route_row = build_clean_combo_row("FG Input", None, &route_labels, route_sel as u32);
    route_row.set_visible(fg_active_init);
    group.add(&route_row);

    let mult_labels: Vec<String> = FrameGenMultiplier::ALL
        .iter()
        .map(|m| m.display_name().to_string())
        .collect();
    let mult_sel = FrameGenMultiplier::ALL
        .iter()
        .position(|m| *m == initial.multiplier)
        .unwrap_or(0);
    let mult_row = build_clean_combo_row("FG Multiplier", None, &mult_labels, mult_sel as u32);
    mult_row.set_visible(fg_active_init);
    group.add(&mult_row);

    page.add(&group);
    toolbar.set_content(Some(&page));
    dialog.set_child(Some(&toolbar));

    {
        let st = state.clone();
        let rr = route_row.clone();
        let mr = mult_row.clone();
        out_row.connect_selected_notify(move |combo| {
            if let Some(o) = FrameGenOutput::ALL.get(combo.selected() as usize) {
                st.borrow_mut().output = *o;
                let active = *o != FrameGenOutput::Disabled;
                rr.set_visible(active);
                mr.set_visible(active);
            }
        });
    }
    {
        let st = state.clone();
        route_row.connect_selected_notify(move |combo| {
            if let Some(r) = FrameGenRoute::ALL.get(combo.selected() as usize) {
                let mut fg = st.borrow_mut();
                fg.route = *r;
                fg.advanced_routes = r.is_advanced();
            }
        });
    }
    {
        let st = state.clone();
        mult_row.connect_selected_notify(move |combo| {
            if let Some(m) = FrameGenMultiplier::ALL.get(combo.selected() as usize) {
                st.borrow_mut().multiplier = *m;
            }
        });
    }

    {
        let d = dialog.clone();
        cancel_btn.connect_clicked(move |_| {
            d.close();
        });
    }
    {
        let d = dialog.clone();
        let st = state.clone();
        save_btn.connect_clicked(move |_| {
            let fg = st.borrow().clone();
            on_save(fg);
            d.close();
        });
    }

    dialog.present(Some(&ctrl.window));
}

/// Interactive Shortcut Key dialog supporting live keyboard capture, preset picker, or manual VK hex.
pub fn show_shortcut_key_dialog(
    ctrl: &Rc<AppController>,
    title: &str,
    auto_default_name: &str,
    current: &str,
    on_save: Rc<dyn Fn(String)>,
) {
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(420)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel_btn = gtk::Button::with_label("Cancel");
    let save_btn = gtk::Button::builder()
        .label("Save")
        .css_classes(["suggested-action"])
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&save_btn);
    toolbar.add_top_bar(&header);

    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .description(
            "Click Capture Key and press any key, or choose from common Virtual-Key presets.",
        )
        .build();

    let current_code = Rc::new(RefCell::new(if current.trim().is_empty() {
        "auto".to_string()
    } else {
        current.trim().to_string()
    }));
    let capturing = Rc::new(Cell::new(false));

    let capture_row = adw::ActionRow::builder()
        .title("Current Key")
        .subtitle(esc(&format_vk_label(
            &current_code.borrow(),
            auto_default_name,
        )))
        .build();
    let capture_btn = gtk::ToggleButton::builder()
        .label("Capture Key…")
        .valign(gtk::Align::Center)
        .build();
    capture_row.add_suffix(&capture_btn);
    group.add(&capture_row);

    let preset_labels: Vec<String> = VK_PRESET_KEYS
        .iter()
        .map(|(code, name)| {
            if *code == "auto" {
                format!("Default ({auto_default_name})")
            } else if *code == "-1" {
                "Disabled (-1)".to_string()
            } else {
                format!("{name} ({code})")
            }
        })
        .collect();
    let preset_sel = VK_PRESET_KEYS
        .iter()
        .position(|(code, _)| code.eq_ignore_ascii_case(&current_code.borrow()))
        .unwrap_or(0);
    let preset_row = build_clean_combo_row("Preset Key", None, &preset_labels, preset_sel as u32);
    group.add(&preset_row);

    let hex_row = adw::EntryRow::builder()
        .title("Raw INI Value (auto, -1, or 0x..)")
        .text(current_code.borrow().as_str())
        .build();
    group.add(&hex_row);

    page.add(&group);
    toolbar.set_content(Some(&page));
    dialog.set_child(Some(&toolbar));

    let suppress = Rc::new(Cell::new(false));

    {
        let cap = capturing.clone();
        let cr = capture_row.clone();
        capture_btn.connect_toggled(move |b| {
            let active = b.is_active();
            cap.set(active);
            if active {
                b.set_label("Press a key… (Esc cancels)");
                cr.set_subtitle("Waiting for key press...");
            } else {
                b.set_label("Capture Key…");
            }
        });
    }

    // Attach EventControllerKey to the dialog so pressing a key while capturing records its VK hex.
    let key_ctrl = gtk::EventControllerKey::new();
    {
        let cap = capturing.clone();
        let cur = current_code.clone();
        let sup = suppress.clone();
        let cr = capture_row.clone();
        let hr = hex_row.clone();
        let cb = capture_btn.clone();
        let def_name = auto_default_name.to_string();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if !cap.get() {
                return glib::Propagation::Proceed;
            }
            if key == gdk::Key::Escape {
                cap.set(false);
                cb.set_active(false);
                cr.set_subtitle(&esc(&format_vk_label(&cur.borrow(), &def_name)));
                return glib::Propagation::Stop;
            }
            if let Some(vk) = gdk_key_to_windows_vk(key) {
                *cur.borrow_mut() = vk.clone();
                cap.set(false);
                cb.set_active(false);
                sup.set(true);
                hr.set_text(&vk);
                sup.set(false);
                cr.set_subtitle(&esc(&format_vk_label(&vk, &def_name)));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    dialog.add_controller(key_ctrl);

    {
        let cur = current_code.clone();
        let sup = suppress.clone();
        let hr = hex_row.clone();
        let cr = capture_row.clone();
        let def_name = auto_default_name.to_string();
        preset_row.connect_selected_notify(move |combo| {
            if sup.get() {
                return;
            }
            if let Some((code, _)) = VK_PRESET_KEYS.get(combo.selected() as usize) {
                *cur.borrow_mut() = (*code).to_string();
                sup.set(true);
                hr.set_text(code);
                sup.set(false);
                cr.set_subtitle(&esc(&format_vk_label(code, &def_name)));
            }
        });
    }

    {
        let cur = current_code.clone();
        let sup = suppress.clone();
        let cr = capture_row.clone();
        let def_name = auto_default_name.to_string();
        hex_row.connect_changed(move |er| {
            if sup.get() {
                return;
            }
            let val = er.text().trim().to_string();
            let norm = if val.is_empty() {
                "auto".to_string()
            } else {
                val
            };
            *cur.borrow_mut() = norm.clone();
            cr.set_subtitle(&esc(&format_vk_label(&norm, &def_name)));
        });
    }

    {
        let d = dialog.clone();
        cancel_btn.connect_clicked(move |_| {
            d.close();
        });
    }
    {
        let d = dialog.clone();
        let cur = current_code.clone();
        save_btn.connect_clicked(move |_| {
            on_save(cur.borrow().clone());
            d.close();
        });
    }

    dialog.present(Some(&ctrl.window));
}

fn show_import_local_dialog(ctrl: &Rc<AppController>, is_fsr4: bool) {
    let dialog = gtk::FileDialog::builder()
        .title(if is_fsr4 {
            "Select Local FSR4 DLL or Archive (.dll / .7z / .zip)"
        } else {
            "Select Local OptiScaler Archive (.7z / .zip)"
        })
        .build();
    let c = ctrl.clone();
    dialog.open(Some(&ctrl.window), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else {
            return;
        };
        let Some(path) = file.path() else {
            return;
        };
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("local")
            .to_string();
        let lower = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let dr = optiscaler_data_root();

        let import_res = if lower.ends_with(".7z") || lower.ends_with(".zip") {
            import_custom_archive(&dr, is_fsr4, &name, &path)
        } else if is_fsr4 {
            import_custom_fsr4_path(&dr, &name, &path)
        } else if path.is_dir() {
            import_custom_optiscaler_dir(&dr, &name, &path)
        } else {
            Err(gamerun_core::GamerunError::OptiScaler(
                "Please select a .7z or .zip OptiScaler archive.".to_string(),
            ))
        };

        match import_res {
            Ok(tag) => {
                c.toast(&format!("Imported '{tag}' into local cache"));
                c.rebuild_current_view();
            }
            Err(err) => c.toast(&format!("Import failed: {err}")),
        }
    });
}

fn mutate_game_opti(
    ctrl: &Rc<AppController>,
    game_key: &str,
    display_name: &str,
    launcher: LauncherKind,
    f: impl FnOnce(&mut OptiScalerGameConfig),
) {
    {
        let mut st = ctrl.state.borrow_mut();
        let entry = st.config.games.entry(game_key.to_string()).or_default();
        if entry.name.is_none() && launcher != LauncherKind::Custom {
            entry.name = Some(display_name.to_string());
        }
        let opti = entry
            .optiscaler
            .get_or_insert_with(OptiScalerGameConfig::default);
        f(opti);
        if opti.is_empty() {
            entry.optiscaler = None;
        }
        if launcher != LauncherKind::Custom && entry.override_count() == 0 && entry.is_empty() {
            st.config.games.remove(game_key);
        }
    }
    ctrl.mark_dirty();
    sidebar::rebuild_games_list(ctrl);
}

fn build_optiscaler_version_choices(
    data_root: &Path,
    catalog: &OptiScalerCatalog,
    channel: OptiScalerChannel,
    global_inherit_label: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let mut ids = Vec::new();
    let mut labels = Vec::new();

    if let Some(gver) = global_inherit_label {
        ids.push("__global__".to_string());
        labels.push(format!("Use Global ({gver})"));
    }

    let latest_tag = catalog.latest_optiscaler_tag(channel);
    ids.push("latest".to_string());
    labels.push(match latest_tag {
        Some(tag) => format!("Latest ({tag})"),
        None => "Latest version available".to_string(),
    });

    ids.push("none".to_string());
    labels.push("None (FSR4 Swap Only)".to_string());

    let downloaded = list_downloaded_optiscaler_tags(data_root, channel);
    for entry in catalog.channel_entries(channel) {
        if ids.iter().any(|x| x.eq_ignore_ascii_case(&entry.tag)) {
            continue;
        }
        let cached = optiscaler_build_dir(data_root, channel, &entry.tag).is_dir();
        let suffix = if cached { " [cached]" } else { "" };
        ids.push(entry.tag.clone());
        labels.push(format!("{}{}", entry.tag, suffix));
    }
    for tag in downloaded {
        if ids.iter().any(|x| x.eq_ignore_ascii_case(&tag)) {
            continue;
        }
        ids.push(tag.clone());
        labels.push(format!("{tag} [cached]"));
    }

    (ids, labels)
}

fn build_fsr4_version_choices(
    data_root: &Path,
    catalog: &OptiScalerCatalog,
    variant: Fsr4Variant,
    global_inherit_label: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let mut ids = Vec::new();
    let mut labels = Vec::new();

    if let Some(gver) = global_inherit_label {
        ids.push("__global__".to_string());
        labels.push(format!(
            "Use Global ({})",
            if gver.eq_ignore_ascii_case("none") {
                "None".to_string()
            } else {
                format_fsr4_display_label(gver)
            }
        ));
    }

    ids.push("none".to_string());
    labels.push("None".to_string());

    let latest_tag = catalog.latest_fsr4_tag(variant);
    ids.push("latest".to_string());
    labels.push(match latest_tag {
        Some(tag) => format!("{} (Latest)", format_fsr4_display_label(tag)),
        None => "Latest version available".to_string(),
    });

    let downloaded = list_downloaded_fsr4_tags(data_root, variant);
    for entry in catalog.fsr4_entries(variant) {
        if ids.iter().any(|x| x.eq_ignore_ascii_case(&entry.tag)) {
            continue;
        }
        let cached = fsr4_cache_dir(data_root, variant, &entry.tag).is_dir();
        let nice = format_fsr4_display_label(&entry.tag);
        let suffix = if cached { " [cached]" } else { "" };
        ids.push(entry.tag.clone());
        labels.push(format!("{nice}{suffix}"));
    }
    for tag in downloaded {
        if ids.iter().any(|x| x.eq_ignore_ascii_case(&tag)) {
            continue;
        }
        ids.push(tag.clone());
        labels.push(format!("{} [cached]", format_fsr4_display_label(&tag)));
    }

    (ids, labels)
}

fn build_component_version_choices(
    data_root: &Path,
    catalog: &OptiScalerCatalog,
    component: ComponentKind,
    include_none: bool,
    global_inherit_label: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let mut ids = Vec::new();
    let mut labels = Vec::new();

    if let Some(gver) = global_inherit_label {
        ids.push("__global__".to_string());
        labels.push(format!("Use Global ({gver})"));
    }
    if include_none {
        ids.push("none".to_string());
        labels.push("None".to_string());
    }

    let latest_tag = catalog.latest_component_tag(component);
    ids.push("latest".to_string());
    labels.push(match latest_tag {
        Some(tag) => format!("Latest ({tag})"),
        None => "Latest version available".to_string(),
    });

    for entry in catalog.component_entries(component) {
        if ids.iter().any(|x| x.eq_ignore_ascii_case(&entry.tag)) {
            continue;
        }
        ids.push(entry.tag.clone());
        labels.push(entry.tag.clone());
    }
    for tag in list_downloaded_component_tags(data_root, component) {
        if ids.iter().any(|x| x.eq_ignore_ascii_case(&tag)) {
            continue;
        }
        ids.push(tag.clone());
        labels.push(format!("{tag} [cached]"));
    }

    (ids, labels)
}

enum BulkUpdateMsg {
    Progress(String, Option<f64>),
    Done { updated: usize, failed: Vec<String> },
}

fn format_manifest_details(m: &InstallManifest) -> String {
    let mut parts = Vec::new();
    if let Some(ref v) = m.optiscaler_version {
        parts.push(v.clone());
    }
    if let Some(ref f) = m.fsr4_version {
        parts.push(format_fsr4_display_label(f));
    }
    if let Some(ref dll) = m.injection_dll {
        parts.push(dll.clone());
    }
    if !m.installed_at.is_empty() {
        parts.push(format!("updated {}", m.installed_at));
    }
    if parts.is_empty() {
        "Installed".to_string()
    } else {
        parts.join(" · ")
    }
}

fn run_background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    on_done: impl FnOnce(T) + 'static,
) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let res = work();
        let _ = tx.send(res);
    });
    let on_done_cell = RefCell::new(Some(on_done));
    glib::timeout_add_local(Duration::from_millis(60), move || match rx.try_recv() {
        Ok(val) => {
            if let Some(cb) = on_done_cell.borrow_mut().take() {
                cb(val);
            }
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}

fn gdk_key_to_windows_vk(key: gdk::Key) -> Option<String> {
    let code: Option<&'static str> = match key {
        gdk::Key::Insert | gdk::Key::KP_Insert => Some("0x2D"),
        gdk::Key::Home | gdk::Key::KP_Home => Some("0x24"),
        gdk::Key::End | gdk::Key::KP_End => Some("0x23"),
        gdk::Key::Page_Up | gdk::Key::KP_Page_Up => Some("0x21"),
        gdk::Key::Page_Down | gdk::Key::KP_Page_Down => Some("0x22"),
        gdk::Key::Delete | gdk::Key::KP_Delete => Some("0x2E"),
        gdk::Key::BackSpace => Some("0x08"),
        gdk::Key::Tab => Some("0x09"),
        gdk::Key::Pause => Some("0x13"),
        gdk::Key::Scroll_Lock => Some("0x91"),
        gdk::Key::grave | gdk::Key::asciitilde => Some("0xC0"),
        gdk::Key::F1 => Some("0x70"),
        gdk::Key::F2 => Some("0x71"),
        gdk::Key::F3 => Some("0x72"),
        gdk::Key::F4 => Some("0x73"),
        gdk::Key::F5 => Some("0x74"),
        gdk::Key::F6 => Some("0x75"),
        gdk::Key::F7 => Some("0x76"),
        gdk::Key::F8 => Some("0x77"),
        gdk::Key::F9 => Some("0x78"),
        gdk::Key::F10 => Some("0x79"),
        gdk::Key::F11 => Some("0x7A"),
        gdk::Key::F12 => Some("0x7B"),
        gdk::Key::KP_0 => Some("0x60"),
        gdk::Key::KP_1 => Some("0x61"),
        gdk::Key::KP_2 => Some("0x62"),
        gdk::Key::KP_3 => Some("0x63"),
        gdk::Key::KP_4 => Some("0x64"),
        gdk::Key::KP_5 => Some("0x65"),
        gdk::Key::KP_6 => Some("0x66"),
        gdk::Key::KP_7 => Some("0x67"),
        gdk::Key::KP_8 => Some("0x68"),
        gdk::Key::KP_9 => Some("0x69"),
        gdk::Key::KP_Multiply => Some("0x6A"),
        gdk::Key::KP_Add => Some("0x6B"),
        gdk::Key::KP_Subtract => Some("0x6D"),
        gdk::Key::KP_Decimal => Some("0x6E"),
        gdk::Key::KP_Divide => Some("0x6F"),
        _ => None,
    };
    if let Some(c) = code {
        return Some(c.to_string());
    }
    if let Some(ch) = key.to_unicode() {
        let up = ch.to_ascii_uppercase();
        if up.is_ascii_uppercase() || up.is_ascii_digit() {
            return Some(format!("0x{:02X}", up as u32));
        }
    }
    None
}
