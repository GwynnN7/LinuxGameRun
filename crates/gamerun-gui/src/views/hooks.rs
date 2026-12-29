use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gamerun_core::config::{Config, HookDef};
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;

use crate::sidebar;
use crate::state::AppController;
use crate::style::{
    WidePreferencesPage, build_command_list_expander, esc, make_icon_label_button, make_pill,
};

pub fn build(ctrl: &Rc<AppController>) -> gtk::Widget {
    let page = WidePreferencesPage::new();

    let (ordered_hooks, hook_settings) = {
        let st = ctrl.state.borrow();
        (st.ordered_hooks(), st.config.hook_settings.clone())
    };

    // 1. Hook Catalog (mirrors Manage Options)
    let catalog_group = adw::PreferencesGroup::builder()
        .title("Hook Catalog")
        .description("Reusable start and stop hooks toggled per preset. Use ↑ / ↓ to reorder.")
        .build();

    let new_btn = make_icon_label_button("list-add-symbolic", "New Hook");
    new_btn.add_css_class("suggested-action");
    new_btn.set_valign(gtk::Align::Center);
    {
        let c = ctrl.clone();
        new_btn.connect_clicked(move |_| {
            let new_hook = {
                let st = c.state.borrow();
                let mut idx = st.config.hooks.len() + 1;
                let mut id = format!("hook-{idx}");
                while st.config.find_hook(&id).is_some() {
                    idx += 1;
                    id = format!("hook-{idx}");
                }
                HookDef::new(&id, "New Hook")
            };
            show_hook_editor_dialog(&c, new_hook, true);
        });
    }
    catalog_group.set_header_suffix(Some(&new_btn));

    let total_hooks = ordered_hooks.len();
    if total_hooks == 0 {
        let empty_row = adw::ActionRow::builder()
            .title("No hooks defined yet")
            .subtitle("Click \"New Hook\" above to create a reusable start/stop hook.")
            .subtitle_lines(2)
            .build();
        empty_row.set_sensitive(false);
        catalog_group.add(&empty_row);
    } else {
        for (pos, (_, hook)) in ordered_hooks.into_iter().enumerate() {
            let title_markup = format!(
                "{}  <span size=\"small\" alpha=\"55%\">{}</span>",
                esc(&hook.name),
                esc(&hook.id)
            );

            let mut sub_parts = Vec::new();
            if let Some(desc) = hook.description.as_deref().filter(|s| !s.trim().is_empty()) {
                sub_parts.push(desc.to_string());
            }
            sub_parts.push(format_hook_counts(&hook));
            let subtitle = sub_parts.join(" · ");

            let row = adw::ActionRow::builder()
                .title(title_markup)
                .subtitle(esc(&subtitle))
                .title_lines(2)
                .subtitle_lines(2)
                .activatable(true)
                .build();

            if !hook.on_start.is_empty() {
                row.add_suffix(&make_pill("Start", Some("gamerun-pill-accent")));
            }
            if !hook.on_end.is_empty() {
                row.add_suffix(&make_pill("End", Some("gamerun-pill-success")));
            }

            if total_hooks > 1 {
                let up_btn = gtk::Button::builder()
                    .icon_name("go-up-symbolic")
                    .tooltip_text("Move earlier")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .sensitive(pos > 0)
                    .build();
                {
                    let c = ctrl.clone();
                    let hid = hook.id.clone();
                    up_btn.connect_clicked(move |_| {
                        if move_hook(&mut c.state.borrow_mut().config, &hid, -1) {
                            c.mark_dirty();
                            let c2 = c.clone();
                            glib::idle_add_local_once(move || c2.rebuild_current_view());
                        }
                    });
                }

                let down_btn = gtk::Button::builder()
                    .icon_name("go-down-symbolic")
                    .tooltip_text("Move later")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .sensitive(pos + 1 < total_hooks)
                    .build();
                {
                    let c = ctrl.clone();
                    let hid = hook.id.clone();
                    down_btn.connect_clicked(move |_| {
                        if move_hook(&mut c.state.borrow_mut().config, &hid, 1) {
                            c.mark_dirty();
                            let c2 = c.clone();
                            glib::idle_add_local_once(move || c2.rebuild_current_view());
                        }
                    });
                }

                row.add_suffix(&up_btn);
                row.add_suffix(&down_btn);
            }

            let edit_btn = gtk::Button::builder()
                .icon_name("document-edit-symbolic")
                .tooltip_text("Edit hook")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let del_btn = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("Delete hook")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();

            {
                let c = ctrl.clone();
                let h = hook.clone();
                edit_btn.connect_clicked(move |_| show_hook_editor_dialog(&c, h.clone(), false));
            }
            {
                let c = ctrl.clone();
                let h = hook.clone();
                row.connect_activated(move |_| show_hook_editor_dialog(&c, h.clone(), false));
            }
            {
                let c = ctrl.clone();
                let hid = hook.id.clone();
                let hname = hook.name.clone();
                del_btn.connect_clicked(move |_| show_delete_hook_alert(&c, &hid, &hname));
            }

            row.add_suffix(&edit_btn);
            row.add_suffix(&del_btn);
            catalog_group.add(&row);
        }
    }

    page.add(&catalog_group);

    // 2. Execution Settings (timing & safety limits)
    let settings_group = adw::PreferencesGroup::builder()
        .title("Execution Settings")
        .description(
            "Runs sequentially on first game launch and after the last game exits. Failed or timed-out commands are skipped.",
        )
        .build();

    let delay_adj = gtk::Adjustment::new(
        hook_settings.end_delay_ms as f64,
        0.0,
        60_000.0,
        500.0,
        1_000.0,
        0.0,
    );
    let delay_row = adw::SpinRow::builder()
        .title("End Delay (ms)")
        .subtitle("Grace period before running On Game End hooks")
        .subtitle_lines(2)
        .adjustment(&delay_adj)
        .digits(0)
        .build();
    {
        let c = ctrl.clone();
        delay_row.connect_value_notify(move |sr| {
            let val = sr.value().round().max(0.0) as u64;
            {
                let mut st = c.state.borrow_mut();
                if st.config.hook_settings.end_delay_ms == val {
                    return;
                }
                st.config.hook_settings.end_delay_ms = val;
            }
            c.mark_dirty();
        });
    }
    settings_group.add(&delay_row);

    let timeout_adj = gtk::Adjustment::new(
        hook_settings.command_timeout_ms as f64,
        500.0,
        60_000.0,
        500.0,
        1_000.0,
        0.0,
    );
    let timeout_row = adw::SpinRow::builder()
        .title("Per-Command Timeout (ms)")
        .subtitle(
            "Max time to wait before skipping the command (interactive prompts fail immediately)",
        )
        .subtitle_lines(2)
        .adjustment(&timeout_adj)
        .digits(0)
        .build();
    {
        let c = ctrl.clone();
        timeout_row.connect_value_notify(move |sr| {
            let val = sr.value().round().max(100.0) as u64;
            {
                let mut st = c.state.borrow_mut();
                if st.config.hook_settings.command_timeout_ms == val {
                    return;
                }
                st.config.hook_settings.command_timeout_ms = val;
            }
            c.mark_dirty();
        });
    }
    settings_group.add(&timeout_row);
    page.add(&settings_group);

    page.upcast()
}

