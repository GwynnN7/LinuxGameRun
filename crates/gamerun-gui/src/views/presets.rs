use std::rc::Rc;

use adw::prelude::*;
use gamerun_core::config::{
    DEFAULT_PRESET_ID, OptionKind, OverrideValue, PresetConfig, sanitize_slug,
};
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;

use crate::sidebar;
use crate::state::{ActiveView, AppController};
use crate::style::{
    WidePreferencesPage, build_clean_combo_row, build_env_map_expander, build_token_list_expander,
    choice_display_labels, esc, make_icon_label_button, make_pill,
};
use crate::views::hooks::format_hook_counts;

pub fn build(ctrl: &Rc<AppController>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let (presets_list, selected_id, selected_preset, grouped, ordered_hooks) = {
        let mut st = ctrl.state.borrow_mut();
        st.config.ensure_default_preset();
        if st
            .selected_preset_id
            .as_deref()
            .is_none_or(|id| !st.config.presets.contains_key(id))
        {
            st.selected_preset_id = Some(DEFAULT_PRESET_ID.to_string());
        }
        let ordered_ids = st.config.ordered_preset_ids();
        let list: Vec<(String, String)> = ordered_ids
            .into_iter()
            .filter_map(|id| {
                st.config
                    .presets
                    .get(&id)
                    .map(|p| (id, p.name.clone()))
            })
            .collect();
        let sel_id = st
            .selected_preset_id
            .clone()
            .unwrap_or_else(|| DEFAULT_PRESET_ID.to_string());
        let sel_p = st.config.presets.get(&sel_id).cloned();
        (
            list,
            sel_id,
            sel_p,
            st.grouped_options(),
            st.ordered_hooks(),
        )
    };

    // 1. Pinned Top Profile Switcher Bar (stays visible while scrolling!)
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    bar.add_css_class("gamerun-preset-bar");

    let tabs_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    tabs_box.set_valign(gtk::Align::Center);

    for (pid, pname) in &presets_list {
        let is_selected = pid == &selected_id;
        let is_default = pid == DEFAULT_PRESET_ID;

        let tab_content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        if is_default {
            let star = gtk::Image::builder()
                .icon_name("starred-symbolic")
                .pixel_size(14)
                .build();
            tab_content.append(&star);
        }
        let lbl = gtk::Label::new(Some(pname));
        tab_content.append(&lbl);

        let btn = gtk::Button::builder()
            .child(&tab_content)
            .css_classes(if is_selected {
                vec!["flat", "gamerun-preset-tab", "gamerun-preset-tab-active"]
            } else {
                vec!["flat", "gamerun-preset-tab"]
            })
            .tooltip_text(if is_default {
                "Default preset (used when no other preset is assigned)".to_string()
            } else {
                format!("Switch to preset '{pname}' ({pid})")
            })
            .build();

        if !is_selected {
            let c = ctrl.clone();
            let id = pid.clone();
            btn.connect_clicked(move |_| {
                c.state.borrow_mut().selected_preset_id = Some(id.clone());
                let c2 = c.clone();
                glib::idle_add_local_once(move || c2.rebuild_current_view());
            });
        }
        tabs_box.append(&btn);
    }

    let tabs_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .propagate_natural_height(true)
        .child(&tabs_box)
        .build();

    let new_btn = make_icon_label_button("list-add-symbolic", "New Preset");
    new_btn.add_css_class("suggested-action");
    new_btn.set_valign(gtk::Align::Center);
    {
        let c = ctrl.clone();
        new_btn.connect_clicked(move |_| show_new_preset_dialog(&c));
    }

    bar.append(&tabs_scroll);
    bar.append(&new_btn);
    root.append(&bar);

    let Some(preset) = selected_preset else {
        return root.upcast();
    };
    let pid = selected_id;
    let is_default = pid == DEFAULT_PRESET_ID;

    let page = WidePreferencesPage::new();

    // 2. Active Profile Hero Card
    let hero_group = adw::PreferencesGroup::new();
    let hero_card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    hero_card.add_css_class("card");
    hero_card.add_css_class("gamerun-hero-card");

    let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title_lbl = gtk::Label::builder()
        .label(&preset.name)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["title-2"])
        .build();
    title_row.append(&title_lbl);

    if is_default {
        title_row.append(&make_pill("Default Profile", Some("gamerun-pill-success")));
    } else {
        title_row.append(&make_pill("Preset", Some("gamerun-pill-accent")));
        title_row.append(&make_pill(&pid, None));
    }

    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    title_row.append(&spacer);

    let active_opts_count = grouped
        .iter()
        .flat_map(|(_, opts)| opts.iter())
        .filter(|(_, opt)| {
            preset
                .overrides
                .get(&opt.id)
                .is_some_and(|v| v != &opt.unset_value())
        })
        .count();
    let enabled_hooks_count = ordered_hooks
        .iter()
        .filter(|(_, h)| preset.is_hook_enabled(&h.id))
        .count();

    let stats_pill = make_pill(
        &format!(
            "{active_opts_count} option{} · {enabled_hooks_count} hook{}",
            if active_opts_count == 1 { "" } else { "s" },
            if enabled_hooks_count == 1 { "" } else { "s" }
        ),
        None,
    );
    title_row.append(&stats_pill);
    hero_card.append(&title_row);

    let sync_stats_pill: Rc<dyn Fn()> = {
        let c = ctrl.clone();
        let id = pid.clone();
        let pill = stats_pill.clone();
        Rc::new(move || {
            let st = c.state.borrow();
            let Some(p) = st.config.presets.get(&id) else {
                return;
            };
            let active_opts = st
                .config
                .options
                .iter()
                .filter(|opt| {
                    p.overrides
                        .get(&opt.id)
                        .is_some_and(|v| v != &opt.unset_value())
                })
                .count();
            let active_hooks = st
                .config
                .hooks
                .iter()
                .filter(|h| p.is_hook_enabled(&h.id))
                .count();
            pill.set_label(&format!(
                "{active_opts} option{} · {active_hooks} hook{}",
                if active_opts == 1 { "" } else { "s" },
                if active_hooks == 1 { "" } else { "s" }
            ));
        })
    };

    if let Some(desc) = preset
        .description
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let desc_lbl = gtk::Label::builder()
            .label(desc)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build();
        hero_card.append(&desc_lbl);
    }

    let cli_hint_text = if is_default {
        "Applied automatically to all games unless assigned another preset · CLI: gamerun %command%"
            .to_string()
    } else {
        format!("CLI: gamerun --preset {pid} -- %command%")
    };
    let cli_lbl = gtk::Label::builder()
        .label(&cli_hint_text)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["caption", "dim-label"])
        .build();
    hero_card.append(&cli_lbl);

    // Card action buttons
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_margin_top(4);

    let copy_cmd = if is_default {
        "gamerun %command%".to_string()
    } else {
        format!("gamerun --preset {pid} -- %command%")
    };
    let copy_btn = make_icon_label_button("edit-copy-symbolic", "Copy Command");
    copy_btn.set_tooltip_text(Some(&copy_cmd));
    {
        let c = ctrl.clone();
        let cmd = copy_cmd.clone();
        copy_btn.connect_clicked(move |_| c.copy_to_clipboard(&cmd, "Copied preset command"));
    }
    actions.append(&copy_btn);

    let edit_info_btn = make_icon_label_button("document-edit-symbolic", "Edit Details");
    {
        let c = ctrl.clone();
        let id = pid.clone();
        edit_info_btn.connect_clicked(move |_| show_edit_preset_details_dialog(&c, &id));
    }
    actions.append(&edit_info_btn);

    let dup_btn = make_icon_label_button("tab-new-symbolic", "Duplicate");
    {
        let c = ctrl.clone();
        let id = pid.clone();
        dup_btn.connect_clicked(move |_| {
            let new_id = {
                let mut st = c.state.borrow_mut();
                let Some(orig) = st.config.presets.get(&id).cloned() else {
                    return;
                };
                let mut n = 2;
                let mut cand = format!("{id}-copy");
                while st.config.presets.contains_key(&cand) {
                    cand = format!("{id}-copy-{n}");
                    n += 1;
                }
                let mut dup = orig;
                dup.name = format!("{} (Copy)", dup.name);
                st.config.presets.insert(cand.clone(), dup);
                st.selected_preset_id = Some(cand.clone());
                cand
            };
            c.mark_dirty();
            sidebar::rebuild_games_list(&c);
            let c2 = c.clone();
            glib::idle_add_local_once(move || c2.rebuild_current_view());
            c.toast(&format!("Duplicated preset as '{new_id}'"));
        });
    }
    actions.append(&dup_btn);

    if !is_default {
        let del_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        del_spacer.set_hexpand(true);
        actions.append(&del_spacer);

        let del_btn = make_icon_label_button("user-trash-symbolic", "Delete");
        del_btn.add_css_class("destructive-action");
        {
            let c = ctrl.clone();
            let id = pid.clone();
            let name = preset.name.clone();
            del_btn.connect_clicked(move |_| {
                let alert = adw::AlertDialog::builder()
                    .heading("Delete Preset?")
                    .body(format!(
                        "Delete preset \"{name}\" ({id})? Any games assigned to it will revert to the Default preset."
                    ))
                    .default_response("cancel")
                    .close_response("cancel")
                    .build();
                alert.add_response("cancel", "Cancel");
                alert.add_response("delete", "Delete");
                alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);

                let c_in = c.clone();
                let id_in = id.clone();
                alert.connect_response(None, move |_, resp| {
                    if resp == "delete" {
                        {
                            let mut st = c_in.state.borrow_mut();
                            st.config.delete_preset_and_cleanup(&id_in);
                            st.selected_preset_id = Some(DEFAULT_PRESET_ID.to_string());
                        }
                        c_in.mark_dirty();
                        sidebar::rebuild_games_list(&c_in);
                        c_in.rebuild_current_view();
                        c_in.toast(&format!("Deleted preset '{id_in}'"));
                    }
                });
                alert.present(Some(&c.window));
            });
        }
        actions.append(&del_btn);
    }

    hero_card.append(&actions);
    hero_group.add(&hero_card);
    page.add(&hero_group);

    // 3. Dynamic Options grouped by `group`
    if grouped.is_empty() {
        let empty_group = adw::PreferencesGroup::builder()
            .title("Options")
            .description(
                "Define toggles, choices, wrappers, and environment flags in Manage Options, then toggle them here.",
            )
            .build();
        let row = adw::ActionRow::builder()
            .title("No options defined yet")
            .subtitle("Open Manage Options to create your first option.")
            .activatable(true)
            .build();
        let go_btn = gtk::Button::builder()
            .label("Manage Options")
            .valign(gtk::Align::Center)
            .css_classes(["suggested-action"])
            .build();
        {
            let c = ctrl.clone();
            go_btn.connect_clicked(move |_| c.navigate_to(ActiveView::ManageOptions));
        }
        row.add_suffix(&go_btn);
        {
            let c = ctrl.clone();
            row.connect_activated(move |_| c.navigate_to(ActiveView::ManageOptions));
        }
        empty_group.add(&row);
        page.add(&empty_group);
    } else {
        for (group_name, opts) in grouped {
            let group = adw::PreferencesGroup::builder()
                .title(esc(&group_name))
                .build();

            for (_, opt) in opts {
                let effective = preset
                    .overrides
                    .get(&opt.id)
                    .cloned()
                    .unwrap_or_else(|| opt.unset_value());
                let unset_val = opt.unset_value();

                let subtitle = opt
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("")
                    .to_string();

                match opt.kind {
                    OptionKind::Toggle => {
                        let row = adw::SwitchRow::builder()
                            .title(esc(&opt.name))
                            .title_lines(2)
                            .subtitle_lines(2)
                            .active(effective.as_bool().unwrap_or(false))
                            .build();
                        if !subtitle.is_empty() {
                            row.set_subtitle(&esc(&subtitle));
                        }

                        let c = ctrl.clone();
                        let id = pid.clone();
                        let oid = opt.id.clone();
                        let unset = unset_val.clone();
                        let sync = sync_stats_pill.clone();
                        row.connect_active_notify(move |sw| {
                            let val = OverrideValue::Bool(sw.is_active());
                            {
                                let mut st = c.state.borrow_mut();
                                if let Some(p) = st.config.presets.get_mut(&id) {
                                    if val == unset {
                                        p.overrides.remove(&oid);
                                    } else {
                                        p.overrides.insert(oid.clone(), val);
                                    }
                                }
                            }
                            sync();
                            c.mark_dirty();
                        });
                        group.add(&row);
                    }
                    OptionKind::Choice => {
                        let cids: Vec<String> = opt.choices.iter().map(|c| c.id.clone()).collect();
                        let clabels = choice_display_labels(&opt.choices);
                        let cur = effective.as_choice().unwrap_or("");
                        let sel = cids.iter().position(|id| id == cur).unwrap_or(0);
                        let row = build_clean_combo_row(
                            &opt.name,
                            Some(&subtitle),
                            &clabels,
                            sel as u32,
                        );

                        let c = ctrl.clone();
                        let id = pid.clone();
                        let oid = opt.id.clone();
                        let unset = unset_val.clone();
                        let sync = sync_stats_pill.clone();
                        row.connect_selected_notify(move |combo| {
                            let idx = combo.selected() as usize;
                            if let Some(cid) = cids.get(idx) {
                                let val = OverrideValue::Choice(cid.clone());
                                {
                                    let mut st = c.state.borrow_mut();
                                    if let Some(p) = st.config.presets.get_mut(&id) {
                                        if val == unset {
                                            p.overrides.remove(&oid);
                                        } else {
                                            p.overrides.insert(oid.clone(), val);
                                        }
                                    }
                                }
                                sync();
                                c.mark_dirty();
                            }
                        });
                        group.add(&row);
                    }
                }
            }

            page.add(&group);
        }
    }

    // 4. Lifecycle Hooks (per-preset toggles from Manage Hooks)
    let hooks_group = adw::PreferencesGroup::builder()
        .title("Lifecycle Hooks")
        .description("Enable or disable hooks for this preset.")
        .build();

    if ordered_hooks.is_empty() {
        let row = adw::ActionRow::builder()
            .title("No hooks defined yet")
            .subtitle("Open Manage Hooks to create reusable start and stop hooks.")
            .activatable(true)
            .build();
        let go_btn = gtk::Button::builder()
            .label("Manage Hooks")
            .valign(gtk::Align::Center)
            .build();
        {
            let c = ctrl.clone();
            go_btn.connect_clicked(move |_| c.navigate_to(ActiveView::LifecycleHooks));
        }
        row.add_suffix(&go_btn);
        {
            let c = ctrl.clone();
            row.connect_activated(move |_| c.navigate_to(ActiveView::LifecycleHooks));
        }
        hooks_group.add(&row);
    } else {
        for (_, hook) in &ordered_hooks {
            let mut sub_parts = Vec::new();
            if let Some(desc) = hook.description.as_deref().filter(|s| !s.trim().is_empty()) {
                sub_parts.push(desc.to_string());
            }
            sub_parts.push(format_hook_counts(hook));
            let subtitle = sub_parts.join(" · ");

            let row = adw::SwitchRow::builder()
                .title(esc(&hook.name))
                .subtitle(esc(&subtitle))
                .title_lines(2)
                .subtitle_lines(2)
                .active(preset.is_hook_enabled(&hook.id))
                .build();

            let c = ctrl.clone();
            let id = pid.clone();
            let hid = hook.id.clone();
            let sync = sync_stats_pill.clone();
            row.connect_active_notify(move |sw| {
                let enabled = sw.is_active();
                {
                    let mut st = c.state.borrow_mut();
                    if let Some(p) = st.config.presets.get_mut(&id) {
                        if p.is_hook_enabled(&hid) == enabled {
                            return;
                        }
                        p.set_hook_enabled(&hid, enabled);
                    }
                }
                sync();
                c.mark_dirty();
            });
            hooks_group.add(&row);
        }
    }
    page.add(&hooks_group);

    // 5. Custom Additions for Preset
    let custom_group = adw::PreferencesGroup::builder()
        .title("Custom Additions")
        .description("Extra environment variables, wrappers, and arguments for this preset.")
        .build();

    custom_group.add(&build_env_map_expander(
        "Environment Variables",
        "Exported when this preset is active",
        &preset.custom_env,
        {
            let c = ctrl.clone();
            let id = pid.clone();
            Rc::new(move |m| {
                if let Some(p) = c.state.borrow_mut().config.presets.get_mut(&id) {
                    p.custom_env = m;
                }
                c.mark_dirty();
            })
        },
        {
            let c = ctrl.clone();
            Rc::new(move || c.rebuild_current_view())
        },
    ));

    custom_group.add(&build_token_list_expander(
        "Custom Outer Wrappers",
        "Runs before environment variables",
        "wrapper-bin",
        &preset.custom_outer_wrappers,
        {
            let c = ctrl.clone();
            let id = pid.clone();
            Rc::new(move |v| {
                if let Some(p) = c.state.borrow_mut().config.presets.get_mut(&id) {
                    p.custom_outer_wrappers = v;
                }
                c.mark_dirty();
            })
        },
        {
            let c = ctrl.clone();
            Rc::new(move || c.rebuild_current_view())
        },
    ));

    custom_group.add(&build_token_list_expander(
        "Custom Inner Wrappers",
        "Runs before the game command",
        "inner-wrapper",
        &preset.custom_inner_wrappers,
        {
            let c = ctrl.clone();
            let id = pid.clone();
            Rc::new(move |v| {
                if let Some(p) = c.state.borrow_mut().config.presets.get_mut(&id) {
                    p.custom_inner_wrappers = v;
                }
                c.mark_dirty();
            })
        },
        {
            let c = ctrl.clone();
            Rc::new(move || c.rebuild_current_view())
        },
    ));

    custom_group.add(&build_token_list_expander(
        "Custom Game Arguments",
        "Appended after %command%",
        "--flag",
        &preset.custom_game_args,
        {
            let c = ctrl.clone();
            let id = pid.clone();
            Rc::new(move |v| {
                if let Some(p) = c.state.borrow_mut().config.presets.get_mut(&id) {
                    p.custom_game_args = v;
                }
                c.mark_dirty();
            })
        },
        {
            let c = ctrl.clone();
            Rc::new(move || c.rebuild_current_view())
        },
    ));

    page.add(&custom_group);

    root.append(&page.upcast());
    root.upcast()
}

