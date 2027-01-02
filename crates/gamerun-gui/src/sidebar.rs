use std::rc::Rc;

use gamerun_core::launchers::LauncherKind;
use gamerun_core::optiscaler::catalog::format_fsr4_display_label;
use gamerun_core::optiscaler::install::load_manifest;
use gamerun_core::optiscaler::optiscaler_state_root;
use gtk::prelude::*;
use gtk::{gdk_pixbuf, pango};
use gtk4 as gtk;
use libadwaita as adw;

use crate::dialogs;
use crate::state::{ActiveView, AppController, LauncherFilterChip};
use crate::style::make_pill;

pub struct SidebarWidgets {
    pub page: adw::NavigationPage,
    pub nav_list: gtk::ListBox,
    pub games_list: gtk::ListBox,
    pub steam_tools_box: gtk::Box,
    pub search_entry: gtk::SearchEntry,
    pub refresh_btn: gtk::Button,
    pub add_custom_btn: gtk::Button,
    pub filter_all: gtk::ToggleButton,
    pub filter_steam: gtk::ToggleButton,
    pub filter_heroic: gtk::ToggleButton,
    pub filter_custom: gtk::ToggleButton,
    pub filter_overrides: gtk::ToggleButton,
    pub hide_tools_btn: gtk::ToggleButton,
}

pub fn create_sidebar() -> SidebarWidgets {
    let toolbar_view = adw::ToolbarView::new();

    let header = adw::HeaderBar::builder()
        .show_end_title_buttons(false)
        .title_widget(&adw::WindowTitle::new("LinuxGameRun", ""))
        .build();

    let refresh_btn = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Refresh Libraries (Ctrl+R)")
        .build();
    let add_custom_btn = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add Custom Game")
        .build();
    header.pack_start(&refresh_btn);
    header.pack_end(&add_custom_btn);
    toolbar_view.add_top_bar(&header);

    let root_box = gtk::Box::new(gtk::Orientation::Vertical, 0);

    // Top Navigation section
    let nav_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();

    for (icon, title) in [
        ("starred-symbolic", "Presets"),
        ("preferences-other-symbolic", "Manage Options"),
        ("system-run-symbolic", "Manage Hooks"),
        ("video-display-symbolic", "Session Rules"),
        ("applications-graphics-symbolic", "OptiScaler"),
        ("applications-system-symbolic", "Proton Versions"),
    ] {
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row_box.set_margin_top(6);
        row_box.set_margin_bottom(6);
        row_box.set_margin_start(6);
        row_box.set_margin_end(6);

        let img = gtk::Image::from_icon_name(icon);
        let lbl = gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .hexpand(true)
            .build();
        row_box.append(&img);
        row_box.append(&lbl);

        let row = gtk::ListBoxRow::builder().child(&row_box).build();
        nav_list.append(&row);
    }
    root_box.append(&nav_list);

    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    sep.set_margin_top(6);
    sep.set_margin_bottom(6);
    root_box.append(&sep);

    // Library header + controls
    let lib_controls = gtk::Box::new(gtk::Orientation::Vertical, 6);
    lib_controls.set_margin_start(10);
    lib_controls.set_margin_end(10);
    lib_controls.set_margin_bottom(6);

    let lib_header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let lib_title = gtk::Label::builder()
        .label("LIBRARY")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["gamerun-sidebar-title"])
        .build();
    let hide_tools_btn = gtk::ToggleButton::builder()
        .icon_name("applications-utilities-symbolic")
        .active(true)
        .tooltip_text("Hide non-games (Steam tools, runtimes, soundtracks)")
        .css_classes(["flat", "gamerun-filter-btn"])
        .build();
    lib_header.append(&lib_title);
    lib_header.append(&hide_tools_btn);
    lib_controls.append(&lib_header);

    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text("Filter games...")
        .hexpand(true)
        .build();
    lib_controls.append(&search_entry);

    // Compact launcher filter bar
    let filter_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let linked = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    linked.add_css_class("linked");
    linked.set_hexpand(true);

    let filter_all = gtk::ToggleButton::builder()
        .label("All")
        .active(true)
        .hexpand(true)
        .css_classes(["gamerun-filter-btn"])
        .build();
    let filter_steam = gtk::ToggleButton::builder()
        .label("Steam")
        .group(&filter_all)
        .hexpand(true)
        .css_classes(["gamerun-filter-btn"])
        .build();
    let filter_heroic = gtk::ToggleButton::builder()
        .label("Heroic")
        .group(&filter_all)
        .hexpand(true)
        .css_classes(["gamerun-filter-btn"])
        .build();
    let filter_custom = gtk::ToggleButton::builder()
        .label("Custom")
        .group(&filter_all)
        .hexpand(true)
        .css_classes(["gamerun-filter-btn"])
        .build();

    linked.append(&filter_all);
    linked.append(&filter_steam);
    linked.append(&filter_heroic);
    linked.append(&filter_custom);

    let filter_overrides = gtk::ToggleButton::builder()
        .icon_name("funnel-symbolic")
        .tooltip_text("Overrides Only")
        .css_classes(["gamerun-filter-btn"])
        .build();

    filter_row.append(&linked);
    filter_row.append(&filter_overrides);
    lib_controls.append(&filter_row);

    // Dynamic Steam tools strip (Steam user selector + bulk apply when Steam detected)
    let steam_tools_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    steam_tools_box.set_visible(false);
    lib_controls.append(&steam_tools_box);

    root_box.append(&lib_controls);

    // Scrollable game list
    let games_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&games_list)
        .build();
    root_box.append(&scroll);

    toolbar_view.set_content(Some(&root_box));

    let page = adw::NavigationPage::builder()
        .title("LinuxGameRun")
        .child(&toolbar_view)
        .build();

    SidebarWidgets {
        page,
        nav_list,
        games_list,
        steam_tools_box,
        search_entry,
        refresh_btn,
        add_custom_btn,
        filter_all,
        filter_steam,
        filter_heroic,
        filter_custom,
        filter_overrides,
        hide_tools_btn,
    }
}