pub fn format_hook_counts(hook: &HookDef) -> String {
    let s = hook.on_start.len();
    let e = hook.on_end.len();
    match (s, e) {
        (0, 0) => "No commands".to_string(),
        (s, 0) => format!("{s} start command{}", if s == 1 { "" } else { "s" }),
        (0, e) => format!("{e} end command{}", if e == 1 { "" } else { "s" }),
        (s, e) => format!("{s} start · {e} end"),
    }
}

fn move_hook(config: &mut Config, hook_id: &str, delta: isize) -> bool {
    let mut entries: Vec<(usize, i32, String)> = config
        .hooks
        .iter()
        .enumerate()
        .map(|(idx, h)| (idx, h.priority, h.id.clone()))
        .collect();
    entries.sort_by_key(|(idx, prio, _)| (*prio, *idx));

    let Some(cur_pos) = entries.iter().position(|(_, _, id)| id == hook_id) else {
        return false;
    };
    let target_pos = cur_pos as isize + delta;
    if target_pos < 0 || (target_pos as usize) >= entries.len() {
        return false;
    }
    entries.swap(cur_pos, target_pos as usize);

    let mut reordered: Vec<HookDef> = Vec::with_capacity(entries.len());
    for (rank, (_, _, id)) in entries.into_iter().enumerate() {
        if let Some(mut h) = config.find_hook(&id).cloned() {
            h.priority = (rank as i32) * 10;
            reordered.push(h);
        }
    }
    config.hooks = reordered;
    true
}

