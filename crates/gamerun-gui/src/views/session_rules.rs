use std::rc::Rc;

use adw::prelude::*;
use gamerun_core::config::{
    HookDef, OptionDef, OptionKind, OverrideValue, STEAMOS_SESSION_ID, SessionRule, sanitize_slug,
};
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;

use crate::state::AppController;
use crate::style::{
    WidePreferencesPage, build_clean_combo_row, choice_display_labels, esc, make_icon_label_button,
    make_pill,
};

fn prune_steamos_if_empty(config: &mut gamerun_core::Config, session_name: &str) {
    if session_name == STEAMOS_SESSION_ID
        && config
            .session_rules
            .get(STEAMOS_SESSION_ID)
            .is_some_and(SessionRule::is_empty)
    {
        config.session_rules.remove(STEAMOS_SESSION_ID);
    }
}

pub fn build(ctrl: &Rc<AppController>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let (session_ids, selected_id, rule, options, hooks) = {
        let mut st = ctrl.state.borrow_mut();
        if st.selected_session_id != STEAMOS_SESSION_ID
            && !st.config.session_rules.contains_key(&st.selected_session_id)
        {
            st.selected_session_id = STEAMOS_SESSION_ID.to_string();
        }
        let ids = st.config.ordered_session_ids();
        let sel = st.selected_session_id.clone();
        let r = st
            .config
            .session_rules
            .get(&sel)
            .cloned()
            .unwrap_or_default();
        (
            ids,
            sel,
            r,
            st.config.options.clone(),
            st.config.hooks.clone(),
        )
    };

    // 1. Pinned Top Session Switcher Bar (mirrors Presets)
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    bar.add_css_class("gamerun-preset-bar");

    let tabs_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    tabs_box.set_valign(gtk::Align::Center);

    for sid in &session_ids {
        let is_selected = sid == &selected_id;
        let is_steamos = sid == STEAMOS_SESSION_ID;
        let display_label = if is_steamos {
            "SteamOS".to_string()
        } else {
            sid.clone()
        };

        let tab_content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        if is_steamos {
            let icon = gtk::Image::builder()
                .icon_name("video-display-symbolic")
                .pixel_size(14)
                .build();
            tab_content.append(&icon);
        }
        let lbl = gtk::Label::new(Some(&display_label));
        tab_content.append(&lbl);

        let btn = gtk::Button::builder()
            .child(&tab_content)
            .css_classes(if is_selected {
                vec!["flat", "gamerun-preset-tab", "gamerun-preset-tab-active"]
            } else {
                vec!["flat", "gamerun-preset-tab"]
            })
            .tooltip_text(if is_steamos {
                "Built-in SteamOS session (detected automatically)".to_string()
            } else {
                format!("CLI override session: gamerun --session {sid} --")
            })
            .build();

        if !is_selected {
            let c = ctrl.clone();
            let id = sid.clone();
            btn.connect_clicked(move |_| {
                {
                    let mut st = c.state.borrow_mut();
                    st.selected_session_id = id.clone();
                    st.preview_session = Some(id.clone());
                }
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

    let new_btn = make_icon_label_button("list-add-symbolic", "New Session");
    new_btn.add_css_class("suggested-action");
    new_btn.set_valign(gtk::Align::Center);
    {
        let c = ctrl.clone();
        new_btn.connect_clicked(move |_| show_add_session_dialog(&c));
    }

    bar.append(&tabs_scroll);
    bar.append(&new_btn);
    root.append(&bar);

    let session_name = selected_id;
    let is_steamos = session_name == STEAMOS_SESSION_ID;

    let remap_count: usize = rule
        .remap
        .values()
        .map(std::collections::BTreeMap::len)
        .sum();
    let total_rules = rule.force.len() + remap_count + rule.force_hooks.len();

    let choice_options: Vec<OptionDef> = options
        .iter()
        .filter(|o| o.kind == OptionKind::Choice && !o.choices.is_empty())
        .cloned()
        .collect();

    let page = WidePreferencesPage::new();

    // 2. Active Session Hero Card
    let hero_group = adw::PreferencesGroup::new();
    let hero_card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    hero_card.add_css_class("card");
    hero_card.add_css_class("gamerun-hero-card");

    let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let display_title = if is_steamos {
        "SteamOS".to_string()
    } else {
        session_name.clone()
    };
    let title_lbl = gtk::Label::builder()
        .label(&display_title)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["title-2"])
        .build();
    title_row.append(&title_lbl);

    if is_steamos {
        title_row.append(&make_pill("Automatic", Some("gamerun-pill-success")));
        title_row.append(&make_pill(STEAMOS_SESSION_ID, None));
    } else {
        title_row.append(&make_pill("CLI Override", Some("gamerun-pill-accent")));
    }

    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    title_row.append(&spacer);

    let count_pill = make_pill(
        &format!(
            "{total_rules} override{}",
            if total_rules == 1 { "" } else { "s" }
        ),
        None,
    );
    title_row.append(&count_pill);
    hero_card.append(&title_row);

    let desc_text = if is_steamos {
        "Automatically applied on top of your preset and game settings when launching from a SteamOS or Gamescope session."
            .to_string()
    } else {
        format!(
            "Applied on top of your preset and game settings when invoked via CLI: gamerun --session {session_name} -- %command%"
        )
    };
    let desc_lbl = gtk::Label::builder()
        .label(&desc_text)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["caption", "dim-label"])
        .build();
    hero_card.append(&desc_lbl);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_margin_top(4);

    let copy_cmd = format!("gamerun --session {session_name} -- %command%");
    let copy_btn = make_icon_label_button("edit-copy-symbolic", "Copy Command");
    copy_btn.set_tooltip_text(Some(&copy_cmd));
    {
        let c = ctrl.clone();
        let cmd = copy_cmd.clone();
        copy_btn.connect_clicked(move |_| c.copy_to_clipboard(&cmd, "Copied session command"));
    }
    actions.append(&copy_btn);

    if !is_steamos {
        let rename_btn = make_icon_label_button("document-edit-symbolic", "Rename");
        {
            let c = ctrl.clone();
            let sname = session_name.clone();
            rename_btn.connect_clicked(move |_| show_rename_session_dialog(&c, &sname));
        }
        actions.append(&rename_btn);

        let del_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        del_spacer.set_hexpand(true);
        actions.append(&del_spacer);

        let del_btn = make_icon_label_button("user-trash-symbolic", "Delete");
        del_btn.add_css_class("destructive-action");
        {
            let c = ctrl.clone();
            let sname = session_name.clone();
            let has_rules = total_rules > 0;
            del_btn.connect_clicked(move |_| {
                if has_rules {
                    let alert = adw::AlertDialog::builder()
                        .heading(format!("Delete Session '{sname}'?"))
                        .body("This will remove all forced options, choice remaps, and hook overrides configured for this session.")
                        .default_response("cancel")
                        .close_response("cancel")
                        .build();
                    alert.add_response("cancel", "Cancel");
                    alert.add_response("delete", "Delete");
                    alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
                    let c_in = c.clone();
                    let s_in = sname.clone();
                    alert.connect_response(None, move |_, resp| {
                        if resp == "delete" {
                            {
                                let mut st = c_in.state.borrow_mut();
                                st.config.delete_session_rule(&s_in);
                                st.selected_session_id = STEAMOS_SESSION_ID.to_string();
                            }
                            c_in.mark_dirty();
                            c_in.rebuild_current_view();
                            c_in.toast(&format!("Deleted session '{s_in}'"));
                        }
                    });
                    alert.present(Some(&c.window));
                } else {
                    {
                        let mut st = c.state.borrow_mut();
                        st.config.delete_session_rule(&sname);
                        st.selected_session_id = STEAMOS_SESSION_ID.to_string();
                    }
                    c.mark_dirty();
                    let c2 = c.clone();
                    glib::idle_add_local_once(move || c2.rebuild_current_view());
                    c.toast(&format!("Deleted session '{sname}'"));
                }
            });
        }
        actions.append(&del_btn);
    }

    hero_card.append(&actions);
    hero_group.add(&hero_card);
    page.add(&hero_group);

    // 3. Subsection 1: Forced Options
    let unforced: Vec<OptionDef> = options
        .iter()
        .filter(|o| !rule.force.contains_key(&o.id))
        .cloned()
        .collect();
    let force_group = adw::PreferencesGroup::builder()
        .title("Forced Options")
        .description("Force toggles or choices to a specific value in this session.")
        .build();
    let add_force_btn = make_icon_label_button("list-add-symbolic", "Add Force");
    add_force_btn.set_tooltip_text(Some("Add a force rule for this session"));
    add_force_btn.add_css_class("flat");
    add_force_btn.set_valign(gtk::Align::Center);
    add_force_btn.set_sensitive(!unforced.is_empty());
    {
        let c = ctrl.clone();
        let sname = session_name.clone();
        let unforced_c = unforced.clone();
        add_force_btn.connect_clicked(move |_| {
            show_add_force_rule_dialog(&c, &sname, &unforced_c);
        });
    }
    force_group.set_header_suffix(Some(&add_force_btn));

    if rule.force.is_empty() {
        let empty_row = adw::ActionRow::builder()
            .title("No forced options")
            .subtitle("Click \"Add Force\" above to force an option on or off in this session.")
            .build();
        empty_row.set_sensitive(false);
        force_group.add(&empty_row);
    } else {
        for (opt_id, forced_val) in &rule.force {
            let opt_def = options.iter().find(|o| &o.id == opt_id);
            let del_btn = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("Remove force rule")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            {
                let c = ctrl.clone();
                let sname = session_name.clone();
                let oid = opt_id.clone();
                del_btn.connect_clicked(move |_| {
                    {
                        let mut st = c.state.borrow_mut();
                        if let Some(r) = st.config.session_rules.get_mut(&sname) {
                            r.force.remove(&oid);
                        }
                        prune_steamos_if_empty(&mut st.config, &sname);
                    }
                    c.mark_dirty();
                    let c2 = c.clone();
                    glib::idle_add_local_once(move || c2.rebuild_current_view());
                });
            }

            let title = opt_def.map(|o| o.name.as_str()).unwrap_or(opt_id.as_str());
            match opt_def.map(|o| o.kind) {
                Some(OptionKind::Toggle) => {
                    let row = adw::SwitchRow::builder()
                        .title(esc(title))
                        .subtitle(esc(&format!("Force `{opt_id}`")))
                        .active(forced_val.as_bool().unwrap_or(false))
                        .build();
                    row.add_suffix(&del_btn);
                    let c = ctrl.clone();
                    let sname = session_name.clone();
                    let oid = opt_id.clone();
                    row.connect_active_notify(move |sw| {
                        c.state
                            .borrow_mut()
                            .config
                            .session_rules
                            .entry(sname.clone())
                            .or_default()
                            .force
                            .insert(oid.clone(), OverrideValue::Bool(sw.is_active()));
                        c.mark_dirty();
                    });
                    force_group.add(&row);
                }
                Some(OptionKind::Choice) => {
                    let od = opt_def.unwrap();
                    let cids: Vec<String> = od.choices.iter().map(|c| c.id.clone()).collect();
                    let clabels = choice_display_labels(&od.choices);
                    let cur = forced_val.as_choice().unwrap_or("");
                    let sel = cids.iter().position(|id| id == cur).unwrap_or(0);
                    let row = build_clean_combo_row(
                        title,
                        Some(&format!("Force `{opt_id}`")),
                        &clabels,
                        sel as u32,
                    );
                    row.add_suffix(&del_btn);
                    let c = ctrl.clone();
                    let sname = session_name.clone();
                    let oid = opt_id.clone();
                    row.connect_selected_notify(move |combo| {
                        let idx = combo.selected() as usize;
                        if let Some(cid) = cids.get(idx) {
                            c.state
                                .borrow_mut()
                                .config
                                .session_rules
                                .entry(sname.clone())
                                .or_default()
                                .force
                                .insert(oid.clone(), OverrideValue::Choice(cid.clone()));
                            c.mark_dirty();
                        }
                    });
                    force_group.add(&row);
                }
                None => {
                    let row = adw::ActionRow::builder()
                        .title(esc(opt_id))
                        .subtitle(esc(&format!("Force = {forced_val:?} (unknown option)")))
                        .build();
                    row.add_suffix(&del_btn);
                    force_group.add(&row);
                }
            }
        }
    }
    page.add(&force_group);

    // 4. Subsection 2: Choice Remaps
    let remap_group = adw::PreferencesGroup::builder()
        .title("Choice Remaps")
        .description("Substitute one choice value for another in this session.")
        .build();
    let add_remap_btn = make_icon_label_button("list-add-symbolic", "Add Remap");
    add_remap_btn.set_tooltip_text(Some("Add a choice remap rule for this session"));
    add_remap_btn.add_css_class("flat");
    add_remap_btn.set_valign(gtk::Align::Center);
    add_remap_btn.set_sensitive(!choice_options.is_empty());
    {
        let c = ctrl.clone();
        let sname = session_name.clone();
        let choices_c = choice_options.clone();
        add_remap_btn.connect_clicked(move |_| {
            show_remap_rule_dialog(&c, &sname, &choices_c, None);
        });
    }
    remap_group.set_header_suffix(Some(&add_remap_btn));

    if remap_count == 0 {
        let empty_row = adw::ActionRow::builder()
            .title("No choice remaps")
            .subtitle("Click \"Add Remap\" above to substitute a choice value in this session.")
            .build();
        empty_row.set_sensitive(false);
        remap_group.add(&empty_row);
    } else {
        for (opt_id, remap_map) in &rule.remap {
            let opt_def = options.iter().find(|o| &o.id == opt_id);
            for (from_id, to_id) in remap_map {
                let title = opt_def.map(|o| o.name.as_str()).unwrap_or(opt_id.as_str());
                let can_edit = !choice_options.is_empty();
                let row = adw::ActionRow::builder()
                    .title(esc(title))
                    .subtitle(esc(&format!("`{opt_id}`: {from_id} → {to_id}")))
                    .activatable(can_edit)
                    .build();

                if can_edit {
                    let edit_btn = gtk::Button::builder()
                        .icon_name("document-edit-symbolic")
                        .tooltip_text("Edit remap rule")
                        .valign(gtk::Align::Center)
                        .css_classes(["flat"])
                        .build();
                    {
                        let c = ctrl.clone();
                        let sname = session_name.clone();
                        let choices_c = choice_options.clone();
                        let existing = (opt_id.clone(), from_id.clone(), to_id.clone());
                        edit_btn.connect_clicked(move |_| {
                            show_remap_rule_dialog(&c, &sname, &choices_c, Some(existing.clone()));
                        });
                    }
                    {
                        let c = ctrl.clone();
                        let sname = session_name.clone();
                        let choices_c = choice_options.clone();
                        let existing = (opt_id.clone(), from_id.clone(), to_id.clone());
                        row.connect_activated(move |_| {
                            show_remap_rule_dialog(&c, &sname, &choices_c, Some(existing.clone()));
                        });
                    }
                    row.add_suffix(&edit_btn);
                }

                let del_btn = gtk::Button::builder()
                    .icon_name("user-trash-symbolic")
                    .tooltip_text("Remove remap rule")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                {
                    let c = ctrl.clone();
                    let sname = session_name.clone();
                    let oid = opt_id.clone();
                    let fid = from_id.clone();
                    del_btn.connect_clicked(move |_| {
                        {
                            let mut st = c.state.borrow_mut();
                            if let Some(r) = st.config.session_rules.get_mut(&sname) {
                                let empty_after = if let Some(m) = r.remap.get_mut(&oid) {
                                    m.remove(&fid);
                                    m.is_empty()
                                } else {
                                    false
                                };
                                if empty_after {
                                    r.remap.remove(&oid);
                                }
                            }
                            prune_steamos_if_empty(&mut st.config, &sname);
                        }
                        c.mark_dirty();
                        let c2 = c.clone();
                        glib::idle_add_local_once(move || c2.rebuild_current_view());
                    });
                }
                row.add_suffix(&del_btn);
                remap_group.add(&row);
            }
        }
    }
    page.add(&remap_group);

    // 5. Subsection 3: Lifecycle Hooks
    let unforced_hooks: Vec<HookDef> = hooks
        .iter()
        .filter(|h| !rule.force_hooks.contains_key(&h.id))
        .cloned()
        .collect();
    let hooks_group = adw::PreferencesGroup::builder()
        .title("Lifecycle Hooks")
        .description("Force lifecycle hooks on or off in this session.")
        .build();
    let add_hook_btn = make_icon_label_button("list-add-symbolic", "Add Hook");
    add_hook_btn.set_tooltip_text(Some("Add a hook force rule for this session"));
    add_hook_btn.add_css_class("flat");
    add_hook_btn.set_valign(gtk::Align::Center);
    add_hook_btn.set_sensitive(!unforced_hooks.is_empty());
    {
        let c = ctrl.clone();
        let sname = session_name.clone();
        let unforced_h = unforced_hooks.clone();
        add_hook_btn.connect_clicked(move |_| {
            show_add_force_hook_dialog(&c, &sname, &unforced_h);
        });
    }
    hooks_group.set_header_suffix(Some(&add_hook_btn));

    if rule.force_hooks.is_empty() {
        let empty_row = adw::ActionRow::builder()
            .title("No hook overrides")
            .subtitle("Click \"Add Hook\" above to force a lifecycle hook on or off in this session.")
            .build();
        empty_row.set_sensitive(false);
        hooks_group.add(&empty_row);
    } else {
        for (hook_id, forced_enabled) in &rule.force_hooks {
            let hook_def = hooks.iter().find(|h| &h.id == hook_id);
            let title = hook_def.map(|h| h.name.as_str()).unwrap_or(hook_id.as_str());
            let del_btn = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("Remove hook rule")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            {
                let c = ctrl.clone();
                let sname = session_name.clone();
                let hid = hook_id.clone();
                del_btn.connect_clicked(move |_| {
                    {
                        let mut st = c.state.borrow_mut();
                        if let Some(r) = st.config.session_rules.get_mut(&sname) {
                            r.force_hooks.remove(&hid);
                        }
                        prune_steamos_if_empty(&mut st.config, &sname);
                    }
                    c.mark_dirty();
                    let c2 = c.clone();
                    glib::idle_add_local_once(move || c2.rebuild_current_view());
                });
            }

            let row = adw::SwitchRow::builder()
                .title(esc(title))
                .subtitle(esc(&format!("Force hook `{hook_id}`")))
                .active(*forced_enabled)
                .build();
            row.add_suffix(&del_btn);
            let c = ctrl.clone();
            let sname = session_name.clone();
            let hid = hook_id.clone();
            row.connect_active_notify(move |sw| {
                c.state
                    .borrow_mut()
                    .config
                    .session_rules
                    .entry(sname.clone())
                    .or_default()
                    .force_hooks
                    .insert(hid.clone(), sw.is_active());
                c.mark_dirty();
            });
            hooks_group.add(&row);
        }
    }
    page.add(&hooks_group);

    root.append(&page.upcast());
    root.upcast()
}

fn show_add_session_dialog(ctrl: &Rc<AppController>) {
    let dialog = adw::Dialog::builder()
        .title("New Session")
        .content_width(420)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel_btn = gtk::Button::with_label("Cancel");
    let add_btn = gtk::Button::builder()
        .label("Create")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&add_btn);
    toolbar.add_top_bar(&header);

    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .description(
            "Create a named CLI override session (e.g. `streaming`, `docked`, `battery`). Overrides apply on top of your preset and game settings when launched with `gamerun --session <name> --`.",
        )
        .build();

    let name_row = adw::EntryRow::builder().title("Session Name").build();
    let err_lbl = gtk::Label::builder()
        .xalign(0.0)
        .visible(false)
        .margin_start(16)
        .margin_end(16)
        .margin_bottom(12)
        .css_classes(["error"])
        .build();
    {
        let ab = add_btn.clone();
        let el = err_lbl.clone();
        name_row.connect_changed(move |e| {
            ab.set_sensitive(!sanitize_slug(&e.text()).is_empty());
            el.set_visible(false);
        });
    }
    group.add(&name_row);
    page.add(&group);

    let wrapper = gtk::Box::new(gtk::Orientation::Vertical, 0);
    wrapper.append(&page);
    wrapper.append(&err_lbl);
    toolbar.set_content(Some(&wrapper));
    dialog.set_child(Some(&toolbar));

    let dc = dialog.clone();
    cancel_btn.connect_clicked(move |_| {
        dc.close();
    });

    let do_add: Rc<dyn Fn()> = {
        let c = ctrl.clone();
        let nr = name_row.clone();
        let el = err_lbl.clone();
        let ds = dialog.clone();
        Rc::new(move || {
            let slug = sanitize_slug(&nr.text());
            if slug.is_empty() {
                el.set_label("Session name cannot be empty.");
                el.set_visible(true);
                return;
            }
            if slug == STEAMOS_SESSION_ID {
                el.set_label("`steamos` already exists as the built-in automatic session.");
                el.set_visible(true);
                return;
            }
            {
                let mut st = c.state.borrow_mut();
                if st.config.session_rules.contains_key(&slug) {
                    el.set_label(&format!("Session '{slug}' already exists."));
                    el.set_visible(true);
                    return;
                }
                st.config.session_rules.insert(slug.clone(), SessionRule::default());
                st.selected_session_id = slug.clone();
                st.preview_session = Some(slug.clone());
            }
            ds.close();
            c.mark_dirty();
            c.rebuild_current_view();
            c.toast(&format!("Created session '{slug}'"));
        })
    };

    let a1 = do_add.clone();
    add_btn.connect_clicked(move |_| a1());
    let a2 = do_add.clone();
    name_row.connect_entry_activated(move |_| a2());

    dialog.present(Some(&ctrl.window));
}

fn show_rename_session_dialog(ctrl: &Rc<AppController>, old_name: &str) {
    if old_name == STEAMOS_SESSION_ID {
        return;
    }

    let dialog = adw::Dialog::builder()
        .title("Rename Session")
        .content_width(400)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel_btn = gtk::Button::with_label("Cancel");
    let save_btn = gtk::Button::builder()
        .label("Rename")
        .css_classes(["suggested-action"])
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&save_btn);
    toolbar.add_top_bar(&header);

    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    let name_row = adw::EntryRow::builder()
        .title("Session Name")
        .text(old_name)
        .build();
    let err_lbl = gtk::Label::builder()
        .xalign(0.0)
        .visible(false)
        .margin_start(16)
        .margin_end(16)
        .margin_bottom(12)
        .css_classes(["error"])
        .build();
    {
        let sb = save_btn.clone();
        let el = err_lbl.clone();
        name_row.connect_changed(move |e| {
            sb.set_sensitive(!sanitize_slug(&e.text()).is_empty());
            el.set_visible(false);
        });
    }
    group.add(&name_row);
    page.add(&group);

    let wrapper = gtk::Box::new(gtk::Orientation::Vertical, 0);
    wrapper.append(&page);
    wrapper.append(&err_lbl);
    toolbar.set_content(Some(&wrapper));
    dialog.set_child(Some(&toolbar));

    let dc = dialog.clone();
    cancel_btn.connect_clicked(move |_| {
        dc.close();
    });

    let do_rename: Rc<dyn Fn()> = {
        let c = ctrl.clone();
        let old = old_name.to_string();
        let nr = name_row.clone();
        let el = err_lbl.clone();
        let ds = dialog.clone();
        Rc::new(move || {
            let new_name = sanitize_slug(&nr.text());
            if new_name.is_empty() {
                return;
            }
            if new_name == old {
                ds.close();
                return;
            }
            if new_name == STEAMOS_SESSION_ID {
                el.set_label("`steamos` is reserved for the built-in automatic session.");
                el.set_visible(true);
                return;
            }
            {
                let mut st = c.state.borrow_mut();
                if st.config.session_rules.contains_key(&new_name) {
                    el.set_label(&format!("Session '{new_name}' already exists."));
                    el.set_visible(true);
                    return;
                }
                if let Some(rule) = st.config.session_rules.remove(&old) {
                    st.config.session_rules.insert(new_name.clone(), rule);
                }
                st.selected_session_id = new_name.clone();
                st.preview_session = Some(new_name.clone());
            }
            ds.close();
            c.mark_dirty();
            c.rebuild_current_view();
            c.toast(&format!("Renamed session to '{new_name}'"));
        })
    };

    let r1 = do_rename.clone();
    save_btn.connect_clicked(move |_| r1());
    let r2 = do_rename.clone();
    name_row.connect_entry_activated(move |_| r2());

    dialog.present(Some(&ctrl.window));
}