pub fn wire_sidebar_signals(ctrl: &Rc<AppController>, w: &SidebarWidgets) {
    // Nav list selection
    let c = ctrl.clone();
    w.nav_list.connect_row_selected(move |_, row| {
        if c.suppress_sidebar_select.get() {
            return;
        }
        let Some(row) = row else { return };
        let view = match row.index() {
            0 => ActiveView::Presets,
            1 => ActiveView::ManageOptions,
            2 => ActiveView::LifecycleHooks,
            3 => ActiveView::SessionRules,
            4 => ActiveView::OptiScaler,
            5 => ActiveView::Proton,
            _ => return,
        };
        c.navigate_to(view);
    });

    // Game list selection
    let c = ctrl.clone();
    w.games_list.connect_row_selected(move |_, row| {
        if c.suppress_sidebar_select.get() {
            return;
        }
        let Some(row) = row else { return };
        let key = row.widget_name().to_string();
        if key.is_empty() || key == "__empty__" {
            return;
        }
        c.navigate_to(ActiveView::Game(key));
    });

    // Refresh & Add Custom Game
    let c = ctrl.clone();
    w.refresh_btn
        .connect_clicked(move |_| c.refresh_libraries(true));

    let c = ctrl.clone();
    w.add_custom_btn
        .connect_clicked(move |_| dialogs::show_add_custom_game_dialog(&c));

    // Search entry
    let c = ctrl.clone();
    w.search_entry.connect_search_changed(move |entry| {
        c.state.borrow_mut().search_query = entry.text().to_string();
        rebuild_games_list(&c);
    });

    // Launcher filter buttons
    for (btn, chip) in [
        (&w.filter_all, LauncherFilterChip::All),
        (&w.filter_steam, LauncherFilterChip::Steam),
        (&w.filter_heroic, LauncherFilterChip::Heroic),
        (&w.filter_custom, LauncherFilterChip::Custom),
    ] {
        let c = ctrl.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                c.state.borrow_mut().launcher_filter = chip;
                rebuild_games_list(&c);
            }
        });
    }

    // Overrides Only toggle
    let c = ctrl.clone();
    w.filter_overrides.connect_toggled(move |b| {
        c.state.borrow_mut().overrides_only = b.is_active();
        rebuild_games_list(&c);
    });

    // Hide Steam tools toggle
    let c = ctrl.clone();
    w.hide_tools_btn.connect_toggled(move |b| {
        c.state.borrow_mut().hide_steam_tools = b.is_active();
        rebuild_games_list(&c);
    });
}

