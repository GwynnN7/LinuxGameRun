use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gamerun_core::config::{DEFAULT_PRESET_ID, DEFAULT_PRESET_NAME, OptionKind, OverrideValue};
use gamerun_core::launchers::{DiscoveredGame, LauncherKind};
use gamerun_core::resolve::{
    ResolutionSource, ResolveRequest, ResolvedHook, ResolvedOption, RuntimeContext, resolve_command,
};
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;

use crate::dialogs;
use crate::sidebar;
use crate::state::{ActiveView, AppController};
use crate::style::{
    WidePreferencesPage, build_clean_combo_row, build_env_map_expander, build_token_list_expander,
    choice_display_labels, esc, format_bytes, make_icon_label_button, make_pill,
};

use crate::views::hooks::format_hook_counts;

pub fn build(ctrl: &Rc<AppController>, game_key: &str) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let (
        discovered,
        launcher,
        raw_id,
        display_name,
        game_cfg,
        override_count,
        resolved_map,
        resolved_hook_map,
        active_preset_id,
        active_preset_cfg,
        grouped,
        ordered_hooks,
        preset_ids,
        preset_labels,
        preset_names,
        heroic_banner_dismissed,
    ) = {
        let st = ctrl.state.borrow();
        let discovered = st.find_discovered_game(game_key).cloned();
        let launcher = discovered
            .as_ref()
            .map(|g| g.launcher)
            .unwrap_or_else(|| LauncherKind::from_game_key(game_key));
        let raw_id = discovered
            .as_ref()
            .map(|g| g.raw_id.clone())
            .unwrap_or_else(|| {
                game_key
                    .split_once(':')
                    .map(|(_, id)| id.to_string())
                    .unwrap_or_else(|| game_key.to_string())
            });
        let display_name = st
            .config
            .games
            .get(game_key)
            .and_then(|g| g.name.as_deref())
            .filter(|s| !s.trim().is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| discovered.as_ref().map(|g| g.name.clone()))
            .unwrap_or_else(|| game_key.to_string());
        let game_cfg = st.config.games.get(game_key).cloned().unwrap_or_default();
        let override_count = st.game_override_count(game_key);

        let resolved = resolve_command(
            &st.config,
            &ResolveRequest {
                session_override: st.preview_session.clone(),
                game_override: Some(game_key.to_string()),
                game_cmd: vec!["%command%".to_string()],
                ..Default::default()
            },
            &RuntimeContext::from_system_env(),
        );
        let resolved_map: HashMap<String, ResolvedOption> = resolved
            .resolved_options
            .into_iter()
            .map(|ro| (ro.option_id.clone(), ro))
            .collect();
        let resolved_hook_map: HashMap<String, ResolvedHook> = resolved
            .resolved_hooks
            .into_iter()
            .map(|rh| (rh.hook_id.clone(), rh))
            .collect();
        let active_preset_id = resolved.preset_id.clone();
        let active_preset_cfg = st.config.presets.get(&active_preset_id).cloned();

        let default_name = st
            .config
            .presets
            .get(DEFAULT_PRESET_ID)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| DEFAULT_PRESET_NAME.to_string());
        let mut p_ids = vec![String::new()];
        let mut p_labels = vec![default_name];
        for id in st.config.ordered_preset_ids() {
            if id == DEFAULT_PRESET_ID {
                continue;
            }
            if let Some(p) = st.config.presets.get(&id) {
                p_ids.push(id.clone());
                p_labels.push(format!("{} ({id})", p.name));
            }
        }
        let preset_names: HashMap<String, String> = st
            .config
            .presets
            .iter()
            .map(|(id, p)| (id.clone(), p.name.clone()))
            .collect();

        (
            discovered,
            launcher,
            raw_id,
            display_name,
            game_cfg,
            override_count,
            resolved_map,
            resolved_hook_map,
            active_preset_id,
            active_preset_cfg,
            st.grouped_options(),
            st.ordered_hooks(),
            p_ids,
            p_labels,
            preset_names,
            st.heroic_banner_dismissed,
        )
    };

    // Dismissible Heroic banner
    if launcher == LauncherKind::Heroic && !heroic_banner_dismissed {
        let banner = adw::Banner::builder()
            .title("Heroic Tip: Set `gamerun` once under Settings -> Game Defaults -> Advanced -> Wrapper.")
            .button_label("Dismiss")
            .revealed(true)
            .build();
        let c = ctrl.clone();
        banner.connect_button_clicked(move |b| {
            c.state.borrow_mut().heroic_banner_dismissed = true;
            b.set_revealed(false);
        });
        root.append(&banner);
    }

    let page = WidePreferencesPage::new();

    // 1. Hero Header Card
    let hero_group = adw::PreferencesGroup::new();
    let hero_card = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    hero_card.add_css_class("card");
    hero_card.add_css_class("gamerun-hero-card");

    // Cover art or graceful symbolic fallback
    let cover_widget: gtk::Widget = if let Some(art_path) = discovered
        .as_ref()
        .and_then(|d| d.cover_art_path.as_ref())
        .filter(|p| p.is_file())
    {
        let pic = gtk::Picture::for_filename(art_path);
        pic.set_size_request(184, 86);
        pic.set_can_shrink(true);
        pic.set_content_fit(gtk::ContentFit::Cover);
        pic.set_overflow(gtk::Overflow::Hidden);
        pic.add_css_class("gamerun-cover");
        pic.set_valign(gtk::Align::Center);
        pic.upcast()
    } else {
        let fallback = gtk::Box::new(gtk::Orientation::Vertical, 0);
        fallback.set_size_request(120, 86);
        fallback.set_halign(gtk::Align::Center);
        fallback.set_valign(gtk::Align::Center);
        fallback.add_css_class("gamerun-cover-fallback");
        let icon = gtk::Image::builder()
            .icon_name("applications-games-symbolic")
            .pixel_size(40)
            .vexpand(true)
            .hexpand(true)
            .build();
        fallback.append(&icon);
        fallback.upcast()
    };
    hero_card.append(&cover_widget);

    let info_col = gtk::Box::new(gtk::Orientation::Vertical, 6);
    info_col.set_hexpand(true);
    info_col.set_valign(gtk::Align::Center);

    let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title_lbl = gtk::Label::builder()
        .label(&display_name)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["title-2"])
        .build();
    let launcher_cls = match launcher {
        LauncherKind::Steam => "gamerun-pill-steam",
        LauncherKind::Heroic => "gamerun-pill-heroic",
        LauncherKind::Custom => "gamerun-pill-custom",
    };
    title_row.append(&title_lbl);
    title_row.append(&make_pill(launcher.display_name(), Some(launcher_cls)));
    info_col.append(&title_row);

    let mut meta_parts = vec![game_key.to_string()];
    if let Some(disc) = &discovered {
        if let Some(tag) = &disc.runner_tag {
            meta_parts.push(tag.clone());
        }
        if let Some(sz) = disc.size_on_disk {
            meta_parts.push(format_bytes(sz));
        }
    }
    let meta_lbl = gtk::Label::builder()
        .label(meta_parts.join(" · "))
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    info_col.append(&meta_lbl);

    if launcher == LauncherKind::Steam
        && let Some(disc) = &discovered
    {
        let lo_str = disc
            .existing_launch_options
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("(empty)");
        let lo_lbl = gtk::Label::builder()
            .label(format!("Steam LaunchOptions: {lo_str}"))
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(if disc.has_gamerun_launch_option {
                vec!["caption", "success"]
            } else {
                vec!["caption", "dim-label"]
            })
            .build();
        info_col.append(&lo_lbl);
    }

    // Action buttons row
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_margin_top(4);

    let (copy_cmd, copy_label) = match launcher {
        LauncherKind::Steam => ("gamerun %command%".to_string(), "Copy Command"),
        LauncherKind::Heroic => ("gamerun".to_string(), "Copy `gamerun`"),
        LauncherKind::Custom => (format!("gamerun --game {game_key} --"), "Copy Command"),
    };
    let copy_btn = make_icon_label_button("edit-copy-symbolic", copy_label);
    copy_btn.set_tooltip_text(Some(&copy_cmd));
    {
        let c = ctrl.clone();
        let cmd = copy_cmd.clone();
        copy_btn.connect_clicked(move |_| {
            c.copy_to_clipboard(&cmd, "Copied launch command");
        });
    }
    actions.append(&copy_btn);

    if launcher == LauncherKind::Steam {
        let has_wrap = discovered
            .as_ref()
            .is_some_and(|d| d.has_gamerun_launch_option);
        let steam_btn = gtk::Button::builder()
            .label(if has_wrap {
                "Re-apply in Steam"
            } else {
                "Apply in Steam"
            })
            .tooltip_text("Patch Steam localconfig.vdf (requires Steam closed; creates backup)")
            .build();
        if !has_wrap {
            steam_btn.add_css_class("suggested-action");
        }
        let c = ctrl.clone();
        let app_id = raw_id.clone();
        steam_btn.connect_clicked(move |_| dialogs::apply_steam_single(&c, &app_id));
        actions.append(&steam_btn);
    }

    let is_not_installed = discovered
        .as_ref()
        .is_some_and(DiscoveredGame::is_not_installed);

    let reset_all_btn = gtk::Button::builder()
        .label("Reset Overrides")
        .sensitive(override_count > 0)
        .build();
    if override_count > 0 {
        reset_all_btn.add_css_class("destructive-action");
    }
    {
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        reset_all_btn.connect_clicked(move |_| {
            let pruned_uninstalled = {
                let mut st = c.state.borrow_mut();
                if let Some(gc) = st.config.games.get_mut(&gkey) {
                    gc.overrides.clear();
                    gc.hook_overrides.clear();
                    gc.custom_env.clear();
                    gc.custom_outer_wrappers.clear();
                    gc.custom_inner_wrappers.clear();
                    gc.custom_game_args.clear();
                }
                let pruned = prune_if_empty(&mut st.config, &gkey, launcher);
                if pruned && is_not_installed {
                    st.discovery.games.retain(|g| g.key != gkey);
                    true
                } else {
                    false
                }
            };
            c.mark_dirty();
            sidebar::rebuild_games_list(&c);
            let c2 = c.clone();
            if pruned_uninstalled {
                glib::idle_add_local_once(move || c2.navigate_to(ActiveView::Presets));
                c.toast("Cleared overrides and removed empty config");
            } else {
                glib::idle_add_local_once(move || c2.rebuild_current_view());
                c.toast("Cleared game overrides");
            }
        });
    }
    actions.append(&reset_all_btn);

    if launcher == LauncherKind::Custom {
        let del_btn = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete Custom Game")
            .css_classes(["destructive-action"])
            .build();
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        del_btn.connect_clicked(move |_| {
            let alert = adw::AlertDialog::builder()
                .heading("Delete Custom Game?")
                .body(format!(
                    "Remove '{gkey}' and all its overrides from config.toml?"
                ))
                .default_response("cancel")
                .close_response("cancel")
                .build();
            alert.add_response("cancel", "Cancel");
            alert.add_response("delete", "Delete");
            alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);

            let c_in = c.clone();
            let g_in = gkey.clone();
            alert.connect_response(None, move |_, resp| {
                if resp == "delete" {
                    c_in.state.borrow_mut().config.games.remove(&g_in);
                    c_in.mark_dirty();
                    c_in.refresh_libraries(false);
                    c_in.navigate_to(ActiveView::Presets);
                    c_in.toast(&format!("Deleted {g_in}"));
                }
            });
            alert.present(Some(&c.window));
        });
        actions.append(&del_btn);
    } else if is_not_installed {
        let remove_btn = make_icon_label_button("user-trash-symbolic", "Remove Config");
        remove_btn.add_css_class("destructive-action");
        remove_btn.set_tooltip_text(Some(
            "Remove saved configuration for this uninstalled game from config.toml",
        ));
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.clone();
        remove_btn.connect_clicked(move |_| {
            let alert = adw::AlertDialog::builder()
                .heading("Remove Saved Config?")
                .body(format!(
                    "Remove '{dname}' ({gkey}) and all its saved settings from config.toml?"
                ))
                .default_response("cancel")
                .close_response("cancel")
                .build();
            alert.add_response("cancel", "Cancel");
            alert.add_response("remove", "Remove");
            alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);

            let c_in = c.clone();
            let g_in = gkey.clone();
            let name_in = dname.clone();
            alert.connect_response(None, move |_, resp| {
                if resp == "remove" {
                    {
                        let mut st = c_in.state.borrow_mut();
                        st.config.games.remove(&g_in);
                        st.discovery.games.retain(|g| g.key != g_in);
                    }
                    c_in.mark_dirty();
                    sidebar::rebuild_games_list(&c_in);
                    c_in.navigate_to(ActiveView::Presets);
                    c_in.toast(&format!("Removed config for {name_in}"));
                }
            });
            alert.present(Some(&c.window));
        });
        actions.append(&remove_btn);
    }

    info_col.append(&actions);
    hero_card.append(&info_col);
    hero_group.add(&hero_card);
    page.add(&hero_group);

    // 2. Proton Version per-game selector (Steam & Heroic)
    if let Some(proton_group) = crate::views::proton::build_game_section(ctrl, &raw_id, launcher) {
        page.add(&proton_group);
    }

    // 3. OptiScaler & FSR4 per-game setup (above Launch Profile)
    let opti_group = crate::views::optiscaler::build_game_section(
        ctrl,
        game_key,
        &display_name,
        launcher,
        discovered.as_ref().and_then(|d| d.install_dir.as_deref()),
    );
    page.add(&opti_group);

    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    sep.set_margin_top(4);
    sep.set_margin_bottom(4);
    page.add(&sep);

    // 3. Launch Profile (flush-left parent section containing Active Preset + all option/hook/custom subsections)
    let profile_section = gtk::Box::new(gtk::Orientation::Vertical, 14);

    let profile_header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    profile_header.set_margin_top(2);
    profile_header.set_margin_bottom(2);

    let prof_text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    prof_text.set_hexpand(true);
    prof_text.set_valign(gtk::Align::Center);

    let prof_title_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let prof_title = gtk::Label::builder()
        .label("Launch Profile")
        .xalign(0.0)
        .css_classes(["title-2"])
        .build();
    let ov_pill = if override_count > 0 {
        make_pill(
            &format!(
                "{override_count} override{}",
                if override_count == 1 { "" } else { "s" }
            ),
            Some("gamerun-pill-success"),
        )
    } else {
        make_pill("Preset only", None)
    };
    prof_title_row.append(&prof_title);
    prof_title_row.append(&ov_pill);

    let prof_sub = gtk::Label::builder()
        .label("Base launch preset for this game; per-game overrides below apply on top")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["caption", "dim-label"])
        .build();
    prof_text.append(&prof_title_row);
    prof_text.append(&prof_sub);

    let cur_preset = match game_cfg.effective_preset() {
        Some(DEFAULT_PRESET_ID) | None => String::new(),
        Some(other) => other.to_string(),
    };
    let sel_p = preset_ids
        .iter()
        .position(|id| id == &cur_preset)
        .unwrap_or(0);

    let preset_picker_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    preset_picker_box.set_valign(gtk::Align::Center);
    let preset_lbl = gtk::Label::builder()
        .label("Preset")
        .css_classes(["caption", "dim-label"])
        .build();
    let p_refs: Vec<&str> = preset_labels.iter().map(String::as_str).collect();
    let preset_dd = gtk::DropDown::new(Some(gtk::StringList::new(&p_refs)), gtk::Expression::NONE);
    preset_dd.set_selected(sel_p as u32);
    preset_dd.set_tooltip_text(Some("Select base preset for this game"));
    {
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.clone();
        let ids = preset_ids.clone();
        preset_dd.connect_selected_notify(move |dd| {
            let idx = dd.selected() as usize;
            if let Some(pid) = ids.get(idx) {
                let next = if pid.is_empty() {
                    None
                } else {
                    Some(pid.clone())
                };
                {
                    let mut st = c.state.borrow_mut();
                    let cur = st
                        .config
                        .games
                        .get(&gkey)
                        .and_then(|g| g.effective_preset())
                        .map(ToOwned::to_owned);
                    if cur == next {
                        return;
                    }
                    let entry = st.config.games.entry(gkey.clone()).or_default();
                    if entry.name.is_none() && launcher != LauncherKind::Custom {
                        entry.name = Some(dname.clone());
                    }
                    entry.preset = next;
                    prune_if_empty(&mut st.config, &gkey, launcher);
                }
                c.mark_dirty();
                sidebar::rebuild_games_list(&c);
                let c2 = c.clone();
                glib::idle_add_local_once(move || c2.rebuild_current_view());
            }
        });
    }
    preset_picker_box.append(&preset_lbl);
    preset_picker_box.append(&preset_dd);

    profile_header.append(&prof_text);
    profile_header.append(&preset_picker_box);
    profile_section.append(&profile_header);

    if launcher == LauncherKind::Custom {
        let custom_meta_group = adw::PreferencesGroup::new();
        let name_row = adw::EntryRow::builder()
            .title("Display Name")
            .text(&display_name)
            .build();
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        name_row.connect_changed(move |entry| {
            let t = entry.text().trim().to_string();
            {
                let mut st = c.state.borrow_mut();
                let entry_cfg = st.config.games.entry(gkey.clone()).or_default();
                entry_cfg.name = if t.is_empty() { None } else { Some(t.clone()) };
            }
            c.mark_dirty();
            sidebar::rebuild_games_list(&c);
        });
        custom_meta_group.add(&name_row);
        profile_section.append(&custom_meta_group);
    }

    // Dynamic Options subsections grouped by `group`
    let (inherited_prov_text, inherited_prov_class): (String, Option<&'static str>) =
        if active_preset_id == DEFAULT_PRESET_ID {
            ("Default".to_string(), None)
        } else {
            let pname = preset_names
                .get(&active_preset_id)
                .map(String::as_str)
                .unwrap_or(active_preset_id.as_str());
            (format!("Preset: {pname}"), Some("gamerun-pill-accent"))
        };

    let sync_override_badges: Rc<dyn Fn()> = {
        let c = ctrl.clone();
        let gkey = game_key.to_string();
        let ov_p = ov_pill.clone();
        let reset_all = reset_all_btn.clone();
        Rc::new(move || {
            let count = c.state.borrow().game_override_count(&gkey);
            if count > 0 {
                set_pill_state(
                    &ov_p,
                    &format!("{count} override{}", if count == 1 { "" } else { "s" }),
                    Some("gamerun-pill-success"),
                );
                reset_all.set_sensitive(true);
                reset_all.add_css_class("destructive-action");
            } else {
                set_pill_state(&ov_p, "Preset only", None);
                reset_all.set_sensitive(false);
                reset_all.remove_css_class("destructive-action");
            }
            sidebar::rebuild_games_list(&c);
        })
    };

    if grouped.is_empty() {
        let empty_group = adw::PreferencesGroup::builder()
            .title("Options")
            .description("No options defined in config.toml yet. Add options under Manage Options.")
            .build();
        profile_section.append(&empty_group);
    } else {
        for (group_name, opts) in grouped {
            let group = adw::PreferencesGroup::builder()
                .title(esc(&group_name))
                .build();

            for (_, opt) in opts {
                let Some(ro) = resolved_map.get(&opt.id) else {
                    continue;
                };
                let is_overridden = game_cfg.overrides.contains_key(&opt.id);
                let inherited_val = active_preset_cfg
                    .as_ref()
                    .and_then(|p| p.overrides.get(&opt.id))
                    .cloned()
                    .unwrap_or_else(|| opt.unset_value());

                let (prov_text, prov_class) = match &ro.pre_session_source {
                    ResolutionSource::Preset(pid) if pid == DEFAULT_PRESET_ID => {
                        ("Default".to_string(), None)
                    }
                    ResolutionSource::Preset(pid) => {
                        let pname = preset_names
                            .get(pid)
                            .map(String::as_str)
                            .unwrap_or(pid.as_str());
                        (format!("Preset: {pname}"), Some("gamerun-pill-accent"))
                    }
                    ResolutionSource::GameOverride => {
                        ("Override".to_string(), Some("gamerun-pill-success"))
                    }
                    other => (other.display_label(), Some("gamerun-pill-accent")),
                };

                let mut sub_parts: Vec<String> = Vec::new();
                if let Some(desc) = opt.description.as_deref().filter(|s| !s.trim().is_empty()) {
                    sub_parts.push(desc.to_string());
                }
                if matches!(
                    ro.source,
                    ResolutionSource::SessionForce(_) | ResolutionSource::SessionRemap { .. }
                ) {
                    sub_parts.push(ro.source.display_label());
                }
                let subtitle = sub_parts.join(" · ");

                let reset_btn = gtk::Button::builder()
                    .icon_name("edit-undo-symbolic")
                    .tooltip_text("Reset override to inherited value")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .visible(is_overridden)
                    .sensitive(is_overridden)
                    .build();

                let prov_pill = make_pill(&prov_text, prov_class);
                let suppress = Rc::new(Cell::new(false));

                match opt.kind {
                    OptionKind::Toggle => {
                        let inherited_bool = inherited_val.as_bool().unwrap_or(false);
                        let row = adw::SwitchRow::builder()
                            .title(esc(&opt.name))
                            .title_lines(2)
                            .subtitle_lines(2)
                            .active(ro.pre_session_value.as_bool().unwrap_or(false))
                            .build();
                        if !subtitle.is_empty() {
                            row.set_subtitle(&esc(&subtitle));
                        }
                        row.add_suffix(&prov_pill);
                        row.add_suffix(&reset_btn);

                        {
                            let c = ctrl.clone();
                            let gkey = game_key.to_string();
                            let opt_id = opt.id.clone();
                            let row_r = row.clone();
                            let pill_r = prov_pill.clone();
                            let btn_r = reset_btn.clone();
                            let sup_r = suppress.clone();
                            let inh_txt = inherited_prov_text.clone();
                            let inh_cls = inherited_prov_class;
                            let sync = sync_override_badges.clone();
                            reset_btn.connect_clicked(move |_| {
                                {
                                    let mut st = c.state.borrow_mut();
                                    if let Some(gc) = st.config.games.get_mut(&gkey) {
                                        gc.overrides.remove(&opt_id);
                                    }
                                    prune_if_empty(&mut st.config, &gkey, launcher);
                                }
                                sup_r.set(true);
                                row_r.set_active(inherited_bool);
                                sup_r.set(false);
                                set_pill_state(&pill_r, &inh_txt, inh_cls);
                                btn_r.set_visible(false);
                                btn_r.set_sensitive(false);
                                c.mark_dirty();
                                sync();
                            });
                        }

                        let c = ctrl.clone();
                        let gkey = game_key.to_string();
                        let dname = display_name.clone();
                        let opt_id = opt.id.clone();
                        let pill_t = prov_pill.clone();
                        let btn_t = reset_btn.clone();
                        let sup_t = suppress.clone();
                        let inh_txt = inherited_prov_text.clone();
                        let inh_cls = inherited_prov_class;
                        let sync = sync_override_badges.clone();
                        row.connect_active_notify(move |sw| {
                            if sup_t.get() {
                                return;
                            }
                            let is_active = sw.is_active();
                            let matches_inherited = is_active == inherited_bool;
                            {
                                let mut st = c.state.borrow_mut();
                                if matches_inherited {
                                    if let Some(gc) = st.config.games.get_mut(&gkey) {
                                        gc.overrides.remove(&opt_id);
                                    }
                                    prune_if_empty(&mut st.config, &gkey, launcher);
                                } else {
                                    let entry = st.config.games.entry(gkey.clone()).or_default();
                                    if entry.name.is_none() && launcher != LauncherKind::Custom {
                                        entry.name = Some(dname.clone());
                                    }
                                    entry
                                        .overrides
                                        .insert(opt_id.clone(), OverrideValue::Bool(is_active));
                                }
                            }
                            if matches_inherited {
                                set_pill_state(&pill_t, &inh_txt, inh_cls);
                                btn_t.set_visible(false);
                                btn_t.set_sensitive(false);
                            } else {
                                set_pill_state(&pill_t, "Override", Some("gamerun-pill-success"));
                                btn_t.set_visible(true);
                                btn_t.set_sensitive(true);
                            }
                            c.mark_dirty();
                            sync();
                        });
                        group.add(&row);
                    }
                    OptionKind::Choice => {
                        let choice_ids: Vec<String> =
                            opt.choices.iter().map(|c| c.id.clone()).collect();
                        let choice_labels = choice_display_labels(&opt.choices);
                        let inherited_choice = inherited_val.as_choice().unwrap_or("").to_string();
                        let inherited_sel = choice_ids
                            .iter()
                            .position(|id| id == &inherited_choice)
                            .unwrap_or(0) as u32;
                        let cur = ro.pre_session_value.as_choice().unwrap_or("");
                        let sel = choice_ids.iter().position(|id| id == cur).unwrap_or(0);
                        let row = build_clean_combo_row(
                            &opt.name,
                            Some(&subtitle),
                            &choice_labels,
                            sel as u32,
                        );
                        row.add_suffix(&prov_pill);
                        row.add_suffix(&reset_btn);

                        {
                            let c = ctrl.clone();
                            let gkey = game_key.to_string();
                            let opt_id = opt.id.clone();
                            let row_r = row.clone();
                            let pill_r = prov_pill.clone();
                            let btn_r = reset_btn.clone();
                            let sup_r = suppress.clone();
                            let inh_txt = inherited_prov_text.clone();
                            let inh_cls = inherited_prov_class;
                            let sync = sync_override_badges.clone();
                            reset_btn.connect_clicked(move |_| {
                                {
                                    let mut st = c.state.borrow_mut();
                                    if let Some(gc) = st.config.games.get_mut(&gkey) {
                                        gc.overrides.remove(&opt_id);
                                    }
                                    prune_if_empty(&mut st.config, &gkey, launcher);
                                }
                                sup_r.set(true);
                                row_r.set_selected(inherited_sel);
                                sup_r.set(false);
                                set_pill_state(&pill_r, &inh_txt, inh_cls);
                                btn_r.set_visible(false);
                                btn_r.set_sensitive(false);
                                c.mark_dirty();
                                sync();
                            });
                        }

                        let c = ctrl.clone();
                        let gkey = game_key.to_string();
                        let dname = display_name.clone();
                        let opt_id = opt.id.clone();
                        let pill_t = prov_pill.clone();
                        let btn_t = reset_btn.clone();
                        let sup_t = suppress.clone();
                        let inh_txt = inherited_prov_text.clone();
                        let inh_cls = inherited_prov_class;
                        let sync = sync_override_badges.clone();
                        row.connect_selected_notify(move |combo| {
                            if sup_t.get() {
                                return;
                            }
                            let idx = combo.selected() as usize;
                            if let Some(cid) = choice_ids.get(idx) {
                                let matches_inherited = cid == &inherited_choice;
                                {
                                    let mut st = c.state.borrow_mut();
                                    if matches_inherited {
                                        if let Some(gc) = st.config.games.get_mut(&gkey) {
                                            gc.overrides.remove(&opt_id);
                                        }
                                        prune_if_empty(&mut st.config, &gkey, launcher);
                                    } else {
                                        let entry =
                                            st.config.games.entry(gkey.clone()).or_default();
                                        if entry.name.is_none() && launcher != LauncherKind::Custom
                                        {
                                            entry.name = Some(dname.clone());
                                        }
                                        entry.overrides.insert(
                                            opt_id.clone(),
                                            OverrideValue::Choice(cid.clone()),
                                        );
                                    }
                                }
                                if matches_inherited {
                                    set_pill_state(&pill_t, &inh_txt, inh_cls);
                                    btn_t.set_visible(false);
                                    btn_t.set_sensitive(false);
                                } else {
                                    set_pill_state(
                                        &pill_t,
                                        "Override",
                                        Some("gamerun-pill-success"),
                                    );
                                    btn_t.set_visible(true);
                                    btn_t.set_sensitive(true);
                                }
                                c.mark_dirty();
                                sync();
                            }
                        });
                        group.add(&row);
                    }
                }
            }

            profile_section.append(&group);
        }
    }

    // Lifecycle Hooks subsection (inherited from active preset, overridable per game)
    if !ordered_hooks.is_empty() {
        let hooks_group = adw::PreferencesGroup::builder()
            .title("Lifecycle Hooks")
            .description("Inherited from the active preset; toggle to override.")
            .build();

        for (_, hook) in &ordered_hooks {
            let Some(rh) = resolved_hook_map.get(&hook.id) else {
                continue;
            };
            let is_overridden = game_cfg.hook_overrides.contains_key(&hook.id);
            let inherited_enabled = active_preset_cfg
                .as_ref()
                .is_some_and(|p| p.is_hook_enabled(&hook.id));

            let (prov_text, prov_class) = match &rh.pre_session_source {
                ResolutionSource::Preset(pid) if pid == DEFAULT_PRESET_ID => {
                    ("Default".to_string(), None)
                }
                ResolutionSource::Preset(pid) => {
                    let pname = preset_names
                        .get(pid)
                        .map(String::as_str)
                        .unwrap_or(pid.as_str());
                    (format!("Preset: {pname}"), Some("gamerun-pill-accent"))
                }
                ResolutionSource::GameOverride => {
                    ("Override".to_string(), Some("gamerun-pill-success"))
                }
                other => (other.display_label(), Some("gamerun-pill-accent")),
            };

            let mut sub_parts = Vec::new();
            if let Some(desc) = hook.description.as_deref().filter(|s| !s.trim().is_empty()) {
                sub_parts.push(desc.to_string());
            }
            sub_parts.push(format_hook_counts(hook));
            if matches!(rh.source, ResolutionSource::SessionForce(_)) {
                sub_parts.push(rh.source.display_label());
            }
            let subtitle = sub_parts.join(" · ");

            let reset_btn = gtk::Button::builder()
                .icon_name("edit-undo-symbolic")
                .tooltip_text("Reset hook override to preset value")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .visible(is_overridden)
                .sensitive(is_overridden)
                .build();

            let prov_pill = make_pill(&prov_text, prov_class);
            let suppress = Rc::new(Cell::new(false));

            let row = adw::SwitchRow::builder()
                .title(esc(&hook.name))
                .subtitle(esc(&subtitle))
                .title_lines(2)
                .subtitle_lines(2)
                .active(rh.pre_session_enabled)
                .build();
            row.add_suffix(&prov_pill);
            row.add_suffix(&reset_btn);

            {
                let c = ctrl.clone();
                let gkey = game_key.to_string();
                let hid = hook.id.clone();
                let row_r = row.clone();
                let pill_r = prov_pill.clone();
                let btn_r = reset_btn.clone();
                let sup_r = suppress.clone();
                let inh_txt = inherited_prov_text.clone();
                let inh_cls = inherited_prov_class;
                let sync = sync_override_badges.clone();
                reset_btn.connect_clicked(move |_| {
                    {
                        let mut st = c.state.borrow_mut();
                        if let Some(gc) = st.config.games.get_mut(&gkey) {
                            gc.hook_overrides.remove(&hid);
                        }
                        prune_if_empty(&mut st.config, &gkey, launcher);
                    }
                    sup_r.set(true);
                    row_r.set_active(inherited_enabled);
                    sup_r.set(false);
                    set_pill_state(&pill_r, &inh_txt, inh_cls);
                    btn_r.set_visible(false);
                    btn_r.set_sensitive(false);
                    c.mark_dirty();
                    sync();
                });
            }

            let c = ctrl.clone();
            let gkey = game_key.to_string();
            let dname = display_name.clone();
            let hid = hook.id.clone();
            let pill_t = prov_pill.clone();
            let btn_t = reset_btn.clone();
            let sup_t = suppress.clone();
            let inh_txt = inherited_prov_text.clone();
            let inh_cls = inherited_prov_class;
            let sync = sync_override_badges.clone();
            row.connect_active_notify(move |sw| {
                if sup_t.get() {
                    return;
                }
                let enabled = sw.is_active();
                let matches_inherited = enabled == inherited_enabled;
                {
                    let mut st = c.state.borrow_mut();
                    if matches_inherited {
                        if let Some(gc) = st.config.games.get_mut(&gkey) {
                            gc.hook_overrides.remove(&hid);
                        }
                        prune_if_empty(&mut st.config, &gkey, launcher);
                    } else {
                        let entry = st.config.games.entry(gkey.clone()).or_default();
                        if entry.name.is_none() && launcher != LauncherKind::Custom {
                            entry.name = Some(dname.clone());
                        }
                        entry.hook_overrides.insert(hid.clone(), enabled);
                    }
                }
                if matches_inherited {
                    set_pill_state(&pill_t, &inh_txt, inh_cls);
                    btn_t.set_visible(false);
                    btn_t.set_sensitive(false);
                } else {
                    set_pill_state(&pill_t, "Override", Some("gamerun-pill-success"));
                    btn_t.set_visible(true);
                    btn_t.set_sensitive(true);
                }
                c.mark_dirty();
                sync();
            });
            hooks_group.add(&row);
        }

        profile_section.append(&hooks_group);
    }

    // Custom Additions subsection (env + outer/inner wrappers + game args)
    let custom_group = adw::PreferencesGroup::builder()
        .title("Custom Additions")
        .description("Extra per-game environment variables, wrappers, and arguments.")
        .build();

    {
        let c1 = ctrl.clone();
        let c2 = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.clone();
        custom_group.add(&build_env_map_expander(
            "Custom Environment Variables",
            "Merged after option and preset variables",
            &game_cfg.custom_env,
            Rc::new(move |new_map| {
                {
                    let mut st = c1.state.borrow_mut();
                    let entry = st.config.games.entry(gkey.clone()).or_default();
                    if entry.name.is_none() && launcher != LauncherKind::Custom {
                        entry.name = Some(dname.clone());
                    }
                    entry.custom_env = new_map;
                    prune_if_empty(&mut st.config, &gkey, launcher);
                }
                c1.mark_dirty();
                sidebar::rebuild_games_list(&c1);
            }),
            Rc::new(move || c2.rebuild_current_view()),
        ));
    }

    {
        let c1 = ctrl.clone();
        let c2 = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.clone();
        custom_group.add(&build_token_list_expander(
            "Custom Outer Wrappers",
            "Runs before environment variables",
            "wrapper-bin",
            &game_cfg.custom_outer_wrappers,
            Rc::new(move |tokens| {
                {
                    let mut st = c1.state.borrow_mut();
                    let entry = st.config.games.entry(gkey.clone()).or_default();
                    if entry.name.is_none() && launcher != LauncherKind::Custom {
                        entry.name = Some(dname.clone());
                    }
                    entry.custom_outer_wrappers = tokens;
                    prune_if_empty(&mut st.config, &gkey, launcher);
                }
                c1.mark_dirty();
                sidebar::rebuild_games_list(&c1);
            }),
            Rc::new(move || c2.rebuild_current_view()),
        ));
    }

    {
        let c1 = ctrl.clone();
        let c2 = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.clone();
        custom_group.add(&build_token_list_expander(
            "Custom Inner Wrappers",
            "Runs before the game command",
            "inner-wrapper",
            &game_cfg.custom_inner_wrappers,
            Rc::new(move |tokens| {
                {
                    let mut st = c1.state.borrow_mut();
                    let entry = st.config.games.entry(gkey.clone()).or_default();
                    if entry.name.is_none() && launcher != LauncherKind::Custom {
                        entry.name = Some(dname.clone());
                    }
                    entry.custom_inner_wrappers = tokens;
                    prune_if_empty(&mut st.config, &gkey, launcher);
                }
                c1.mark_dirty();
                sidebar::rebuild_games_list(&c1);
            }),
            Rc::new(move || c2.rebuild_current_view()),
        ));
    }

    {
        let c1 = ctrl.clone();
        let c2 = ctrl.clone();
        let gkey = game_key.to_string();
        let dname = display_name.clone();
        custom_group.add(&build_token_list_expander(
            "Custom Game Arguments",
            "Appended after %command%",
            "--fullscreen",
            &game_cfg.custom_game_args,
            Rc::new(move |tokens| {
                {
                    let mut st = c1.state.borrow_mut();
                    let entry = st.config.games.entry(gkey.clone()).or_default();
                    if entry.name.is_none() && launcher != LauncherKind::Custom {
                        entry.name = Some(dname.clone());
                    }
                    entry.custom_game_args = tokens;
                    prune_if_empty(&mut st.config, &gkey, launcher);
                }
                c1.mark_dirty();
                sidebar::rebuild_games_list(&c1);
            }),
            Rc::new(move || c2.rebuild_current_view()),
        ));
    }

    profile_section.append(&custom_group);
    page.add(&profile_section);

    root.append(&page.upcast());
    root.upcast()
}

fn set_pill_state(pill: &gtk::Label, text: &str, extra_class: Option<&str>) {
    pill.set_label(text);
    pill.remove_css_class("gamerun-pill-accent");
    pill.remove_css_class("gamerun-pill-success");
    pill.remove_css_class("gamerun-pill-warning");
    if let Some(cls) = extra_class {
        pill.add_css_class(cls);
    }
}

fn prune_if_empty(
    config: &mut gamerun_core::Config,
    game_key: &str,
    launcher: LauncherKind,
) -> bool {
    if launcher != LauncherKind::Custom {
        return config.prune_empty_game(game_key);
    }
    false
}