fn show_add_force_rule_dialog(
    ctrl: &Rc<AppController>,
    session_name: &str,
    unforced_options: &[OptionDef],
) {
    if unforced_options.is_empty() {
        return;
    }

    let dialog = adw::Dialog::builder()
        .title(format!("Add Force Rule — {session_name}"))
        .content_width(440)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel_btn = gtk::Button::with_label("Cancel");
    let add_btn = gtk::Button::builder()
        .label("Add Rule")
        .css_classes(["suggested-action"])
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&add_btn);
    toolbar.add_top_bar(&header);

    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .description("Force an option to a specific value whenever this session is active.")
        .build();

    let opt_labels: Vec<String> = unforced_options
        .iter()
        .map(|o| format!("{} ({})", o.name, o.id))
        .collect();
    let opt_refs: Vec<&str> = opt_labels.iter().map(String::as_str).collect();
    let opt_row = adw::ComboRow::builder()
        .title("Option")
        .model(&gtk::StringList::new(&opt_refs))
        .selected(0)
        .build();

    let toggle_val_row = adw::SwitchRow::builder()
        .title("Forced Value")
        .subtitle("Disabled")
        .active(false)
        .build();
    toggle_val_row.connect_active_notify(|sw| {
        sw.set_subtitle(if sw.is_active() {
            "Enabled"
        } else {
            "Disabled"
        });
    });

    let choice_val_row = adw::ComboRow::builder().title("Forced Choice").build();

    let sync_value_widget = {
        let opts = unforced_options.to_vec();
        let tw = toggle_val_row.clone();
        let cw = choice_val_row.clone();
        move |idx: usize| {
            let Some(opt) = opts.get(idx) else { return };
            match opt.kind {
                OptionKind::Toggle => {
                    tw.set_visible(true);
                    cw.set_visible(false);
                }
                OptionKind::Choice => {
                    tw.set_visible(false);
                    cw.set_visible(true);
                    let clabels: Vec<String> = opt
                        .choices
                        .iter()
                        .map(|c| format!("{} ({})", c.label, c.id))
                        .collect();
                    let crefs: Vec<&str> = clabels.iter().map(String::as_str).collect();
                    cw.set_model(Some(&gtk::StringList::new(&crefs)));
                    cw.set_selected(0);
                }
            }
        }
    };
    sync_value_widget(0);

    opt_row.connect_selected_notify(move |combo| {
        sync_value_widget(combo.selected() as usize);
    });

    group.add(&opt_row);
    group.add(&toggle_val_row);
    group.add(&choice_val_row);
    page.add(&group);
    toolbar.set_content(Some(&page));
    dialog.set_child(Some(&toolbar));

    let dc = dialog.clone();
    cancel_btn.connect_clicked(move |_| {
        dc.close();
    });

    let c = ctrl.clone();
    let sname = session_name.to_string();
    let opts_add = unforced_options.to_vec();
    let or_c = opt_row.clone();
    let tw_c = toggle_val_row.clone();
    let cw_c = choice_val_row.clone();
    let ds = dialog.clone();
    add_btn.connect_clicked(move |_| {
        let idx = or_c.selected() as usize;
        if let Some(opt) = opts_add.get(idx) {
            let val = match opt.kind {
                OptionKind::Toggle => OverrideValue::Bool(tw_c.is_active()),
                OptionKind::Choice => {
                    let cidx = cw_c.selected() as usize;
                    let cid = opt
                        .choices
                        .get(cidx)
                        .map(|ch| ch.id.clone())
                        .unwrap_or_default();
                    OverrideValue::Choice(cid)
                }
            };
            c.state
                .borrow_mut()
                .config
                .session_rules
                .entry(sname.clone())
                .or_default()
                .force
                .insert(opt.id.clone(), val);
            ds.close();
            c.mark_dirty();
            c.rebuild_current_view();
            c.toast(&format!("Added force rule for '{}'", opt.name));
        }
    });

    dialog.present(Some(&ctrl.window));
}