fn next_hook_priority(config: &Config) -> i32 {
    config
        .hooks
        .iter()
        .map(|h| h.priority)
        .max()
        .map(|m| m + 10)
        .unwrap_or(0)
}

fn show_delete_hook_alert(ctrl: &Rc<AppController>, hook_id: &str, hook_name: &str) {
    let refs = ctrl.state.borrow().config.count_hook_references(hook_id);
    let body = if refs.total() > 0 {
        format!(
            "\"{hook_name}\" ({hook_id}) is referenced by {} preset(s), {} game(s), and {} session rule(s).\n\nDeleting it will clean up all orphan references.",
            refs.presets, refs.games, refs.session_rules
        )
    } else {
        format!("Delete hook \"{hook_name}\" ({hook_id})? No presets, games, or session rules reference it.")
    };

    let alert = adw::AlertDialog::builder()
        .heading("Delete Hook?")
        .body(&body)
        .default_response("cancel")
        .close_response("cancel")
        .build();
    alert.add_response("cancel", "Cancel");
    alert.add_response("delete", "Delete & Clean Up");
    alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);

    let c = ctrl.clone();
    let hid = hook_id.to_string();
    alert.connect_response(None, move |_, resp| {
        if resp == "delete" {
            c.state.borrow_mut().config.delete_hook_and_cleanup(&hid);
            c.mark_dirty();
            sidebar::rebuild_games_list(&c);
            c.rebuild_current_view();
            c.toast(&format!("Deleted hook '{hid}'"));
        }
    });
    alert.present(Some(&ctrl.window));
}

fn show_hook_editor_dialog(ctrl: &Rc<AppController>, initial: HookDef, is_new: bool) {
    let dialog = adw::Dialog::builder()
        .title(if is_new { "New Hook" } else { "Edit Hook" })
        .content_width(600)
        .content_height(620)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel_btn = gtk::Button::with_label("Cancel");
    let save_btn = gtk::Button::builder()
        .label(if is_new { "Create Hook" } else { "Save Hook" })
        .css_classes(["suggested-action"])
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&save_btn);
    toolbar.add_top_bar(&header);

    let original_id = initial.id.clone();
    let draft = Rc::new(RefCell::new(initial));
    let id_manually_edited = Rc::new(Cell::new(!is_new));
    let content_bin = adw::Bin::new();
    let error_banner = adw::Banner::builder().revealed(false).build();

    let wrapper = gtk::Box::new(gtk::Orientation::Vertical, 0);
    wrapper.append(&error_banner);
    content_bin.set_vexpand(true);
    wrapper.append(&content_bin);
    toolbar.set_content(Some(&wrapper));
    dialog.set_child(Some(&toolbar));

    type RebuildCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
    let rebuild_fn: RebuildCallback = Rc::new(RefCell::new(None));
    {
        let rebuild_cell = rebuild_fn.clone();
        let draft_rc = draft.clone();
        let bin_rc = content_bin.clone();
        let manual_rc = id_manually_edited.clone();

        let func: Rc<dyn Fn()> = Rc::new(move || {
            let trigger_rebuild: Rc<dyn Fn()> = {
                let rc = rebuild_cell.clone();
                Rc::new(move || {
                    let rc2 = rc.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(f) = rc2.borrow().as_ref().cloned() {
                            f();
                        }
                    });
                })
            };

            let page = build_hook_editor_page(&draft_rc, &manual_rc, trigger_rebuild);
            bin_rc.set_child(Some(&page));
        });

        *rebuild_fn.borrow_mut() = Some(func.clone());
        func();
    }

    let d_cancel = dialog.clone();
    cancel_btn.connect_clicked(move |_| {
        d_cancel.close();
    });

    let c = ctrl.clone();
    let d_save = dialog.clone();
    let draft_save = draft.clone();
    let err_b = error_banner.clone();
    save_btn.connect_clicked(move |_| {
        let mut hook = draft_save.borrow().clone();
        hook.id = hook.id.trim().to_string();
        hook.name = hook.name.trim().to_string();

        if hook.id.is_empty() {
            err_b.set_title("Hook ID cannot be empty.");
            err_b.set_revealed(true);
            return;
        }
        if hook.name.is_empty() {
            hook.name = hook.id.clone();
        }

        {
            let mut st = c.state.borrow_mut();
            if is_new {
                if st.config.find_hook(&hook.id).is_some() {
                    err_b.set_title(&format!("Hook ID '{}' already exists.", hook.id));
                    err_b.set_revealed(true);
                    return;
                }
                hook.priority = next_hook_priority(&st.config);
                st.config.hooks.push(hook.clone());
            } else {
                if hook.id != original_id {
                    if st.config.find_hook(&hook.id).is_some() {
                        err_b.set_title(&format!("Hook ID '{}' already exists.", hook.id));
                        err_b.set_revealed(true);
                        return;
                    }
                    st.config.rename_hook_id(&original_id, &hook.id);
                }
                if let Some(existing) = st.config.find_hook_mut(&hook.id) {
                    *existing = hook.clone();
                }
            }
        }

        d_save.close();
        c.mark_dirty();
        c.rebuild_current_view();
        c.toast(if is_new {
            "Created hook"
        } else {
            "Updated hook"
        });
    });

    dialog.present(Some(&ctrl.window));
}