fn show_edit_preset_details_dialog(ctrl: &Rc<AppController>, preset_id: &str) {
    let Some(preset) = ctrl.state.borrow().config.presets.get(preset_id).cloned() else {
        return;
    };
    let is_default = preset_id == DEFAULT_PRESET_ID;

    let dialog = adw::Dialog::builder()
        .title(format!("Edit Preset — {}", preset.name))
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
        .description(if is_default {
            "The Default preset cannot be edited."
        } else {
            "Update the display name or optional description."
        })
        .build();

    let name_row = adw::EntryRow::builder()
        .title("Preset Name")
        .text(&preset.name)
        .sensitive(!is_default)
        .build();
    let desc_row = adw::EntryRow::builder()
        .title("Description")
        .text(preset.description.as_deref().unwrap_or(""))
        .build();

    group.add(&name_row);
    group.add(&desc_row);
    page.add(&group);
    toolbar.set_content(Some(&page));
    dialog.set_child(Some(&toolbar));

    let d_c = dialog.clone();
    cancel_btn.connect_clicked(move |_| {
        d_c.close();
    });

    let c = ctrl.clone();
    let id = preset_id.to_string();
    let d_s = dialog.clone();
    let nr_c = name_row.clone();
    let dr_c = desc_row.clone();
    save_btn.connect_clicked(move |_| {
        {
            let mut st = c.state.borrow_mut();
            if let Some(p) = st.config.presets.get_mut(&id) {
                if !is_default {
                    let n = nr_c.text().trim().to_string();
                    if !n.is_empty() {
                        p.name = n;
                    }
                }
                let d = dr_c.text().trim().to_string();
                p.description = if d.is_empty() { None } else { Some(d) };
            }
        }
        d_s.close();
        c.mark_dirty();
        sidebar::rebuild_games_list(&c);
        c.rebuild_current_view();
    });

    dialog.present(Some(&ctrl.window));
}