/// Dialog for both adding a new choice remap (`existing = None`) and editing an existing one
/// (`existing = Some((option_id, from_id, to_id))`).
fn show_remap_rule_dialog(
    ctrl: &Rc<AppController>,
    session_name: &str,
    choice_options: &[OptionDef],
    existing: Option<(String, String, String)>,
) {
    if choice_options.is_empty() {
        return;
    }

    let is_edit = existing.is_some();
    let dialog = adw::Dialog::builder()
        .title(if is_edit {
            format!("Edit Choice Remap — {session_name}")
        } else {
            format!("Add Choice Remap — {session_name}")
        })
        .content_width(440)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel_btn = gtk::Button::with_label("Cancel");
    let save_btn = gtk::Button::builder()
        .label(if is_edit { "Save Remap" } else { "Add Remap" })
        .css_classes(["suggested-action"])
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&save_btn);
    toolbar.add_top_bar(&header);

    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .description("Remap one choice value to another whenever this session is active.")
        .build();

    let initial_opt_idx = existing
        .as_ref()
        .and_then(|(oid, _, _)| choice_options.iter().position(|o| &o.id == oid))
        .unwrap_or(0);

    let opt_labels: Vec<String> = choice_options
        .iter()
        .map(|o| format!("{} ({})", o.name, o.id))
        .collect();
    let opt_refs: Vec<&str> = opt_labels.iter().map(String::as_str).collect();
    let opt_row = adw::ComboRow::builder()
        .title("Choice Option")
        .model(&gtk::StringList::new(&opt_refs))
        .selected(initial_opt_idx as u32)
        .build();

    let from_row = adw::ComboRow::builder().title("When Choice Is").build();
    let to_row = adw::ComboRow::builder().title("Remap To").build();

    let sync_choices = {
        let opts = choice_options.to_vec();
        let fr = from_row.clone();
        let tr = to_row.clone();
        move |idx: usize, prefill: Option<(&str, &str)>| {
            let Some(opt) = opts.get(idx) else { return };
            let clabels: Vec<String> = opt
                .choices
                .iter()
                .map(|c| format!("{} ({})", c.label, c.id))
                .collect();
            let crefs: Vec<&str> = clabels.iter().map(String::as_str).collect();
            fr.set_model(Some(&gtk::StringList::new(&crefs)));
            tr.set_model(Some(&gtk::StringList::new(&crefs)));

            let from_sel = prefill
                .and_then(|(f, _)| opt.choices.iter().position(|c| c.id == f))
                .unwrap_or(0);
            let to_sel = prefill
                .and_then(|(_, t)| opt.choices.iter().position(|c| c.id == t))
                .unwrap_or(if opt.choices.len() > 1 { 1 } else { 0 });
            fr.set_selected(from_sel as u32);
            tr.set_selected(to_sel as u32);
        }
    };

    sync_choices(
        initial_opt_idx,
        existing.as_ref().map(|(_, f, t)| (f.as_str(), t.as_str())),
    );

    opt_row.connect_selected_notify(move |combo| {
        sync_choices(combo.selected() as usize, None);
    });

    group.add(&opt_row);
    group.add(&from_row);
    group.add(&to_row);
    page.add(&group);
    toolbar.set_content(Some(&page));
    dialog.set_child(Some(&toolbar));

    let dc = dialog.clone();
    cancel_btn.connect_clicked(move |_| {
        dc.close();
    });

    let c = ctrl.clone();
    let sname = session_name.to_string();
    let opts_add = choice_options.to_vec();
    let or_c = opt_row.clone();
    let fr_c = from_row.clone();
    let tr_c = to_row.clone();
    let ds = dialog.clone();
    let existing_for_save = existing;
    save_btn.connect_clicked(move |_| {
        let oidx = or_c.selected() as usize;
        let fidx = fr_c.selected() as usize;
        let tidx = tr_c.selected() as usize;
        if let Some(opt) = opts_add.get(oidx)
            && let (Some(fc), Some(tc)) = (opt.choices.get(fidx), opt.choices.get(tidx))
        {
            {
                let mut st = c.state.borrow_mut();
                let r = st
                    .config
                    .session_rules
                    .entry(sname.clone())
                    .or_default();
                if let Some((old_oid, old_from, _)) = &existing_for_save
                    && (old_oid != &opt.id || old_from != &fc.id)
                {
                    let empty_after = if let Some(m) = r.remap.get_mut(old_oid) {
                        m.remove(old_from);
                        m.is_empty()
                    } else {
                        false
                    };
                    if empty_after {
                        r.remap.remove(old_oid);
                    }
                }
                r.remap
                    .entry(opt.id.clone())
                    .or_default()
                    .insert(fc.id.clone(), tc.id.clone());
            }
            ds.close();
            c.mark_dirty();
            c.rebuild_current_view();
            c.toast(&format!(
                "{} remap: {} → {}",
                if is_edit { "Updated" } else { "Added" },
                fc.id,
                tc.id
            ));
        }
    });

    dialog.present(Some(&ctrl.window));
}

