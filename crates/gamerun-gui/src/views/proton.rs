use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

use adw::prelude::*;
use gamerun_core::config::backups_dir;
use gamerun_core::launchers::heroic::{
    HeroicRunnerRef, clear_game_runner, read_all_game_runners, read_game_runner,
    set_game_proton_runner,
};
use gamerun_core::launchers::steam::{
    OfficialSteamProton, apply_compat_tool_mappings, list_official_steam_proton_tools,
    read_compat_tool_mappings,
};
use gamerun_core::launchers::{DiscoveredGame, LauncherKind};
use gamerun_core::proton::catalog::{ProtonCatalog, ProtonReleaseEntry};
use gamerun_core::proton::download::{
    DownloadProgress, InstallProtonOptions, ProtonCatalogRefreshResult, install_proton_release,
    refresh_proton_catalog,
};
use gamerun_core::proton::install::{
    InstalledProtonTool, find_heroic_games_using_tool, find_rolling_update,
    find_steam_games_using_tool, infer_rolling_source, is_release_installed, list_installed_tools,
    rename_tool_display_name, uninstall_tool,
};
use gamerun_core::proton::{
    ProtonArchiveKind, ProtonSourceApiKind, ProtonSourceDef, ProtonTarget, ProtonTargetKind,
    detect_proton_targets, proton_data_root,
};
use gtk::{gio, glib};
use gtk4 as gtk;
use libadwaita as adw;

use crate::dialogs;
use crate::state::{ActiveView, AppController};
use crate::style::{
    WidePreferencesPage, build_clean_combo_row, esc, format_bytes, make_icon_label_button,
    make_pill,
};