pub fn rebuild_steam_toolbar(ctrl: &Rc<AppController>) {
    let container = &ctrl.sidebar_steam_tools_box;
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }

    let (has_steam, user_ids, selected_uid) = {
        let st = ctrl.state.borrow();
        (
            st.discovery.steam_root.is_some(),
            st.discovery.steam_user_ids.clone(),
            st.discovery.selected_steam_user_id.clone(),
        )
    };

    if !has_steam {
        container.set_visible(false);
        return;
    }

    container.set_visible(true);

    if user_ids.len() > 1 {
        let str_refs: Vec<&str> = user_ids.iter().map(String::as_str).collect();
        let model = gtk::StringList::new(&str_refs);
        let dropdown = gtk::DropDown::new(Some(model), gtk::Expression::NONE);
        dropdown.set_tooltip_text(Some("Steam User ID"));
        if let Some(sel) = selected_uid.as_deref()
            && let Some(pos) = user_ids.iter().position(|u| u == sel)
        {
            dropdown.set_selected(pos as u32);
        }
        let c = ctrl.clone();
        let uids = user_ids.clone();
        dropdown.connect_selected_notify(move |dd| {
            let idx = dd.selected() as usize;
            if let Some(uid) = uids.get(idx).cloned() {
                let changed = c.state.borrow().discovery.selected_steam_user_id.as_deref()
                    != Some(uid.as_str());
                if changed {
                    c.state.borrow_mut().discovery.selected_steam_user_id = Some(uid);
                    c.refresh_libraries(false);
                }
            }
        });
        container.append(&dropdown);
    }

    let bulk_btn = gtk::Button::builder()
        .label("Apply to Steam")
        .tooltip_text("Set `gamerun %command%` for all unconfigured Steam games")
        .hexpand(true)
        .css_classes(["flat", "gamerun-filter-btn"])
        .build();
    let c = ctrl.clone();
    bulk_btn.connect_clicked(move |_| dialogs::show_steam_bulk_apply_dialog(&c));
    container.append(&bulk_btn);
}