fn show_new_preset_dialog(ctrl: &Rc<AppController>) {
    let dialog = adw::Dialog::builder()
        .title("New Preset")
        .content_width(420)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel_btn = gtk::Button::with_label("Cancel");
    let create_btn = gtk::Button::builder()
        .label("Create")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&create_btn);
    toolbar.add_top_bar(&header);

    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    let name_row = adw::EntryRow::builder().title("Display Name").build();
    let id_row = adw::EntryRow::builder().title("ID").build();
    let desc_row = adw::EntryRow::builder().title("Description").build();
    let err_lbl = gtk::Label::builder()
        .xalign(0.0)
        .visible(false)
        .margin_start(16)
        .margin_end(16)
        .margin_bottom(12)
        .css_classes(["error"])
        .build();
    group.add(&name_row);
    group.add(&id_row);
    group.add(&desc_row);
    page.add(&group);

    let wrapper = gtk::Box::new(gtk::Orientation::Vertical, 0);
    wrapper.append(&page);
    wrapper.append(&err_lbl);
    toolbar.set_content(Some(&wrapper));
    dialog.set_child(Some(&toolbar));

    let manual = Rc::new(std::cell::Cell::new(false));
    let suppress = Rc::new(std::cell::Cell::new(false));

    {
        let id_r = id_row.clone();
        let m = manual.clone();
        let sup = suppress.clone();
        let cb = create_btn.clone();
        name_row.connect_changed(move |nr| {
            if !m.get() {
                let slug = sanitize_slug(&nr.text());
                sup.set(true);
                id_r.set_text(&slug);
                sup.set(false);
                cb.set_sensitive(!slug.is_empty());
            }
        });
    }
    {
        let m = manual.clone();
        let sup = suppress.clone();
        let cb = create_btn.clone();
        let er = err_lbl.clone();
        id_row.connect_changed(move |ir| {
            if !sup.get() {
                m.set(true);
            }
            cb.set_sensitive(!sanitize_slug(&ir.text()).is_empty());
            er.set_visible(false);
        });
    }

    let d_c = dialog.clone();
    cancel_btn.connect_clicked(move |_| {
        d_c.close();
    });

    let c = ctrl.clone();
    let d_s = dialog.clone();
    let nr_c = name_row.clone();
    let ir_c = id_row.clone();
    let dr_c = desc_row.clone();
    let er_c = err_lbl.clone();
    create_btn.connect_clicked(move |_| {
        let slug = sanitize_slug(&ir_c.text());
        if slug.is_empty() {
            er_c.set_label("Preset ID cannot be empty.");
            er_c.set_visible(true);
            return;
        }
        {
            let mut st = c.state.borrow_mut();
            if st.config.presets.contains_key(&slug) {
                er_c.set_label(&format!("Preset '{slug}' already exists."));
                er_c.set_visible(true);
                return;
            }
            let name = nr_c.text().trim().to_string();
            let desc = dr_c.text().trim().to_string();
            st.config.presets.insert(
                slug.clone(),
                PresetConfig {
                    name: if name.is_empty() { slug.clone() } else { name },
                    description: if desc.is_empty() { None } else { Some(desc) },
                    ..Default::default()
                },
            );
            st.selected_preset_id = Some(slug.clone());
        }
        d_s.close();
        c.mark_dirty();
        c.rebuild_current_view();
        c.toast(&format!("Created preset '{slug}'"));
    });

    dialog.present(Some(&ctrl.window));
}