/// Builds the top-level **Proton Versions** sidebar page.
pub fn build(ctrl: &Rc<AppController>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let (
        targets,
        selected_target_id,
        selected_source_id,
        proton_cfg,
        steam_root,
        heroic_dir,
        games,
    ) = {
        let mut st = ctrl.state.borrow_mut();
        let steam_root = st.discovery.steam_root.clone();
        let heroic_dir = st.discovery.heroic_config_dir.clone();
        let targets =
            detect_proton_targets(&st.config, steam_root.as_deref(), heroic_dir.as_deref());

        let cur_target = st.selected_proton_target.clone();
        let valid_target = cur_target
            .filter(|id| targets.iter().any(|t| t.kind.id() == id))
            .or_else(|| targets.first().map(|t| t.kind.id().to_string()));
        st.selected_proton_target = valid_target.clone();

        let sources = st.config.proton.effective_sources();
        if !sources
            .iter()
            .any(|s| s.id.eq_ignore_ascii_case(&st.selected_proton_source))
            && let Some(first) = sources.first()
        {
            st.selected_proton_source = first.id.clone();
        }

        (
            targets,
            valid_target,
            st.selected_proton_source.clone(),
            st.config.proton.clone(),
            steam_root,
            heroic_dir,
            st.discovery.games.clone(),
        )
    };

    // ── Top Target Switcher Bar ──────────────────────────────────────────────
    let target_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    target_bar.add_css_class("gamerun-preset-bar");

    let active_target: Option<ProtonTarget> = selected_target_id
        .as_deref()
        .and_then(|id| targets.iter().find(|t| t.kind.id() == id).cloned());

    if !targets.is_empty() {
        let tabs_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tabs_box.set_hexpand(true);
        for target in &targets {
            let is_active = selected_target_id.as_deref() == Some(target.kind.id());
            let btn = gtk::Button::with_label(&target.label);
            btn.add_css_class("flat");
            btn.add_css_class("gamerun-preset-tab");
            if is_active {
                btn.add_css_class("gamerun-preset-tab-active");
            }
            btn.set_tooltip_text(Some(&target.install_dir.display().to_string()));
            let c = ctrl.clone();
            let tid = target.kind.id().to_string();
            btn.connect_clicked(move |_| {
                c.state.borrow_mut().selected_proton_target = Some(tid.clone());
                c.rebuild_current_view();
            });
            tabs_box.append(&btn);
        }
        target_bar.append(&tabs_box);

        if let Some(ref active) = active_target {
            let open_btn = make_icon_label_button("folder-open-symbolic", "Open Folder");
            open_btn.set_tooltip_text(Some(&active.install_dir.display().to_string()));
            let c = ctrl.clone();
            let dir = active.install_dir.clone();
            open_btn.connect_clicked(move |_| {
                if !dir.exists() {
                    let _ = std::fs::create_dir_all(&dir);
                }
                c.open_path_externally(&dir, "Proton directory");
            });
            target_bar.append(&open_btn);
        }
        root.append(&target_bar);
    }

    let page = WidePreferencesPage::new();

    if active_target.is_none() {
        let empty_group = adw::PreferencesGroup::builder()
            .title("No Launcher Targets Detected")
            .description("Install Steam or Heroic Games Launcher, or configure launcher / custom paths below.")
            .build();
        let path_row = adw::ActionRow::builder()
            .title("Launcher Paths")
            .subtitle("Set a custom Steam root or Heroic config directory")
            .build();
        let cfg_btn = gtk::Button::builder()
            .label("Configure Paths…")
            .valign(gtk::Align::Center)
            .css_classes(["suggested-action"])
            .build();
        let c = ctrl.clone();
        cfg_btn.connect_clicked(move |_| dialogs::show_launcher_paths_dialog(&c));
        path_row.add_suffix(&cfg_btn);
        empty_group.add(&path_row);
        page.add(&empty_group);
    }

    if let Some(ref target) = active_target {
        let data_root = proton_data_root();
        let catalog = ProtonCatalog::load(&data_root);
        let installed = list_installed_tools(&target.install_dir);

        let steam_mappings = if target.kind == ProtonTargetKind::Steam {
            steam_root
                .as_deref()
                .and_then(|sr| read_compat_tool_mappings(sr).ok())
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        let official_steam_protons = if target.kind == ProtonTargetKind::Steam {
            steam_root
                .as_deref()
                .map(list_official_steam_proton_tools)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let heroic_runners = if target.kind == ProtonTargetKind::Heroic {
            heroic_dir
                .as_deref()
                .map(read_all_game_runners)
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };

        // ── 1. Steam Global Default Proton (Steam target only) ───────────────
        if target.kind == ProtonTargetKind::Steam
            && let Some(ref sr) = steam_root
        {
            page.add(&build_steam_global_default_group(
                ctrl,
                sr,
                &steam_mappings,
                &installed,
                &official_steam_protons,
            ));
        }

        // ── 2. Install New Proton Version ────────────────────────────────────
        page.add(&build_install_group(
            ctrl,
            target,
            &proton_cfg.effective_sources(),
            &selected_source_id,
            &catalog,
            &installed,
        ));

        // ── 3. Installed Proton Versions ─────────────────────────────────────
        page.add(&build_installed_group(
            ctrl,
            target,
            &proton_cfg.effective_sources(),
            &catalog,
            &installed,
            &official_steam_protons,
            &steam_mappings,
            &heroic_runners,
            &games,
            steam_root.as_deref(),
            heroic_dir.as_deref(),
        ));
    }

    // ── 4. Settings & Custom Sources ─────────────────────────────────────────
    page.add(&build_settings_group(ctrl, &proton_cfg));

    root.append(&page.upcast());
    root.upcast()
}

fn build_steam_global_default_group(
    ctrl: &Rc<AppController>,
    steam_root: &Path,
    steam_mappings: &BTreeMap<String, String>,
    installed_custom: &[InstalledProtonTool],
    official_steam: &[OfficialSteamProton],
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Steam Global Default")
        .description("Default Steam Play compatibility tool. Steam must be closed to apply.")
        .build();

    let current_global = steam_mappings.get("0").cloned();
    let (choice_ids, choice_labels, selected_idx) = build_steam_tool_choices(
        current_global.as_deref(),
        installed_custom,
        official_steam,
        "Steam Default (Unset)",
    );

    let is_missing_global = choice_labels
        .get(selected_idx)
        .is_some_and(|l| l.ends_with("(Not installed)"));
    let sub_text = if is_missing_global && let Some(ref name) = current_global {
        format!(
            "Steam config.vdf still points to removed '{name}', pick an installed tool and click Apply"
        )
    } else {
        "Used by Steam games globally".to_string()
    };

    let combo = build_clean_combo_row(
        "Global Compatibility Tool",
        Some(&sub_text),
        &choice_labels,
        selected_idx as u32,
    );

    let apply_btn = gtk::Button::builder()
        .label("Apply")
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    let selected_orig = selected_idx as u32;
    {
        let btn = apply_btn.clone();
        combo.connect_selected_notify(move |dd| {
            btn.set_sensitive(dd.selected() != selected_orig);
        });
    }

    {
        let c = ctrl.clone();
        let sr = steam_root.to_path_buf();
        let ids = choice_ids.clone();
        let dd = combo.clone();
        apply_btn.connect_clicked(move |_| {
            let idx = dd.selected() as usize;
            let chosen = ids.get(idx).cloned().flatten();
            match apply_compat_tool_mappings(
                &sr,
                &[("0".to_string(), chosen.clone())],
                &backups_dir(),
            ) {
                Ok(_) => {
                    let msg = match chosen {
                        Some(name) => format!("Steam global default set to {name} (backup saved)"),
                        None => "Cleared Steam global default compatibility tool".to_string(),
                    };
                    c.toast(&msg);
                    c.rebuild_current_view();
                }
                Err(err) => c.toast(&format!("{err}")),
            }
        });
    }

    combo.add_suffix(&apply_btn);
    group.add(&combo);
    group
}

fn build_install_group(
    ctrl: &Rc<AppController>,
    target: &ProtonTarget,
    sources: &[ProtonSourceDef],
    selected_source_id: &str,
    catalog: &ProtonCatalog,
    installed: &[InstalledProtonTool],
) -> adw::PreferencesGroup {
    let desc = match target.kind {
        ProtonTargetKind::Steam => format!(
            "Target: {} · Restart Steam after installing to see new versions.",
            target.install_dir.display()
        ),
        ProtonTargetKind::Heroic | ProtonTargetKind::Custom => {
            format!("Target: {}", target.install_dir.display())
        }
    };
    let group = adw::PreferencesGroup::builder()
        .title("Install Proton Version")
        .description(esc(&desc))
        .build();

    let enabled_sources: Vec<ProtonSourceDef> =
        sources.iter().filter(|s| s.enabled).cloned().collect();
    if enabled_sources.is_empty() {
        let empty = adw::ActionRow::builder()
            .title("No enabled Proton sources")
            .subtitle("Add or enable a source in Settings below")
            .build();
        group.add(&empty);
        return group;
    }

    let src_idx = enabled_sources
        .iter()
        .position(|s| s.id.eq_ignore_ascii_case(selected_source_id))
        .unwrap_or(0);
    let active_source = enabled_sources[src_idx].clone();

    let src_labels: Vec<String> = enabled_sources.iter().map(|s| s.name.clone()).collect();
    let src_row = build_clean_combo_row(
        "Compatibility Tool Source",
        None,
        &src_labels,
        src_idx as u32,
    );

    let refresh_btn = make_icon_label_button("view-refresh-symbolic", "Refresh Releases");
    refresh_btn.set_valign(gtk::Align::Center);
    {
        let c = ctrl.clone();
        let btn = refresh_btn.clone();
        refresh_btn.connect_clicked(move |_| {
            let pcfg = c.state.borrow().config.proton.clone();
            let dr = proton_data_root();
            btn.set_sensitive(false);
            c.begin_activity("Fetching Proton releases...");
            run_background(move || refresh_proton_catalog(&dr, &pcfg, true), {
                let c = c.clone();
                let btn = btn.clone();
                move |res: gamerun_core::Result<ProtonCatalogRefreshResult>| {
                    btn.set_sensitive(true);
                    c.end_activity();
                    match res {
                        Ok(r) => {
                            if r.warnings.is_empty() {
                                c.toast("Proton release catalog updated");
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
    src_row.add_suffix(&refresh_btn);

    {
        let c = ctrl.clone();
        let srcs = enabled_sources.clone();
        src_row.connect_selected_notify(move |dd| {
            let idx = dd.selected() as usize;
            if let Some(s) = srcs.get(idx) {
                let changed = !c
                    .state
                    .borrow()
                    .selected_proton_source
                    .eq_ignore_ascii_case(&s.id);
                if changed {
                    c.state.borrow_mut().selected_proton_source = s.id.clone();
                    let c2 = c.clone();
                    glib::idle_add_local_once(move || c2.rebuild_current_view());
                }
            }
        });
    }
    group.add(&src_row);

    // Release version selector
    let releases: Vec<ProtonReleaseEntry> = catalog.entries_for_source(&active_source.id).to_vec();
    if releases.is_empty() {
        let empty_row = adw::ActionRow::builder()
            .title("No Releases Cached Yet")
            .subtitle("Click \"Refresh Releases\" above to fetch available builds from upstream")
            .build();
        group.add(&empty_row);
        return group;
    }

    let install_as_latest = ctrl.state.borrow().proton_install_as_latest;
    let slot_name = active_source.latest_slot_name();
    let existing_rolling_slot = installed.iter().find(|t| {
        t.dir_name.eq_ignore_ascii_case(&slot_name)
            || t.internal_name.eq_ignore_ascii_case(&slot_name)
    });

    let ver_labels: Vec<String> = releases
        .iter()
        .map(|r| {
            let mut parts = vec![r.tag.clone()];
            if let Some(sz) = r.size_bytes {
                parts.push(format_bytes(sz));
            }
            if let Some(ref dt) = r.published_date {
                parts.push(dt.clone());
            }
            if is_release_installed(installed, r) {
                parts.push("Installed".to_string());
            }
            parts.join("  ·  ")
        })
        .collect();

    let ver_row = build_clean_combo_row(
        "Version",
        Some("Select a release to download and extract into the active launcher target"),
        &ver_labels,
        0,
    );
    group.add(&ver_row);

    // Rolling "Latest" slot switch
    let latest_switch = adw::SwitchRow::builder()
        .title(esc(&format!("Install as \"{slot_name}\"")))
        .subtitle(esc(
            "Uses a short folder and Steam name so future updates overwrite cleanly",
        ))
        .active(install_as_latest)
        .build();
    group.add(&latest_switch);

    // Action bar beneath the version picker
    let action_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    action_box.add_css_class("gamerun-opti-action-bar");
    action_box.set_margin_top(10);

    let info_lbl = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label"])
        .build();

    let notes_btn = make_icon_label_button("external-link-symbolic", "Release Notes");
    notes_btn.set_valign(gtk::Align::Center);

    let install_btn = make_icon_label_button("folder-download-symbolic", "Install");
    install_btn.add_css_class("suggested-action");
    install_btn.set_valign(gtk::Align::Center);

    let has_rolling_slot = existing_rolling_slot.is_some();
    let existing_rolling_ver = existing_rolling_slot
        .and_then(|t| t.effective_version_tag())
        .map(ToOwned::to_owned);

    let update_action_bar = {
        let releases = releases.clone();
        let installed = installed.to_vec();
        let info_lbl = info_lbl.clone();
        let notes_btn = notes_btn.clone();
        let install_btn = install_btn.clone();
        let slot_name = slot_name.clone();
        let existing_rolling_ver = existing_rolling_ver.clone();
        move |idx: usize, as_latest: bool| {
            if let Some(entry) = releases.get(idx) {
                let mut summary = if as_latest {
                    format!("{slot_name} ← {}", entry.tag)
                } else {
                    gamerun_core::proton::install::format_clean_display_name(
                        &entry.expected_dir_name,
                    )
                };
                if let Some(sz) = entry.size_bytes {
                    summary.push_str(&format!(" · {}", format_bytes(sz)));
                }
                if entry.checksum_url.is_some() {
                    summary.push_str(" · SHA-512");
                }
                info_lbl.set_label(&summary);
                notes_btn.set_sensitive(entry.info_url.is_some());

                let btn_label = if as_latest {
                    if has_rolling_slot {
                        let same_ver = existing_rolling_ver.as_deref().is_some_and(|v| {
                            v.eq_ignore_ascii_case(&entry.tag)
                                || v.eq_ignore_ascii_case(&entry.release_tag)
                                || v.eq_ignore_ascii_case(&entry.expected_dir_name)
                        });
                        if same_ver {
                            "Reinstall Latest"
                        } else {
                            "Update Latest"
                        }
                    } else {
                        "Install Latest"
                    }
                } else if is_release_installed(&installed, entry) {
                    "Reinstall"
                } else {
                    "Install"
                };

                if let Some(content) = install_btn
                    .child()
                    .and_then(|w| w.downcast::<adw::ButtonContent>().ok())
                {
                    content.set_label(btn_label);
                }
            }
        }
    };
    update_action_bar(0, install_as_latest);

    {
        let updater = update_action_bar.clone();
        let sw = latest_switch.clone();
        ver_row.connect_selected_notify(move |dd| {
            updater(dd.selected() as usize, sw.is_active());
        });
    }

    {
        let c = ctrl.clone();
        let updater = update_action_bar.clone();
        let dd = ver_row.clone();
        latest_switch.connect_active_notify(move |sw| {
            let active = sw.is_active();
            c.state.borrow_mut().proton_install_as_latest = active;
            updater(dd.selected() as usize, active);
        });
    }

    {
        let c = ctrl.clone();
        let releases = releases.clone();
        let dd = ver_row.clone();
        notes_btn.connect_clicked(move |_| {
            let idx = dd.selected() as usize;
            if let Some(url) = releases.get(idx).and_then(|r| r.info_url.as_deref()) {
                let launcher = gtk::UriLauncher::new(url);
                launcher.launch(Some(&c.window), gio::Cancellable::NONE, |_| {});
            }
        });
    }

    {
        let c = ctrl.clone();
        let releases = releases.clone();
        let dd = ver_row.clone();
        let sw = latest_switch.clone();
        let target_dir = target.install_dir.clone();
        let target_kind = target.kind;
        let source_id = active_source.id.clone();
        let slot_name = slot_name.clone();
        let is_gh = active_source.api_kind == ProtonSourceApiKind::GithubReleases;
        let btn = install_btn.clone();
        install_btn.connect_clicked(move |_| {
            let idx = dd.selected() as usize;
            let Some(entry) = releases.get(idx).cloned() else {
                return;
            };
            let options = InstallProtonOptions {
                source_id: Some(source_id.clone()),
                rolling_slot_name: if sw.is_active() {
                    Some(slot_name.clone())
                } else {
                    None
                },
                clean_display_name: true,
            };
            spawn_proton_install(
                &c,
                &btn,
                entry,
                target_dir.clone(),
                target_kind,
                options,
                is_gh,
            );
        });
    }

    action_box.append(&info_lbl);
    action_box.append(&notes_btn);
    action_box.append(&install_btn);
    group.add(&action_box);

    group
}

fn spawn_proton_install(
    ctrl: &Rc<AppController>,
    trigger_btn: &gtk::Button,
    entry: ProtonReleaseEntry,
    target_dir: PathBuf,
    target_kind: ProtonTargetKind,
    options: InstallProtonOptions,
    is_github_source: bool,
) {
    let gh_token = ctrl
        .state
        .borrow()
        .config
        .proton
        .github_token_trimmed()
        .map(ToOwned::to_owned);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_bg = cancel.clone();

    let display_label = options
        .rolling_slot_name
        .clone()
        .unwrap_or_else(|| entry.tag.clone());

    trigger_btn.set_sensitive(false);
    ctrl.begin_cancellable_activity(&format!("Downloading {}…", entry.tag), cancel);

    let (prog_tx, prog_rx) = mpsc::channel::<DownloadProgress>();
    let (done_tx, done_rx) = mpsc::channel::<gamerun_core::Result<PathBuf>>();

    let entry_bg = entry.clone();
    let dir_bg = target_dir;
    let opts_bg = options.clone();
    std::thread::spawn(move || {
        let res = install_proton_release(
            &entry_bg,
            &dir_bg,
            &opts_bg,
            gh_token.as_deref(),
            is_github_source,
            &cancel_bg,
            |prog| {
                let _ = prog_tx.send(prog);
            },
        );
        let _ = done_tx.send(res);
    });

    let c_poll = ctrl.clone();
    let btn_poll = trigger_btn.clone();
    let tag_poll = entry.tag.clone();
    let is_rolling = options.rolling_slot_name.is_some();
    glib::timeout_add_local(Duration::from_millis(80), move || {
        while let Ok(prog) = prog_rx.try_recv() {
            match prog {
                DownloadProgress::Downloading {
                    downloaded_bytes,
                    total_bytes,
                    speed_bps,
                } => {
                    let speed_mb = speed_bps as f64 / (1024.0 * 1024.0);
                    if let Some(total) = total_bytes.filter(|&t| t > 0) {
                        let frac = (downloaded_bytes as f64 / total as f64).clamp(0.0, 1.0);
                        c_poll.update_activity(
                            &format!(
                                "Downloading {tag_poll}: {} / {} ({speed_mb:.1} MiB/s)",
                                format_bytes(downloaded_bytes),
                                format_bytes(total)
                            ),
                            Some(frac),
                        );
                    } else {
                        c_poll.update_activity(
                            &format!(
                                "Downloading {tag_poll}: {} ({speed_mb:.1} MiB/s)",
                                format_bytes(downloaded_bytes)
                            ),
                            None,
                        );
                    }
                }
                DownloadProgress::VerifyingChecksum => {
                    c_poll.update_activity(
                        &format!("Verifying SHA-512 checksum for {tag_poll}…"),
                        None,
                    );
                }
                DownloadProgress::Extracting { files_extracted } => {
                    c_poll.update_activity(
                        &format!("Extracting {tag_poll} ({files_extracted} entries)…"),
                        None,
                    );
                }
                DownloadProgress::Finalizing => {
                    c_poll.update_activity(&format!("Finalizing {display_label}…"), Some(1.0));
                }
            }
        }

        match done_rx.try_recv() {
            Ok(res) => {
                btn_poll.set_sensitive(true);
                c_poll.end_activity();
                match res {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&display_label);
                        if is_rolling {
                            c_poll.toast(&format!("Updated {name} to {tag_poll}"));
                        } else if target_kind == ProtonTargetKind::Steam {
                            c_poll.toast(&format!("Installed {name}, restart Steam to see it"));
                        } else {
                            c_poll.toast(&format!("Installed {name}"));
                        }
                        c_poll.rebuild_current_view();
                    }
                    Err(err) => {
                        c_poll.toast(&format!("{err}"));
                    }
                }
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                btn_poll.set_sensitive(true);
                c_poll.end_activity();
                glib::ControlFlow::Break
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn build_installed_group(
    ctrl: &Rc<AppController>,
    target: &ProtonTarget,
    sources: &[ProtonSourceDef],
    catalog: &ProtonCatalog,
    installed: &[InstalledProtonTool],
    official_steam: &[OfficialSteamProton],
    steam_mappings: &BTreeMap<String, String>,
    heroic_runners: &BTreeMap<String, HeroicRunnerRef>,
    games: &[DiscoveredGame],
    steam_root: Option<&Path>,
    heroic_dir: Option<&Path>,
) -> adw::PreferencesGroup {
    let total_bytes: u64 = installed.iter().map(|t| t.size_bytes).sum();
    let desc = if installed.is_empty() {
        format!(
            "No custom Proton versions installed in {}",
            target.install_dir.display()
        )
    } else {
        format!(
            "{} installed custom version{} · {} total on disk",
            installed.len(),
            if installed.len() == 1 { "" } else { "s" },
            format_bytes(total_bytes)
        )
    };
    let group = adw::PreferencesGroup::builder()
        .title("Installed Versions")
        .description(esc(&desc))
        .build();

    let global_steam_tool = steam_mappings.get("0").map(String::as_str);

    if installed.is_empty() {
        let empty = adw::ActionRow::builder()
            .title("Nothing installed yet")
            .subtitle("Choose a source and version above to install your first Proton build")
            .build();
        group.add(&empty);
    } else {
        for tool in installed {
            let rolling_src = infer_rolling_source(tool, sources);
            let rolling_update =
                rolling_src.and_then(|src| find_rolling_update(tool, src, catalog));

            let mut sub_parts = Vec::new();
            if let Some(ver) = tool.effective_version_tag()
                && !ver.eq_ignore_ascii_case(&tool.display_name)
            {
                sub_parts.push(ver.to_string());
            }
            if !tool.dir_name.eq_ignore_ascii_case(&tool.display_name)
                && !sub_parts
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(&tool.dir_name))
            {
                sub_parts.push(tool.dir_name.clone());
            }
            let subtitle = if sub_parts.is_empty() {
                tool.path.display().to_string()
            } else {
                sub_parts.join(" · ")
            };

            let row = adw::ActionRow::builder()
                .title(esc(&tool.display_name))
                .subtitle(esc(&subtitle))
                .build();

            let used_games: Vec<(String, String)> = match target.kind {
                ProtonTargetKind::Steam => find_steam_games_using_tool(
                    steam_mappings,
                    games,
                    &tool.internal_name,
                    &tool.dir_name,
                ),
                ProtonTargetKind::Heroic => {
                    find_heroic_games_using_tool(heroic_runners, games, &tool.dir_name)
                }
                ProtonTargetKind::Custom => Vec::new(),
            };

            let is_global_default = target.kind == ProtonTargetKind::Steam
                && global_steam_tool.is_some_and(|g| {
                    g.eq_ignore_ascii_case(&tool.internal_name)
                        || g.eq_ignore_ascii_case(&tool.dir_name)
                });

            if is_global_default {
                row.add_suffix(&make_pill("Steam Default", Some("gamerun-pill-success")));
            }

            if let Some(upd) = rolling_update {
                let pill = make_pill("Update available", Some("gamerun-pill-warning"));
                pill.set_tooltip_text(Some(&format!("Newer release available: {}", upd.tag)));
                row.add_suffix(&pill);
            } else if rolling_src.is_some() {
                row.add_suffix(&make_pill("Rolling", Some("gamerun-pill-custom")));
            }

            if !used_games.is_empty() {
                let count = used_games.len();
                let pill = make_pill(
                    &format!("{count} game{}", if count == 1 { "" } else { "s" }),
                    Some("gamerun-pill-accent"),
                );
                let tip_names: Vec<&str> = used_games.iter().map(|(_, n)| n.as_str()).collect();
                pill.set_tooltip_text(Some(&format!("Used by:\n{}", tip_names.join("\n"))));
                row.add_suffix(&pill);
            }

            row.add_suffix(&make_pill(&format_bytes(tool.size_bytes), None));

            // 1-click in-place Update button for rolling Latest slots when newer release exists
            if let (Some(src), Some(upd)) = (rolling_src, rolling_update) {
                let upd_btn =
                    make_icon_label_button("software-update-available-symbolic", "Update");
                upd_btn.add_css_class("suggested-action");
                upd_btn.set_valign(gtk::Align::Center);
                upd_btn.set_tooltip_text(Some(&format!(
                    "Update '{}' in-place to {}",
                    tool.dir_name, upd.tag
                )));
                let c = ctrl.clone();
                let btn_c = upd_btn.clone();
                let entry_c = upd.clone();
                let target_dir = target.install_dir.clone();
                let target_kind = target.kind;
                let source_id = src.id.clone();
                let keep_slot_name = tool.dir_name.clone();
                let is_gh = src.api_kind == ProtonSourceApiKind::GithubReleases;
                upd_btn.connect_clicked(move |_| {
                    let options = InstallProtonOptions {
                        source_id: Some(source_id.clone()),
                        rolling_slot_name: Some(keep_slot_name.clone()),
                        clean_display_name: true,
                    };
                    spawn_proton_install(
                        &c,
                        &btn_c,
                        entry_c.clone(),
                        target_dir.clone(),
                        target_kind,
                        options,
                        is_gh,
                    );
                });
                row.add_suffix(&upd_btn);
            }

            // Migrate games button (when >= 1 game uses this tool)
            if !used_games.is_empty()
                && matches!(
                    target.kind,
                    ProtonTargetKind::Steam | ProtonTargetKind::Heroic
                )
            {
                let migrate_btn = gtk::Button::builder()
                    .label("Migrate…")
                    .tooltip_text("Reassign all games using this Proton version to another build")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                let c = ctrl.clone();
                let t_kind = target.kind;
                let t_name = tool.display_name.clone();
                let t_internal = tool.internal_name.clone();
                let t_dir = tool.dir_name.clone();
                let used = used_games.clone();
                let all_installed = installed.to_vec();
                let all_official = official_steam.to_vec();
                let sr = steam_root.map(Path::to_path_buf);
                let hd = heroic_dir.map(Path::to_path_buf);
                migrate_btn.connect_clicked(move |_| {
                    show_migrate_games_dialog(
                        &c,
                        t_kind,
                        &t_name,
                        &t_internal,
                        &t_dir,
                        &used,
                        &all_installed,
                        &all_official,
                        sr.as_deref(),
                        hd.as_deref(),
                    );
                });
                row.add_suffix(&migrate_btn);
            }

            // Rename display name button
            let rename_btn = gtk::Button::builder()
                .icon_name("document-edit-symbolic")
                .tooltip_text("Rename display name (preserves game assignments)")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            {
                let c = ctrl.clone();
                let tool_path = tool.path.clone();
                let cur_name = tool.display_name.clone();
                rename_btn.connect_clicked(move |_| {
                    show_rename_tool_dialog(&c, &tool_path, &cur_name);
                });
            }
            row.add_suffix(&rename_btn);

            // Uninstall button
            let del_btn = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("Uninstall this Proton version")
                .valign(gtk::Align::Center)
                .css_classes(["flat", "destructive-action"])
                .build();
            {
                let c = ctrl.clone();
                let root_dir = target.install_dir.clone();
                let tool_path = tool.path.clone();
                let tool_name = tool.display_name.clone();
                let used_count = used_games.len();
                del_btn.connect_clicked(move |_| {
                    let mut body = format!(
                        "Remove '{}' from {}?",
                        tool_name,
                        root_dir.display()
                    );
                    if is_global_default {
                        body.push_str("\n\nWarning: This is currently your Steam global default Proton version.");
                    }
                    if used_count > 0 {
                        body.push_str(&format!(
                            "\n\nWarning: {used_count} game{} still reference{} this Proton version. Consider migrating them first.",
                            if used_count == 1 { "" } else { "s" },
                            if used_count == 1 { "s" } else { "" }
                        ));
                    }
                    let alert = adw::AlertDialog::builder()
                        .heading(format!("Uninstall {tool_name}?"))
                        .body(body)
                        .default_response("cancel")
                        .close_response("cancel")
                        .build();
                    alert.add_response("cancel", "Cancel");
                    alert.add_response("uninstall", "Uninstall");
                    alert.set_response_appearance("uninstall", adw::ResponseAppearance::Destructive);

                    let c_in = c.clone();
                    let r_in = root_dir.clone();
                    let p_in = tool_path.clone();
                    let n_in = tool_name.clone();
                    alert.connect_response(None, move |_, resp| {
                        if resp == "uninstall" {
                            match uninstall_tool(&r_in, &p_in) {
                                Ok(()) => {
                                    c_in.toast(&format!("Uninstalled {n_in}"));
                                    c_in.rebuild_current_view();
                                }
                                Err(err) => c_in.toast(&format!("Uninstall failed: {err}")),
                            }
                        }
                    });
                    alert.present(Some(&c.window));
                });
            }
            row.add_suffix(&del_btn);
            group.add(&row);
        }
    }

    // Official Valve Proton Builds expander (Steam target only)
    if target.kind == ProtonTargetKind::Steam && !official_steam.is_empty() {
        let exp = adw::ExpanderRow::builder()
            .title(esc(&format!(
                "Official Valve Proton Builds ({})",
                official_steam.len()
            )))
            .build();

        for off in official_steam {
            let off_row = adw::ActionRow::builder()
                .title(esc(&off.display_name))
                .subtitle(esc(&format!(
                    "Internal ID: {} · Steam App {}",
                    off.internal_name, off.app_id
                )))
                .build();

            if global_steam_tool.is_some_and(|g| g.eq_ignore_ascii_case(&off.internal_name)) {
                off_row.add_suffix(&make_pill("Steam Default", Some("gamerun-pill-success")));
            }
            let used = find_steam_games_using_tool(
                steam_mappings,
                games,
                &off.internal_name,
                &off.internal_name,
            );
            if !used.is_empty() {
                let pill = make_pill(
                    &format!(
                        "{} game{}",
                        used.len(),
                        if used.len() == 1 { "" } else { "s" }
                    ),
                    Some("gamerun-pill-accent"),
                );
                let tip: Vec<&str> = used.iter().map(|(_, n)| n.as_str()).collect();
                pill.set_tooltip_text(Some(&format!("Used by:\n{}", tip.join("\n"))));
                off_row.add_suffix(&pill);
            }
            exp.add_row(&off_row);
        }
        group.add(&exp);
    }

    group
}

fn build_settings_group(
    ctrl: &Rc<AppController>,
    proton_cfg: &gamerun_core::proton::ProtonConfig,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(esc("Settings & Sources"))
        .description("Optional GitHub API token, custom target directory, and custom Proton forks.")
        .build();

    // GitHub API Token
    let token_row = adw::PasswordEntryRow::builder()
        .title("GitHub Personal Access Token (Optional)")
        .text(proton_cfg.github_token.as_deref().unwrap_or(""))
        .build();
    {
        let c = ctrl.clone();
        token_row.connect_changed(move |entry| {
            let txt = entry.text().trim().to_string();
            c.state.borrow_mut().config.proton.github_token =
                if txt.is_empty() { None } else { Some(txt) };
            c.mark_dirty();
        });
    }
    group.add(&token_row);

    // Custom Install Directory
    let custom_dir_sub = proton_cfg
        .custom_install_dir
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Not configured (optional extra folder for Lutris, Bottles, etc.)");
    let custom_dir_row = adw::ActionRow::builder()
        .title("Custom Install Directory")
        .subtitle(esc(custom_dir_sub))
        .build();
    let custom_btns = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    custom_btns.set_valign(gtk::Align::Center);
    let pick_dir_btn = make_icon_label_button("folder-open-symbolic", "Choose…");
    {
        let c = ctrl.clone();
        pick_dir_btn.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::builder()
                .title("Select Custom Proton Install Directory")
                .build();
            let c_cb = c.clone();
            dialog.select_folder(Some(&c.window), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    c_cb.state.borrow_mut().config.proton.custom_install_dir =
                        Some(path.to_string_lossy().into_owned());
                    c_cb.mark_dirty();
                    c_cb.rebuild_current_view();
                }
            });
        });
    }
    custom_btns.append(&pick_dir_btn);

    if proton_cfg.custom_install_dir_path().is_some() {
        let clear_btn = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text("Clear custom install directory")
            .css_classes(["flat"])
            .build();
        let c = ctrl.clone();
        clear_btn.connect_clicked(move |_| {
            c.state.borrow_mut().config.proton.custom_install_dir = None;
            c.mark_dirty();
            c.rebuild_current_view();
        });
        custom_btns.append(&clear_btn);
    }
    custom_dir_row.add_suffix(&custom_btns);
    group.add(&custom_dir_row);

    // Sources expander
    let sources = proton_cfg.effective_sources();
    let sources_exp = adw::ExpanderRow::builder()
        .title(esc(&format!("Release Sources ({})", sources.len())))
        .subtitle("Built-in Proton forks and any custom Git repositories")
        .build();

    let add_src_btn = make_icon_label_button("list-add-symbolic", "Add Source");
    add_src_btn.set_valign(gtk::Align::Center);
    {
        let c = ctrl.clone();
        add_src_btn.connect_clicked(move |_| show_add_custom_source_dialog(&c));
    }
    sources_exp.add_suffix(&add_src_btn);

    for src in &sources {
        let srow = adw::ActionRow::builder()
            .title(esc(&src.name))
            .subtitle(esc(&format!(
                "{} · {}",
                src.api_kind.display_name(),
                src.repo
            )))
            .build();
        if src.is_builtin {
            srow.add_suffix(&make_pill("Built-in", None));
        } else {
            srow.add_suffix(&make_pill("Custom", Some("gamerun-pill-custom")));
            let rm_btn = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("Remove custom source")
                .valign(gtk::Align::Center)
                .css_classes(["flat", "destructive-action"])
                .build();
            let c = ctrl.clone();
            let sid = src.id.clone();
            rm_btn.connect_clicked(move |_| {
                c.state
                    .borrow_mut()
                    .config
                    .proton
                    .custom_sources
                    .retain(|s| !s.id.eq_ignore_ascii_case(&sid));
                c.mark_dirty();
                c.rebuild_current_view();
                c.toast("Removed custom Proton source");
            });
            srow.add_suffix(&rm_btn);
        }
        sources_exp.add_row(&srow);
    }
    group.add(&sources_exp);

    group
}

/// Builds the per-game **Proton / Compatibility Tool** section for [views/game.rs].
/// Returns `None` for custom non-Steam/non-Heroic games.
pub fn build_game_section(
    ctrl: &Rc<AppController>,
    raw_id: &str,
    launcher: LauncherKind,
) -> Option<adw::PreferencesGroup> {
    match launcher {
        LauncherKind::Steam => build_steam_game_proton_section(ctrl, raw_id),
        LauncherKind::Heroic => build_heroic_game_proton_section(ctrl, raw_id),
        LauncherKind::Custom => None,
    }
}

fn build_steam_game_proton_section(
    ctrl: &Rc<AppController>,
    app_id: &str,
) -> Option<adw::PreferencesGroup> {
    let steam_root = ctrl.state.borrow().discovery.steam_root.clone()?;
    let compat_dir = steam_root.join("compatibilitytools.d");
    let installed_custom = list_installed_tools(&compat_dir);
    let official_steam = list_official_steam_proton_tools(&steam_root);
    let mappings = read_compat_tool_mappings(&steam_root).unwrap_or_default();

    let current_game_tool = mappings.get(app_id).cloned();
    let global_default_label = match mappings.get("0") {
        Some(g) => format!("Steam Default ({g})"),
        None => "Steam Default".to_string(),
    };

    let (choice_ids, choice_labels, selected_idx) = build_steam_tool_choices(
        current_game_tool.as_deref(),
        &installed_custom,
        &official_steam,
        &global_default_label,
    );

    let group = adw::PreferencesGroup::builder()
        .title("Proton Version")
        .description("Steam compatibility tool. Close Steam before applying changes.")
        .build();

    let sub = match current_game_tool.as_deref() {
        Some(name) => format!("Override active: {name}"),
        None => "Using Steam global default compatibility tool".to_string(),
    };

    let combo = build_clean_combo_row(
        "Compatibility Tool",
        Some(&sub),
        &choice_labels,
        selected_idx as u32,
    );

    let apply_btn = gtk::Button::builder()
        .label("Apply")
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    let orig_idx = selected_idx as u32;
    {
        let btn = apply_btn.clone();
        combo.connect_selected_notify(move |dd| {
            btn.set_sensitive(dd.selected() != orig_idx);
        });
    }

    {
        let c = ctrl.clone();
        let sr = steam_root.clone();
        let aid = app_id.to_string();
        let ids = choice_ids.clone();
        let dd = combo.clone();
        apply_btn.connect_clicked(move |_| {
            let idx = dd.selected() as usize;
            let chosen = ids.get(idx).cloned().flatten();
            match apply_compat_tool_mappings(&sr, &[(aid.clone(), chosen.clone())], &backups_dir())
            {
                Ok(_) => {
                    let msg = match chosen {
                        Some(name) => format!("Set Steam Proton to {name}"),
                        None => "Reset game to Steam default Proton".to_string(),
                    };
                    c.toast(&msg);
                    c.rebuild_current_view();
                }
                Err(err) => c.toast(&format!("{err}")),
            }
        });
    }

    let manage_btn = gtk::Button::builder()
        .icon_name("applications-system-symbolic")
        .tooltip_text("Manage Proton Versions")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let c = ctrl.clone();
        manage_btn.connect_clicked(move |_| {
            c.state.borrow_mut().selected_proton_target = Some("steam".to_string());
            c.navigate_to(ActiveView::Proton);
        });
    }

    combo.add_suffix(&apply_btn);
    combo.add_suffix(&manage_btn);
    group.add(&combo);

    Some(group)
}

fn build_heroic_game_proton_section(
    ctrl: &Rc<AppController>,
    app_name: &str,
) -> Option<adw::PreferencesGroup> {
    let heroic_dir = ctrl.state.borrow().discovery.heroic_config_dir.clone()?;
    let proton_dir = heroic_dir.join("tools").join("proton");
    let installed = list_installed_tools(&proton_dir);
    let current_runner = read_game_runner(&heroic_dir, app_name);

    // Choice items: None = Heroic Default, Some(tool_idx) = installed tool, None with sentinel for external current runner.
    #[derive(Clone)]
    enum HeroicChoice {
        Default,
        KeepCurrent,
        Installed(Box<InstalledProtonTool>),
    }

    let mut choices: Vec<HeroicChoice> = vec![HeroicChoice::Default];
    let mut labels: Vec<String> = vec!["Heroic Default".to_string()];
    let mut selected_idx = 0usize;

    let mut matched_installed = false;
    for tool in &installed {
        let is_cur = current_runner
            .as_ref()
            .is_some_and(|r| r.matches_tool_folder(&tool.dir_name));
        if is_cur {
            selected_idx = choices.len();
            matched_installed = true;
        }
        choices.push(HeroicChoice::Installed(Box::new(tool.clone())));
        labels.push(tool.display_name.clone());
    }

    if let Some(ref cur) = current_runner
        && !matched_installed
    {
        selected_idx = choices.len();
        choices.push(HeroicChoice::KeepCurrent);
        let cur_label = if cur.name.is_empty() {
            cur.dir_name
                .clone()
                .unwrap_or_else(|| cur.bin.display().to_string())
        } else {
            cur.name.clone()
        };
        labels.push(format!("Current: {cur_label}"));
    }

    let group = adw::PreferencesGroup::builder()
        .title("Proton Version")
        .description(esc(
            "Heroic per-game Proton runner. Changes apply immediately.",
        ))
        .build();

    let sub = match current_runner.as_ref() {
        Some(r) if !r.name.is_empty() => format!("Active runner: {} ({})", r.name, r.runner_type),
        Some(r) => format!("Active runner: {}", r.bin.display()),
        None => "Using Heroic global default runner".to_string(),
    };

    let combo = build_clean_combo_row("Proton Runner", Some(&sub), &labels, selected_idx as u32);

    let apply_btn = gtk::Button::builder()
        .label("Apply")
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    let orig_idx = selected_idx as u32;
    {
        let btn = apply_btn.clone();
        combo.connect_selected_notify(move |dd| {
            btn.set_sensitive(dd.selected() != orig_idx);
        });
    }

    {
        let c = ctrl.clone();
        let hdir = heroic_dir.clone();
        let app = app_name.to_string();
        let dd = combo.clone();
        apply_btn.connect_clicked(move |_| {
            let idx = dd.selected() as usize;
            let Some(choice) = choices.get(idx) else {
                return;
            };
            let res = match choice {
                HeroicChoice::Default => clear_game_runner(&hdir, &app)
                    .map(|()| "Reset game to Heroic default runner".to_string()),
                HeroicChoice::KeepCurrent => return,
                HeroicChoice::Installed(tool) => {
                    let display = format!("Proton - {}", tool.display_name);
                    set_game_proton_runner(&hdir, &app, &tool.path, &display)
                        .map(|()| format!("Set Heroic runner to {}", tool.display_name))
                }
            };
            match res {
                Ok(msg) => {
                    c.toast(&msg);
                    c.rebuild_current_view();
                }
                Err(err) => c.toast(&format!("Failed updating Heroic config: {err}")),
            }
        });
    }

    let manage_btn = gtk::Button::builder()
        .icon_name("applications-system-symbolic")
        .tooltip_text("Manage Proton Versions")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let c = ctrl.clone();
        manage_btn.connect_clicked(move |_| {
            c.state.borrow_mut().selected_proton_target = Some("heroic".to_string());
            c.navigate_to(ActiveView::Proton);
        });
    }

    combo.add_suffix(&apply_btn);
    combo.add_suffix(&manage_btn);
    group.add(&combo);

    Some(group)
}

fn build_steam_tool_choices(
    current_tool: Option<&str>,
    installed_custom: &[InstalledProtonTool],
    official_steam: &[OfficialSteamProton],
    default_label: &str,
) -> (Vec<Option<String>>, Vec<String>, usize) {
    let mut ids: Vec<Option<String>> = vec![None];
    let mut labels: Vec<String> = vec![default_label.to_string()];
    let mut selected_idx = 0usize;
    let mut matched = current_tool.is_none();

    for tool in installed_custom {
        if let Some(cur) = current_tool
            && (cur.eq_ignore_ascii_case(&tool.internal_name)
                || cur.eq_ignore_ascii_case(&tool.dir_name))
        {
            selected_idx = ids.len();
            matched = true;
        }
        ids.push(Some(tool.internal_name.clone()));
        labels.push(tool.display_name.clone());
    }

    for off in official_steam {
        if let Some(cur) = current_tool
            && cur.eq_ignore_ascii_case(&off.internal_name)
        {
            selected_idx = ids.len();
            matched = true;
        }
        ids.push(Some(off.internal_name.clone()));
        labels.push(format!("{} (Official)", off.display_name));
    }

    if let Some(cur) = current_tool
        && !matched
    {
        selected_idx = ids.len();
        ids.push(Some(cur.to_string()));
        labels.push(format!("{cur} (Not installed)"));
    }

    (ids, labels, selected_idx)
}

#[allow(clippy::too_many_arguments)]
fn show_migrate_games_dialog(
    ctrl: &Rc<AppController>,
    target_kind: ProtonTargetKind,
    source_display_name: &str,
    source_internal_name: &str,
    source_dir_name: &str,
    used_games: &[(String, String)],
    all_installed: &[InstalledProtonTool],
    all_official: &[OfficialSteamProton],
    steam_root: Option<&Path>,
    heroic_dir: Option<&Path>,
) {
    #[derive(Clone)]
    enum MigrateTarget {
        Default,
        SteamTool(String),
        HeroicTool(Box<InstalledProtonTool>),
    }

    let mut targets: Vec<MigrateTarget> = vec![MigrateTarget::Default];
    let mut labels: Vec<String> = vec![match target_kind {
        ProtonTargetKind::Steam => "Steam Default (Clear Override)".to_string(),
        ProtonTargetKind::Heroic => "Heroic Default (Clear Override)".to_string(),
        ProtonTargetKind::Custom => "Default".to_string(),
    }];

    for tool in all_installed {
        if tool
            .internal_name
            .eq_ignore_ascii_case(source_internal_name)
            || tool.dir_name.eq_ignore_ascii_case(source_dir_name)
        {
            continue;
        }
        match target_kind {
            ProtonTargetKind::Steam => {
                targets.push(MigrateTarget::SteamTool(tool.internal_name.clone()));
                labels.push(tool.display_name.clone());
            }
            ProtonTargetKind::Heroic => {
                targets.push(MigrateTarget::HeroicTool(Box::new(tool.clone())));
                labels.push(tool.display_name.clone());
            }
            ProtonTargetKind::Custom => {}
        }
    }

    if target_kind == ProtonTargetKind::Steam {
        for off in all_official {
            targets.push(MigrateTarget::SteamTool(off.internal_name.clone()));
            labels.push(format!("{} (Official)", off.display_name));
        }
    }

    let box_w = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let list_preview: Vec<&str> = used_games.iter().take(6).map(|(_, n)| n.as_str()).collect();
    let mut summary = format!(
        "Move {} game{} from '{}' to:",
        used_games.len(),
        if used_games.len() == 1 { "" } else { "s" },
        source_display_name
    );
    if !list_preview.is_empty() {
        summary.push_str("\n\n");
        summary.push_str(&list_preview.join(", "));
        if used_games.len() > 6 {
            summary.push_str(&format!(" and {} more", used_games.len() - 6));
        }
    }
    let summary_lbl = gtk::Label::builder()
        .label(&summary)
        .xalign(0.0)
        .wrap(true)
        .build();
    box_w.append(&summary_lbl);

    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dd = gtk::DropDown::new(Some(gtk::StringList::new(&refs)), gtk::Expression::NONE);
    if targets.len() > 1 {
        dd.set_selected(1);
    }
    box_w.append(&dd);

    let alert = adw::AlertDialog::builder()
        .heading("Migrate Games")
        .extra_child(&box_w)
        .default_response("migrate")
        .close_response("cancel")
        .build();
    alert.add_response("cancel", "Cancel");
    alert.add_response("migrate", "Migrate");
    alert.set_response_appearance("migrate", adw::ResponseAppearance::Suggested);

    let c = ctrl.clone();
    let used_owned = used_games.to_vec();
    let sr = steam_root.map(Path::to_path_buf);
    let hd = heroic_dir.map(Path::to_path_buf);
    alert.connect_response(None, move |_, resp| {
        if resp != "migrate" {
            return;
        }
        let idx = dd.selected() as usize;
        let Some(chosen) = targets.get(idx) else {
            return;
        };
        match target_kind {
            ProtonTargetKind::Steam => {
                let Some(ref steam_r) = sr else { return };
                let new_val = match chosen {
                    MigrateTarget::Default => None,
                    MigrateTarget::SteamTool(name) => Some(name.clone()),
                    MigrateTarget::HeroicTool(_) => return,
                };
                let updates: Vec<(String, Option<String>)> = used_owned
                    .iter()
                    .map(|(aid, _)| (aid.clone(), new_val.clone()))
                    .collect();
                match apply_compat_tool_mappings(steam_r, &updates, &backups_dir()) {
                    Ok(res) => {
                        c.toast(&format!("Migrated {} Steam game(s)", res.patched_count));
                        c.rebuild_current_view();
                    }
                    Err(err) => c.toast(&format!("{err}")),
                }
            }
            ProtonTargetKind::Heroic => {
                let Some(ref heroic_d) = hd else { return };
                let mut ok_count = 0usize;
                let mut last_err = None;
                for (app_name, _) in &used_owned {
                    let r = match chosen {
                        MigrateTarget::Default => clear_game_runner(heroic_d, app_name),
                        MigrateTarget::HeroicTool(tool) => {
                            let disp = format!("Proton - {}", tool.display_name);
                            set_game_proton_runner(heroic_d, app_name, &tool.path, &disp)
                        }
                        MigrateTarget::SteamTool(_) => Ok(()),
                    };
                    match r {
                        Ok(()) => ok_count += 1,
                        Err(e) => last_err = Some(e),
                    }
                }
                if let Some(err) = last_err {
                    c.toast(&format!("Migrated {ok_count} game(s), error: {err}"));
                } else {
                    c.toast(&format!("Migrated {ok_count} Heroic game(s)"));
                }
                c.rebuild_current_view();
            }
            ProtonTargetKind::Custom => {}
        }
    });
    alert.present(Some(&ctrl.window));
}

fn show_rename_tool_dialog(ctrl: &Rc<AppController>, tool_path: &Path, current_name: &str) {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let name_row = adw::EntryRow::builder()
        .title("Display Name")
        .text(current_name)
        .build();
    list.append(&name_row);

    let alert = adw::AlertDialog::builder()
        .heading("Rename Display Name")
        .body("Changes the label shown in Steam and this app without breaking existing game assignments.")
        .extra_child(&list)
        .default_response("rename")
        .close_response("cancel")
        .build();
    alert.add_response("cancel", "Cancel");
    alert.add_response("rename", "Rename");
    alert.set_response_appearance("rename", adw::ResponseAppearance::Suggested);

    let c = ctrl.clone();
    let path = tool_path.to_path_buf();
    alert.connect_response(None, move |_, resp| {
        if resp != "rename" {
            return;
        }
        let next = name_row.text().trim().to_string();
        if next.is_empty() {
            c.toast("Display name cannot be empty");
            return;
        }
        match rename_tool_display_name(&path, &next) {
            Ok(()) => {
                c.toast(&format!("Renamed display name to '{next}'"));
                c.rebuild_current_view();
            }
            Err(err) => c.toast(&format!("Rename failed: {err}")),
        }
    });
    alert.present(Some(&ctrl.window));
}

fn show_add_custom_source_dialog(ctrl: &Rc<AppController>) {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();

    let name_row = adw::EntryRow::builder().title("Display Name").build();
    let id_row = adw::EntryRow::builder().title("ID").build();
    let desc_row = adw::EntryRow::builder().title("Description").build();
    let repo_row = adw::EntryRow::builder()
        .title("Repository (`owner/repo`)")
        .build();

    let api_labels = vec![
        ProtonSourceApiKind::GithubReleases
            .display_name()
            .to_string(),
        ProtonSourceApiKind::GiteaReleases
            .display_name()
            .to_string(),
    ];
    let api_row = build_clean_combo_row("API Type", None, &api_labels, 0);

    let archive_labels = vec![
        "Auto (.tar.xz / .tar.gz)".to_string(),
        ".tar.gz".to_string(),
        ".tar.xz".to_string(),
    ];
    let archive_row = build_clean_combo_row("Archive Format", None, &archive_labels, 0);

    let id_manual = Rc::new(std::cell::Cell::new(false));
    let suppress_id = Rc::new(std::cell::Cell::new(false));
    {
        let ir = id_row.clone();
        let manual = id_manual.clone();
        let sup = suppress_id.clone();
        name_row.connect_changed(move |nr| {
            if !manual.get() {
                let slug = gamerun_core::config::sanitize_slug(&nr.text());
                sup.set(true);
                ir.set_text(&slug);
                sup.set(false);
            }
        });
    }
    {
        let manual = id_manual.clone();
        let sup = suppress_id.clone();
        id_row.connect_changed(move |_| {
            if !sup.get() {
                manual.set(true);
            }
        });
    }

    list.append(&name_row);
    list.append(&id_row);
    list.append(&desc_row);
    list.append(&api_row);
    list.append(&repo_row);
    list.append(&archive_row);

    let alert = adw::AlertDialog::builder()
        .heading("Add Custom Proton Source")
        .body("Add any Git repository that publishes Proton `.tar.gz` or `.tar.xz` releases.")
        .extra_child(&list)
        .default_response("add")
        .close_response("cancel")
        .build();
    alert.add_response("cancel", "Cancel");
    alert.add_response("add", "Add Source");
    alert.set_response_appearance("add", adw::ResponseAppearance::Suggested);

    let c = ctrl.clone();
    alert.connect_response(None, move |_, resp| {
        if resp != "add" {
            return;
        }
        let name = name_row.text().trim().to_string();
        let repo = repo_row.text().trim().to_string();
        let description = desc_row.text().trim().to_string();
        if name.is_empty() || repo.is_empty() {
            c.toast("Name and repository are required");
            return;
        }
        let api_kind = if api_row.selected() == 1 {
            ProtonSourceApiKind::GiteaReleases
        } else {
            ProtonSourceApiKind::GithubReleases
        };
        let archive_kind = match archive_row.selected() {
            1 => ProtonArchiveKind::TarGz,
            2 => ProtonArchiveKind::TarXz,
            _ => ProtonArchiveKind::Auto,
        };

        let slug = gamerun_core::config::sanitize_slug(&id_row.text());
        let id = if slug.is_empty() {
            let fallback = gamerun_core::config::sanitize_slug(&name);
            if fallback.is_empty() {
                "custom-proton".to_string()
            } else {
                fallback
            }
        } else {
            slug
        };

        let def = ProtonSourceDef {
            id: id.clone(),
            name: name.clone(),
            description,
            api_kind,
            repo,
            info_base_url: String::new(),
            archive_kind,
            cachyos_hwcaps: false,
            enabled: true,
            is_builtin: false,
        };

        {
            let mut st = c.state.borrow_mut();
            st.config
                .proton
                .custom_sources
                .retain(|s| !s.id.eq_ignore_ascii_case(&id));
            st.config.proton.custom_sources.push(def);
            st.selected_proton_source = id;
        }
        c.mark_dirty();
        c.rebuild_current_view();
        c.toast(&format!("Added source '{name}' — click Refresh Releases"));
    });
    alert.present(Some(&ctrl.window));
}

fn run_background<T, F, C>(work: F, on_done: C)
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    C: FnOnce(T) + 'static,
{
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let res = work();
        let _ = tx.send(res);
    });
    let mut cb = RefCell::new(Some(on_done));
    glib::timeout_add_local(Duration::from_millis(60), move || match rx.try_recv() {
        Ok(val) => {
            if let Some(f) = cb.get_mut().take() {
                f(val);
            }
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}