pub fn rebuild_games_list(ctrl: &Rc<AppController>) {
    ctrl.suppress_sidebar_select.set(true);
    let list = &ctrl.sidebar_games_list;
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    let (games, active_game_key) = {
        let st = ctrl.state.borrow();
        let query = st.search_query.trim().to_ascii_lowercase();
        let filtered: Vec<_> = st
            .discovery
            .games
            .iter()
            .filter(|g| !(g.is_not_installed() && !st.config.games.contains_key(&g.key)))
            .filter(|g| !(st.hide_steam_tools && g.is_tool))
            .filter(|g| match st.launcher_filter {
                LauncherFilterChip::All => true,
                LauncherFilterChip::Steam => g.launcher == LauncherKind::Steam,
                LauncherFilterChip::Heroic => g.launcher == LauncherKind::Heroic,
                LauncherFilterChip::Custom => g.launcher == LauncherKind::Custom,
            })
            .filter(|g| !st.overrides_only || st.game_override_count(&g.key) > 0)
            .filter(|g| {
                query.is_empty()
                    || g.name.to_ascii_lowercase().contains(&query)
                    || g.key.to_ascii_lowercase().contains(&query)
            })
            .map(|g| {
                let ov = st.game_override_count(&g.key);
                let preset_name = st
                    .config
                    .games
                    .get(&g.key)
                    .and_then(|gc| gc.effective_preset())
                    .map(|pid| {
                        st.config
                            .presets
                            .get(pid)
                            .map(|p| p.name.clone())
                            .unwrap_or_else(|| pid.to_string())
                    });
                (g.clone(), ov, preset_name)
            })
            .collect();

        let active = match &st.active_view {
            ActiveView::Game(k) => Some(k.clone()),
            _ => None,
        };
        (filtered, active)
    };

    if games.is_empty() {
        let lbl = gtk::Label::builder()
            .label("No matching games")
            .margin_top(16)
            .margin_bottom(16)
            .css_classes(["dim-label"])
            .build();
        let row = gtk::ListBoxRow::builder()
            .name("__empty__")
            .activatable(false)
            .selectable(false)
            .child(&lbl)
            .build();
        list.append(&row);
        ctrl.suppress_sidebar_select.set(false);
        return;
    }

    const THUMB_W: i32 = 60;
    const THUMB_H: i32 = 34;

    let state_root = optiscaler_state_root();
    for (game, ov_count, preset_name) in games {
        let outer = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        outer.set_margin_top(5);
        outer.set_margin_bottom(5);
        outer.set_margin_start(6);
        outer.set_margin_end(6);

        // Fixed 60x34 HiDPI cover-cropped thumbnail (guarantees every row aligns identically)
        let thumb_widget: gtk::Widget =
            if let Some(art_path) = game.cover_art_path.as_ref().filter(|p| p.is_file()) {
                let pixbuf = {
                    let mut st = ctrl.state.borrow_mut();
                    if let Some(pb) = st.cover_pixbufs.get(art_path) {
                        Some(pb.clone())
                    } else if let Some(pb) =
                        load_cover_cropped_pixbuf(art_path, THUMB_W * 2, THUMB_H * 2)
                    {
                        st.cover_pixbufs.insert(art_path.clone(), pb.clone());
                        Some(pb)
                    } else {
                        None
                    }
                };
                if let Some(pb) = pixbuf {
                    let da = gtk::DrawingArea::new();
                    da.set_content_width(THUMB_W);
                    da.set_content_height(THUMB_H);
                    da.set_halign(gtk::Align::Center);
                    da.set_valign(gtk::Align::Center);
                    da.set_hexpand(false);
                    da.set_vexpand(false);
                    da.set_overflow(gtk::Overflow::Hidden);
                    da.add_css_class("gamerun-sidebar-thumb");
                    let pb_w = pb.width().max(1) as f64;
                    let pb_h = pb.height().max(1) as f64;
                    da.set_draw_func(move |_, cr, w, h| {
                        cr.save().ok();
                        cr.scale(w as f64 / pb_w, h as f64 / pb_h);
                        cr.set_source_pixbuf(&pb, 0.0, 0.0);
                        let _ = cr.paint();
                        cr.restore().ok();
                    });
                    da.upcast()
                } else {
                    make_sidebar_thumb_fallback(THUMB_W, THUMB_H)
                }
            } else {
                make_sidebar_thumb_fallback(THUMB_W, THUMB_H)
            };
        outer.append(&thumb_widget);

        let text_col = gtk::Box::new(gtk::Orientation::Vertical, 3);
        text_col.set_hexpand(true);
        text_col.set_valign(gtk::Align::Center);

        let title_lbl = gtk::Label::builder()
            .label(&game.name)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .css_classes(["gamerun-game-title"])
            .build();

        let sub_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        let launcher_class = match game.launcher {
            LauncherKind::Steam => "gamerun-pill-steam",
            LauncherKind::Heroic => "gamerun-pill-heroic",
            LauncherKind::Custom => "gamerun-pill-custom",
        };
        let launcher_text = match &game.runner_tag {
            Some(tag) => format!("{} · {tag}", game.launcher.display_name()),
            None => game.launcher.display_name().to_string(),
        };
        sub_row.append(&make_pill(&launcher_text, Some(launcher_class)));

        if let Some(ref pname) = preset_name {
            let preset_pill = make_pill(pname, Some("gamerun-pill-custom"));
            preset_pill.set_ellipsize(pango::EllipsizeMode::End);
            preset_pill.set_max_width_chars(14);
            preset_pill.set_tooltip_text(Some(&format!("Preset: {pname}")));
            sub_row.append(&preset_pill);
        }

        if let Some(manifest) = load_manifest(&state_root, &game.key) {
            let opti_pill = make_pill("OptiScaler", Some("gamerun-pill-success"));
            let mut tip_parts = Vec::new();
            if let Some(v) = manifest.optiscaler_version {
                tip_parts.push(format!("OptiScaler {v}"));
            }
            if let Some(f) = manifest.fsr4_version {
                tip_parts.push(format_fsr4_display_label(&f));
            }
            if let Some(d) = manifest.injection_dll {
                tip_parts.push(d);
            }
            let tip = if tip_parts.is_empty() {
                "OptiScaler installed".to_string()
            } else {
                format!("OptiScaler installed: {}", tip_parts.join(" · "))
            };
            opti_pill.set_tooltip_text(Some(&tip));
            sub_row.append(&opti_pill);
        }

        if ov_count > 0 {
            sub_row.append(&make_pill(
                &format!("{ov_count}"),
                Some("gamerun-pill-accent"),
            ));
        }

        text_col.append(&title_lbl);
        text_col.append(&sub_row);
        outer.append(&text_col);

        if game.launcher == LauncherKind::Steam && game.has_gamerun_launch_option {
            let check = gtk::Image::builder()
                .icon_name("emblem-ok-symbolic")
                .tooltip_text("Steam LaunchOptions configured with gamerun")
                .css_classes(["success"])
                .valign(gtk::Align::Center)
                .build();
            outer.append(&check);
        }

        let row = gtk::ListBoxRow::builder()
            .name(&game.key)
            .child(&outer)
            .build();
        list.append(&row);

        if active_game_key.as_deref() == Some(game.key.as_str()) {
            list.select_row(Some(&row));
        }
    }

    ctrl.suppress_sidebar_select.set(false);
}