fn show_add_force_hook_dialog(
    ctrl: &Rc<AppController>,
    session_name: &str,
    unforced_hooks: &[HookDef],
) {
    if unforced_hooks.is_empty() {
        return;
    }

    let dialog = adw::Dialog::builder()
        .title(format!("Add Hook Rule — {session_name}"))
        .content_width(440)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel_btn = gtk::Button::with_label("Cancel");
    let add_btn = gtk::Button::builder()
        .label("Add Rule")
        .css_classes(["suggested-action"])
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&add_btn);
    toolbar.add_top_bar(&header);

    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .description("Force a lifecycle hook on or off whenever this session is active.")
        .build();

    let hook_labels: Vec<String> = unforced_hooks
        .iter()
        .map(|h| format!("{} ({})", h.name, h.id))
        .collect();
    let hook_refs: Vec<&str> = hook_labels.iter().map(String::as_str).collect();
    let hook_row = adw::ComboRow::builder()
        .title("Hook")
        .model(&gtk::StringList::new(&hook_refs))
        .selected(0)
        .build();

    let val_row = adw::SwitchRow::builder()
        .title("Forced State")
        .subtitle("Disabled")
        .active(false)
        .build();
    val_row.connect_active_notify(|sw| {
        sw.set_subtitle(if sw.is_active() {
            "Enabled"
        } else {
            "Disabled"
        });
    });

    group.add(&hook_row);
    group.add(&val_row);
    page.add(&group);
    toolbar.set_content(Some(&page));
    dialog.set_child(Some(&toolbar));

    let dc = dialog.clone();
    cancel_btn.connect_clicked(move |_| {
        dc.close();
    });

    let c = ctrl.clone();
    let sname = session_name.to_string();
    let hooks_add = unforced_hooks.to_vec();
    let hr_c = hook_row.clone();
    let vr_c = val_row.clone();
    let ds = dialog.clone();
    add_btn.connect_clicked(move |_| {
        let idx = hr_c.selected() as usize;
        if let Some(hook) = hooks_add.get(idx) {
            c.state
                .borrow_mut()
                .config
                .session_rules
                .entry(sname.clone())
                .or_default()
                .force_hooks
                .insert(hook.id.clone(), vr_c.is_active());
            ds.close();
            c.mark_dirty();
            c.rebuild_current_view();
            c.toast(&format!("Added hook rule for '{}'", hook.name));
        }
    });

    dialog.present(Some(&ctrl.window));
}