fn build_hook_editor_page(
    draft: &Rc<RefCell<HookDef>>,
    id_manually_edited: &Rc<Cell<bool>>,
    trigger_rebuild: Rc<dyn Fn()>,
) -> adw::PreferencesPage {
    let snap = draft.borrow().clone();
    let page = adw::PreferencesPage::new();

    // 1. Identity & Metadata (Display Name -> ID -> Description)
    let meta_group = adw::PreferencesGroup::builder().title("General").build();

    let name_row = adw::EntryRow::builder()
        .title("Display Name")
        .text(&snap.name)
        .build();
    let id_row = adw::EntryRow::builder()
        .title("ID")
        .text(&snap.id)
        .build();

    let suppress_id_mark = Rc::new(Cell::new(false));
    {
        let d = draft.clone();
        let ir = id_row.clone();
        let manual = id_manually_edited.clone();
        let suppress = suppress_id_mark.clone();
        name_row.connect_changed(move |e| {
            let text = e.text().to_string();
            d.borrow_mut().name = text.clone();
            if !manual.get() {
                let slug = gamerun_core::config::sanitize_slug(&text);
                if !slug.is_empty() {
                    suppress.set(true);
                    ir.set_text(&slug);
                    d.borrow_mut().id = slug;
                    suppress.set(false);
                }
            }
        });
    }
    {
        let d = draft.clone();
        let manual = id_manually_edited.clone();
        let suppress = suppress_id_mark.clone();
        id_row.connect_changed(move |e| {
            if !suppress.get() {
                manual.set(true);
            }
            d.borrow_mut().id = e.text().to_string();
        });
    }

    let desc_row = adw::EntryRow::builder()
        .title("Description")
        .text(snap.description.as_deref().unwrap_or(""))
        .build();
    {
        let d = draft.clone();
        desc_row.connect_changed(move |e| {
            let t = e.text().to_string();
            d.borrow_mut().description = if t.trim().is_empty() { None } else { Some(t) };
        });
    }

    meta_group.add(&name_row);
    meta_group.add(&id_row);
    meta_group.add(&desc_row);
    page.add(&meta_group);

    // 2. CLI Flag
    let beh_group = adw::PreferencesGroup::builder()
        .title("CLI")
        .build();

    let flag_row = adw::EntryRow::builder()
        .title("CLI Flag (optional)")
        .text(snap.cli_flag.as_deref().unwrap_or(""))
        .build();
    {
        let d = draft.clone();
        flag_row.connect_changed(move |e| {
            let clean = e.text().trim().trim_start_matches('-').to_string();
            d.borrow_mut().cli_flag = if clean.is_empty() { None } else { Some(clean) };
        });
    }
    beh_group.add(&flag_row);
    page.add(&beh_group);

    // 3. Commands
    let cmds_group = adw::PreferencesGroup::builder()
        .title("Shell Commands")
        .description(
            "Executed in order. Placeholders supported: {home}, {session}, {game}.",
        )
        .build();

    cmds_group.add(&build_command_list_expander(
        "On Game Start",
        "Run when the first active game launches",
        "command -v lact >/dev/null 2>&1 && lact cli profile set Gaming",
        &snap.on_start,
        {
            let d = draft.clone();
            Rc::new(move |cmds| d.borrow_mut().on_start = cmds)
        },
        trigger_rebuild.clone(),
    ));

    cmds_group.add(&build_command_list_expander(
        "On Game End",
        "Run after the last active game exits",
        "command -v lact >/dev/null 2>&1 && lact cli profile set Default",
        &snap.on_end,
        {
            let d = draft.clone();
            Rc::new(move |cmds| d.borrow_mut().on_end = cmds)
        },
        trigger_rebuild,
    ));

    page.add(&cmds_group);
    page
}