fn load_cover_cropped_pixbuf(
    path: &std::path::Path,
    target_w: i32,
    target_h: i32,
) -> Option<gdk_pixbuf::Pixbuf> {
    let src = gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let sw = src.width() as f64;
    let sh = src.height() as f64;
    if sw <= 0.0 || sh <= 0.0 {
        return None;
    }
    let tw = target_w as f64;
    let th = target_h as f64;
    let scale = (tw / sw).max(th / sh);
    let scaled_w = (sw * scale).round().max(tw) as i32;
    let scaled_h = (sh * scale).round().max(th) as i32;
    let scaled = src.scale_simple(scaled_w, scaled_h, gdk_pixbuf::InterpType::Bilinear)?;
    let x = ((scaled_w - target_w) / 2).max(0);
    let y = ((scaled_h - target_h) / 2).max(0);
    Some(scaled.new_subpixbuf(x, y, target_w, target_h))
}

fn make_sidebar_thumb_fallback(w: i32, h: i32) -> gtk::Widget {
    let box_w = gtk::Box::new(gtk::Orientation::Vertical, 0);
    box_w.set_size_request(w, h);
    box_w.set_halign(gtk::Align::Center);
    box_w.set_valign(gtk::Align::Center);
    box_w.set_hexpand(false);
    box_w.set_vexpand(false);
    box_w.add_css_class("gamerun-sidebar-thumb-fallback");
    let icon = gtk::Image::builder()
        .icon_name("applications-games-symbolic")
        .pixel_size(16)
        .vexpand(true)
        .hexpand(true)
        .build();
    box_w.append(&icon);
    box_w.upcast()
}
