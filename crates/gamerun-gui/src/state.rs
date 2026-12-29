use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gamerun_core::config::{
    Config, DEFAULT_PRESET_ID, GameConfig, HookDef, OptionDef, STEAMOS_SESSION_ID,
    default_config_path, last_launch_log_path,
};
use gamerun_core::launchers::{DiscoveredGame, DiscoveryReport, discover_all_games};
use gamerun_core::resolve::{
    ResolveRequest, ResolvedCommand, RuntimeContext, detect_session, resolve_command,
};
use gtk::{gdk_pixbuf, gio, glib};
use gtk4 as gtk;
use libadwaita as adw;

use crate::{preview, sidebar, views};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveView {
    Presets,
    ManageOptions,
    LifecycleHooks,
    SessionRules,
    OptiScaler,
    Proton,
    Game(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherFilterChip {
    All,
    Steam,
    Heroic,
    Custom,
}

pub struct AppState {
    pub config_path: PathBuf,
    pub config: Config,
    pub saved_snapshot: String,
    pub auto_save: bool,

    pub discovery: DiscoveryReport,
    pub active_view: ActiveView,

    pub launcher_filter: LauncherFilterChip,
    pub overrides_only: bool,
    pub hide_steam_tools: bool,
    pub search_query: String,

    pub preview_session: Option<String>,
    pub selected_preset_id: Option<String>,
    pub selected_session_id: String,
    pub selected_proton_target: Option<String>,
    pub selected_proton_source: String,
    pub proton_install_as_latest: bool,
    pub heroic_banner_dismissed: bool,
    pub cover_pixbufs: HashMap<PathBuf, gdk_pixbuf::Pixbuf>,
}

impl AppState {
    pub fn load_initial() -> (Self, Option<String>) {
        let config_path = default_config_path();
        let (config, err_msg) = match Config::load_or_init(&config_path) {
            Ok(cfg) => (cfg, None),
            Err(err) => (
                Config::empty(),
                Some(format!("Failed to load config ({err}); using empty config")),
            ),
        };
        let saved_snapshot = config.to_toml_pretty().unwrap_or_default();
        let discovery = discover_all_games(&config, None);
        let preview_session = detect_session(None, &RuntimeContext::from_system_env());
        let selected_preset_id = Some(DEFAULT_PRESET_ID.to_string());

        (
            Self {
                config_path,
                config,
                saved_snapshot,
                auto_save: false,
                discovery,
                active_view: ActiveView::Presets,
                launcher_filter: LauncherFilterChip::All,
                overrides_only: false,
                hide_steam_tools: true,
                search_query: String::new(),
                preview_session,
                selected_preset_id,
                selected_session_id: STEAMOS_SESSION_ID.to_string(),
                selected_proton_target: None,
                selected_proton_source: gamerun_core::proton::SOURCE_ID_GE_PROTON.to_string(),
                proton_install_as_latest: true,
                heroic_banner_dismissed: false,
                cover_pixbufs: HashMap::new(),
            },
            err_msg,
        )
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.config
            .to_toml_pretty()
            .map(|s| s != self.saved_snapshot)
            .unwrap_or(true)
    }

    pub fn find_discovered_game(&self, key: &str) -> Option<&DiscoveredGame> {
        self.discovery.games.iter().find(|g| g.key == key)
    }

    pub fn game_override_count(&self, key: &str) -> usize {
        self.config
            .games
            .get(key)
            .map(GameConfig::override_count)
            .unwrap_or(0)
    }

    pub fn grouped_options(&self) -> Vec<(String, Vec<(usize, OptionDef)>)> {
        let mut by_group: BTreeMap<String, Vec<(usize, OptionDef)>> = BTreeMap::new();
        for (idx, opt) in self.config.options.iter().enumerate() {
            let group = if opt.group.trim().is_empty() {
                "General".to_string()
            } else {
                opt.group.clone()
            };
            by_group.entry(group).or_default().push((idx, opt.clone()));
        }
        for opts in by_group.values_mut() {
            opts.sort_by_key(|(idx, opt)| (opt.priority, *idx));
        }
        let mut ordered: Vec<(String, Vec<(usize, OptionDef)>)> =
            Vec::with_capacity(by_group.len());
        for key in ["Wrappers", "Environment", "Game Arguments"] {
            if let Some(items) = by_group.remove(key) {
                ordered.push((key.to_string(), items));
            }
        }
        ordered.extend(by_group);
        ordered
    }

    pub fn ordered_hooks(&self) -> Vec<(usize, HookDef)> {
        let mut items: Vec<(usize, HookDef)> = self
            .config
            .hooks
            .iter()
            .enumerate()
            .map(|(i, h)| (i, h.clone()))
            .collect();
        items.sort_by_key(|(idx, h)| (h.priority, *idx));
        items
    }

    /// Available preview session choices: `None` (Default / no session override) first,
    /// followed by `steamos` and any custom session overrides.
    pub fn available_preview_sessions(&self) -> Vec<Option<String>> {
        let mut sessions: Vec<Option<String>> = vec![None];
        for sid in self.config.ordered_session_ids() {
            sessions.push(Some(sid));
        }
        sessions
    }

    pub fn current_invocation_command(&self) -> (String, &'static str) {
        match &self.active_view {
            ActiveView::Game(key) => (
                format!("gamerun --game {key} -- %command%"),
                "Game override",
            ),
            ActiveView::Presets => match self.selected_preset_id.as_deref() {
                Some(pid) if pid != DEFAULT_PRESET_ID => (
                    format!("gamerun --preset {pid} -- %command%"),
                    "Preset override",
                ),
                _ => ("gamerun %command%".to_string(), "Default preset"),
            },
            ActiveView::SessionRules => (
                format!(
                    "gamerun --session {} -- %command%",
                    self.selected_session_id
                ),
                if self.selected_session_id == STEAMOS_SESSION_ID {
                    "Automatic on SteamOS"
                } else {
                    "Session override"
                },
            ),
            ActiveView::ManageOptions
            | ActiveView::LifecycleHooks
            | ActiveView::OptiScaler
            | ActiveView::Proton => ("gamerun %command%".to_string(), "Default preset"),
        }
    }

    pub fn compute_live_preview(&self) -> ResolvedCommand {
        let session = match &self.active_view {
            ActiveView::SessionRules => Some(self.selected_session_id.clone()),
            _ => self.preview_session.clone(),
        };
        let mut req = ResolveRequest {
            session_override: session,
            game_cmd: vec!["%command%".to_string()],
            ..Default::default()
        };

        match &self.active_view {
            ActiveView::Game(key) => {
                req.game_override = Some(key.clone());
            }
            ActiveView::Presets => {
                if let Some(pid) = &self.selected_preset_id {
                    req.preset_override = Some(pid.clone());
                }
            }
            ActiveView::ManageOptions
            | ActiveView::SessionRules
            | ActiveView::LifecycleHooks
            | ActiveView::OptiScaler
            | ActiveView::Proton => {}
        }

        let ctx = RuntimeContext::from_system_env();
        resolve_command(&self.config, &req, &ctx)
    }
}

pub struct AppController {
    pub state: RefCell<AppState>,
    pub window: adw::ApplicationWindow,
    pub toast_overlay: adw::ToastOverlay,
    pub content_title: adw::WindowTitle,
    pub content_bin: adw::Bin,
    pub unsaved_pill: gtk::Label,
    pub save_btn: gtk::Button,

    pub sidebar_nav_list: gtk::ListBox,
    pub sidebar_games_list: gtk::ListBox,
    pub sidebar_steam_tools_box: gtk::Box,
    pub search_entry: gtk::SearchEntry,

    pub preview_session_box: gtk::Box,
    pub preview_scope_pill: gtk::Label,
    pub preview_current_hint: gtk::Label,
    pub preview_current_cmd_label: gtk::Label,
    pub preview_env_label: gtk::Label,
    pub preview_cmd_label: gtk::Label,

    pub activity_revealer: gtk::Revealer,
    pub activity_spinner: gtk::Spinner,
    pub activity_label: gtk::Label,
    pub activity_progress: gtk::ProgressBar,
    pub activity_cancel_btn: gtk::Button,
    pub activity_cancel_flag: RefCell<Option<Arc<AtomicBool>>>,
    pub activity_count: Cell<usize>,
    pub activity_pulse_active: Cell<bool>,

    pub last_rendered_view: RefCell<Option<ActiveView>>,
    pub suppress_sidebar_select: Cell<bool>,
}

impl AppController {
    pub fn toast(&self, msg: &str) {
        let toast = adw::Toast::builder()
            .title(crate::style::esc(msg))
            .timeout(3)
            .build();
        self.toast_overlay.add_toast(toast);
    }

    /// Shows the top activity/progress strip for a background task (indeterminate pulse by default).
    pub fn begin_activity(self: &Rc<Self>, message: &str) {
        let next = self.activity_count.get().saturating_add(1);
        self.activity_count.set(next);
        self.activity_label.set_label(message);
        self.activity_spinner.start();
        self.activity_revealer.set_reveal_child(true);
        self.activity_pulse_active.set(true);

        if next == 1 {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                let Some(ctrl) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if ctrl.activity_count.get() == 0 {
                    return glib::ControlFlow::Break;
                }
                if ctrl.activity_pulse_active.get() {
                    ctrl.activity_progress.pulse();
                }
                glib::ControlFlow::Continue
            });
        }
    }

    /// Updates the message and optional determinate progress fraction (`0.0..=1.0`).
    pub fn update_activity(&self, message: &str, fraction: Option<f64>) {
        self.activity_label.set_label(message);
        if let Some(f) = fraction {
            self.activity_pulse_active.set(false);
            self.activity_progress.set_fraction(f.clamp(0.0, 1.0));
        } else {
            self.activity_pulse_active.set(true);
        }
    }

    /// Shows the top activity/progress strip for a cancellable background task.
    pub fn begin_cancellable_activity(
        self: &Rc<Self>,
        message: &str,
        cancel_flag: Arc<AtomicBool>,
    ) {
        *self.activity_cancel_flag.borrow_mut() = Some(cancel_flag);
        self.activity_cancel_btn.set_sensitive(true);
        self.activity_cancel_btn.set_visible(true);
        self.begin_activity(message);
    }

    pub fn cancel_active_activity(&self) {
        if let Some(flag) = self.activity_cancel_flag.borrow().as_ref() {
            flag.store(true, Ordering::Relaxed);
            self.activity_cancel_btn.set_sensitive(false);
            self.activity_label.set_label("Cancelling…");
        }
    }

    /// Marks one background task complete; hides the progress strip once all tasks finish.
    pub fn end_activity(&self) {
        let next = self.activity_count.get().saturating_sub(1);
        self.activity_count.set(next);
        if next == 0 {
            self.activity_pulse_active.set(false);
            self.activity_spinner.stop();
            self.activity_progress.set_fraction(0.0);
            self.activity_cancel_btn.set_visible(false);
            self.activity_cancel_btn.set_sensitive(true);
            *self.activity_cancel_flag.borrow_mut() = None;
            self.activity_revealer.set_reveal_child(false);
        }
    }

    pub fn copy_to_clipboard(&self, text: &str, toast_msg: &str) {
        let clipboard = self.window.clipboard();
        clipboard.set_text(text);
        self.toast(toast_msg);
    }

    pub fn update_header_dirty_state(&self) {
        let dirty = self.state.borrow().has_unsaved_changes();
        self.unsaved_pill.set_visible(dirty);
        self.save_btn.set_sensitive(dirty);
    }

    pub fn save_config(&self) {
        let result = {
            let st = self.state.borrow();
            st.config
                .save_atomic(&st.config_path)
                .map(|()| st.config.to_toml_pretty().unwrap_or_default())
        };
        match result {
            Ok(snapshot) => {
                self.state.borrow_mut().saved_snapshot = snapshot;
                self.update_header_dirty_state();
                self.toast("Configuration saved");
            }
            Err(err) => {
                self.toast(&format!("Save failed: {err}"));
            }
        }
    }

    pub fn mark_dirty(self: &Rc<Self>) {
        let auto_save = self.state.borrow().auto_save;
        if auto_save {
            self.save_config();
        } else {
            self.update_header_dirty_state();
        }
        preview::refresh_preview(self);
    }

    pub fn refresh_libraries(self: &Rc<Self>, show_toast: bool) {
        let count = {
            let mut st = self.state.borrow_mut();
            let preferred_uid = st.discovery.selected_steam_user_id.clone();
            st.discovery = discover_all_games(&st.config, preferred_uid.as_deref());
            st.discovery.games.len()
        };
        sidebar::rebuild_steam_toolbar(self);
        sidebar::rebuild_games_list(self);
        self.rebuild_current_view();
        if show_toast {
            self.toast(&format!("Discovered {count} games"));
        }
    }

    pub fn navigate_to(self: &Rc<Self>, view: ActiveView) {
        self.state.borrow_mut().active_view = view;
        self.sync_sidebar_selection();
        self.rebuild_current_view();
        preview::refresh_preview(self);
    }

    pub fn sync_sidebar_selection(&self) {
        self.suppress_sidebar_select.set(true);
        let active = self.state.borrow().active_view.clone();
        match &active {
            ActiveView::Presets => {
                self.sidebar_games_list.unselect_all();
                if let Some(row) = self.sidebar_nav_list.row_at_index(0) {
                    self.sidebar_nav_list.select_row(Some(&row));
                }
            }
            ActiveView::ManageOptions => {
                self.sidebar_games_list.unselect_all();
                if let Some(row) = self.sidebar_nav_list.row_at_index(1) {
                    self.sidebar_nav_list.select_row(Some(&row));
                }
            }
            ActiveView::LifecycleHooks => {
                self.sidebar_games_list.unselect_all();
                if let Some(row) = self.sidebar_nav_list.row_at_index(2) {
                    self.sidebar_nav_list.select_row(Some(&row));
                }
            }
            ActiveView::SessionRules => {
                self.sidebar_games_list.unselect_all();
                if let Some(row) = self.sidebar_nav_list.row_at_index(3) {
                    self.sidebar_nav_list.select_row(Some(&row));
                }
            }
            ActiveView::OptiScaler => {
                self.sidebar_games_list.unselect_all();
                if let Some(row) = self.sidebar_nav_list.row_at_index(4) {
                    self.sidebar_nav_list.select_row(Some(&row));
                }
            }
            ActiveView::Proton => {
                self.sidebar_games_list.unselect_all();
                if let Some(row) = self.sidebar_nav_list.row_at_index(5) {
                    self.sidebar_nav_list.select_row(Some(&row));
                }
            }
            ActiveView::Game(key) => {
                self.sidebar_nav_list.unselect_all();
                let mut idx = 0;
                while let Some(row) = self.sidebar_games_list.row_at_index(idx) {
                    if row.widget_name().as_str() == key.as_str() {
                        self.sidebar_games_list.select_row(Some(&row));
                        break;
                    }
                    idx += 1;
                }
            }
        }
        self.suppress_sidebar_select.set(false);
    }

    pub fn rebuild_current_view(self: &Rc<Self>) {
        let active = self.state.borrow().active_view.clone();
        let same_view = self.last_rendered_view.borrow().as_ref() == Some(&active);
        let saved_scroll = if same_view {
            find_scrolled_window(self.content_bin.upcast_ref::<gtk::Widget>())
                .map(|sw| sw.vadjustment().value())
                .filter(|v| *v > 0.0)
        } else {
            None
        };
        *self.last_rendered_view.borrow_mut() = Some(active.clone());

        match active {
            ActiveView::Presets => {
                let (title, subtitle) = {
                    let mut st = self.state.borrow_mut();
                    st.config.ensure_default_preset();
                    if st
                        .selected_preset_id
                        .as_deref()
                        .is_none_or(|id| !st.config.presets.contains_key(id))
                    {
                        st.selected_preset_id = Some(DEFAULT_PRESET_ID.to_string());
                    }
                    let pid = st
                        .selected_preset_id
                        .clone()
                        .unwrap_or_else(|| DEFAULT_PRESET_ID.to_string());
                    let pname = st
                        .config
                        .presets
                        .get(&pid)
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| pid.clone());
                    let sub = if pid == DEFAULT_PRESET_ID {
                        "Default profile · Used unless a game or --preset overrides it".to_string()
                    } else {
                        format!("Preset · gamerun --preset {pid} --")
                    };
                    (format!("Preset: {pname}"), sub)
                };
                self.content_title.set_title(&title);
                self.content_title.set_subtitle(&subtitle);
                let widget = views::presets::build(self);
                self.content_bin.set_child(Some(&widget));
            }
            ActiveView::ManageOptions => {
                self.content_title.set_title("Manage Options");
                self.content_title
                    .set_subtitle("Dynamic toggles, choices, wrappers, and CLI flags");
                let widget = views::options::build(self);
                self.content_bin.set_child(Some(&widget));
            }
            ActiveView::LifecycleHooks => {
                self.content_title.set_title("Manage Hooks");
                self.content_title
                    .set_subtitle("Reusable start and stop hooks enabled per preset");
                let widget = views::hooks::build(self);
                self.content_bin.set_child(Some(&widget));
            }
            ActiveView::SessionRules => {
                let (title, subtitle) = {
                    let mut st = self.state.borrow_mut();
                    let sid = st.selected_session_id.clone();
                    if sid != STEAMOS_SESSION_ID && !st.config.session_rules.contains_key(&sid) {
                        st.selected_session_id = STEAMOS_SESSION_ID.to_string();
                    }
                    let active_sid = st.selected_session_id.clone();
                    if active_sid == STEAMOS_SESSION_ID {
                        (
                            "Session: SteamOS".to_string(),
                            "Automatic · Applied when running on SteamOS / Gamescope".to_string(),
                        )
                    } else {
                        (
                            format!("Session: {active_sid}"),
                            format!("CLI override · gamerun --session {active_sid} --"),
                        )
                    }
                };
                self.content_title.set_title(&title);
                self.content_title.set_subtitle(&subtitle);
                let widget = views::session_rules::build(self);
                self.content_bin.set_child(Some(&widget));
            }
            ActiveView::OptiScaler => {
                self.content_title.set_title("OptiScaler");
                self.content_title
                    .set_subtitle("Global defaults, version channels, Frame Gen, and shortcuts");
                let widget = views::optiscaler::build(self);
                self.content_bin.set_child(Some(&widget));
            }
            ActiveView::Proton => {
                self.content_title.set_title("Proton Versions");
                self.content_title
                    .set_subtitle("Download, manage, and assign Steam & Heroic Proton builds");
                let widget = views::proton::build(self);
                self.content_bin.set_child(Some(&widget));
            }
            ActiveView::Game(key) => {
                let title = {
                    let st = self.state.borrow();
                    st.config
                        .games
                        .get(&key)
                        .and_then(|g| g.name.as_deref())
                        .filter(|s| !s.trim().is_empty())
                        .map(ToOwned::to_owned)
                        .or_else(|| st.find_discovered_game(&key).map(|g| g.name.clone()))
                        .unwrap_or_else(|| key.clone())
                };
                self.content_title.set_title(&title);
                self.content_title.set_subtitle(&key);
                let widget = views::game::build(self, &key);
                self.content_bin.set_child(Some(&widget));
            }
        }
        if let Some(scroll_y) = saved_scroll
            && let Some(sw) = find_scrolled_window(self.content_bin.upcast_ref::<gtk::Widget>())
        {
            let adj = sw.vadjustment();
            let max_now = (adj.upper() - adj.page_size()).max(0.0);
            if max_now > 0.0 {
                adj.set_value(scroll_y.min(max_now));
            } else {
                // GTK4 populates vadjustment upper/page_size during the next frame layout pass;
                // restore once as soon as the real height is computed (before painting).
                let restored = Rc::new(Cell::new(false));
                let restored_c = restored.clone();
                adj.connect_changed(move |a| {
                    if restored_c.get() {
                        return;
                    }
                    let max_val = (a.upper() - a.page_size()).max(0.0);
                    if max_val > 0.0 {
                        restored_c.set(true);
                        a.set_value(scroll_y.min(max_val));
                    }
                });
            }
        }
        preview::refresh_preview(self);
    }

    pub fn open_config_file(&self) {
        let path = self.state.borrow().config_path.clone();
        self.open_path_externally(&path, "config.toml");
    }

    pub fn open_last_launch_log(&self) {
        let path = last_launch_log_path();
        self.open_path_externally(&path, "last_launch.log");
    }

    pub fn open_path_externally(&self, path: &Path, label: &str) {
        if !path.exists() {
            self.toast(&format!("{label} does not exist yet"));
            return;
        }
        let file = gio::File::for_path(path);
        let launcher = gtk::FileLauncher::new(Some(&file));
        launcher.launch(Some(&self.window), gio::Cancellable::NONE, |_| {});
    }
}

fn find_scrolled_window(widget: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
    if let Some(sw) = widget.downcast_ref::<gtk::ScrolledWindow>()
        && sw.vscrollbar_policy() != gtk::PolicyType::Never
    {
        return Some(sw.clone());
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        if let Some(found) = find_scrolled_window(&c) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}
