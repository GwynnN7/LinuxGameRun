use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{GamerunError, Result};
use crate::optiscaler::{OptiScalerGameConfig, OptiScalerGlobalConfig};
use crate::proton::ProtonConfig;

pub const SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_PRESET_ID: &str = "default";
pub const DEFAULT_PRESET_NAME: &str = "Default";
pub const STEAMOS_SESSION_ID: &str = "steamos";

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OverrideValue {
    Bool(bool),
    Choice(String),
}

impl Default for OverrideValue {
    fn default() -> Self {
        Self::Bool(false)
    }
}

impl OverrideValue {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            Self::Choice(_) => None,
        }
    }

    pub fn as_choice(&self) -> Option<&str> {
        match self {
            Self::Choice(s) => Some(s.as_str()),
            Self::Bool(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OptionKind {
    #[default]
    Toggle,
    Choice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Global,
    Outer,
    Env,
    Inner,
    GameArgs,
}

impl Slot {
    pub const ALL: [Slot; 5] = [
        Slot::Global,
        Slot::Outer,
        Slot::Env,
        Slot::Inner,
        Slot::GameArgs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Slot::Global => "global",
            Slot::Outer => "outer",
            Slot::Env => "env",
            Slot::Inner => "inner",
            Slot::GameArgs => "game_args",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Slot::Global => "Global",
            Slot::Outer => "Outer",
            Slot::Env => "Environment Variables",
            Slot::Inner => "Inner",
            Slot::GameArgs => "Game Arguments",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct InjectArgs {
    pub target: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ChoiceDef {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_flag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<Slot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inject_args: Option<InjectArgs>,
}

/// Dynamic option definition.
/// Note: scalar & array fields MUST precede table/map/array-of-table fields
/// so `toml::to_string_pretty` never fails with `ValueAfterTable`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionDef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub kind: OptionKind,
    #[serde(default)]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_flag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<Slot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off_args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub on_env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub off_env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inject_args: Option<InjectArgs>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<ChoiceDef>,
}

impl OptionDef {
    /// Neutral value when an option is not explicitly configured in a preset.
    pub fn unset_value(&self) -> OverrideValue {
        match self.kind {
            OptionKind::Toggle => OverrideValue::Bool(false),
            OptionKind::Choice => OverrideValue::Choice(
                self.choices
                    .first()
                    .map(|c| c.id.clone())
                    .unwrap_or_default(),
            ),
        }
    }

    pub fn new_toggle(
        id: impl Into<String>,
        name: impl Into<String>,
        group: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            group: group.into(),
            description: None,
            kind: OptionKind::Toggle,
            priority: 10,
            cli_flag: None,
            slot: None,
            on_args: Vec::new(),
            off_args: Vec::new(),
            on_env: BTreeMap::new(),
            off_env: BTreeMap::new(),
            inject_args: None,
            choices: Vec::new(),
        }
    }

    pub fn new_choice(
        id: impl Into<String>,
        name: impl Into<String>,
        group: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            group: group.into(),
            description: None,
            kind: OptionKind::Choice,
            priority: 10,
            cli_flag: None,
            slot: None,
            on_args: Vec::new(),
            off_args: Vec::new(),
            on_env: BTreeMap::new(),
            off_env: BTreeMap::new(),
            inject_args: None,
            choices: vec![ChoiceDef {
                id: "off".to_string(),
                label: "Disabled".to_string(),
                ..Default::default()
            }],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PathsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heroic_config: Option<String>,
}

impl PathsConfig {
    pub fn is_empty(&self) -> bool {
        self.steam_root
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
            && self
                .heroic_config
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
    }

    pub fn steam_root_override(&self) -> Option<PathBuf> {
        self.steam_root
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }

    pub fn heroic_config_override(&self) -> Option<PathBuf> {
        self.heroic_config
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }
}

pub const DEFAULT_HOOK_TIMEOUT_MS: u64 = 5_000;

fn default_hook_timeout_ms() -> u64 {
    DEFAULT_HOOK_TIMEOUT_MS
}

fn is_default_hook_timeout(v: &u64) -> bool {
    *v == DEFAULT_HOOK_TIMEOUT_MS
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

/// Global execution timing and safety limits for lifecycle hooks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookSettings {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub end_delay_ms: u64,
    #[serde(
        default = "default_hook_timeout_ms",
        skip_serializing_if = "is_default_hook_timeout"
    )]
    pub command_timeout_ms: u64,
}

impl Default for HookSettings {
    fn default() -> Self {
        Self {
            end_delay_ms: 0,
            command_timeout_ms: DEFAULT_HOOK_TIMEOUT_MS,
        }
    }
}

impl HookSettings {
    pub fn is_default(&self) -> bool {
        self.end_delay_ms == 0 && self.command_timeout_ms == DEFAULT_HOOK_TIMEOUT_MS
    }
}

/// Reusable lifecycle hook definition (toggled per preset and optionally overridden per game).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookDef {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_flag: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_start: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_end: Vec<String>,
}

impl HookDef {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: None,
            priority: 10,
            cli_flag: None,
            on_start: Vec::new(),
            on_end: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SessionRule {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub force: BTreeMap<String, OverrideValue>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remap: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub force_hooks: BTreeMap<String, bool>,
}

impl SessionRule {
    pub fn is_empty(&self) -> bool {
        self.force.is_empty() && self.remap.is_empty() && self.force_hooks.is_empty()
    }
}

/// Launch profile. Scalar & array fields MUST precede map fields for TOML serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PresetConfig {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_outer_wrappers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_inner_wrappers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_game_args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, OverrideValue>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub custom_env: BTreeMap<String, String>,
}

impl PresetConfig {
    pub fn new_default() -> Self {
        Self {
            name: DEFAULT_PRESET_NAME.to_string(),
            ..Default::default()
        }
    }

    pub fn is_hook_enabled(&self, hook_id: &str) -> bool {
        self.hooks.iter().any(|h| h == hook_id)
    }

    pub fn set_hook_enabled(&mut self, hook_id: &str, enabled: bool) {
        if enabled {
            if !self.is_hook_enabled(hook_id) {
                self.hooks.push(hook_id.to_string());
                self.hooks.sort();
            }
        } else {
            self.hooks.retain(|h| h != hook_id);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GameConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_outer_wrappers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_inner_wrappers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_game_args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, OverrideValue>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hook_overrides: BTreeMap<String, bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub custom_env: BTreeMap<String, String>,
    #[serde(
        default,
        skip_serializing_if = "OptiScalerGameConfig::is_none_or_empty"
    )]
    pub optiscaler: Option<OptiScalerGameConfig>,
}

impl GameConfig {
    pub fn effective_preset(&self) -> Option<&str> {
        self.preset
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Returns `true` if this game has no preset, overrides, custom additions, or OptiScaler
    /// settings (ignoring a cached display `name`).
    pub fn has_no_settings(&self) -> bool {
        self.effective_preset().is_none()
            && self.custom_outer_wrappers.is_empty()
            && self.custom_inner_wrappers.is_empty()
            && self.custom_game_args.is_empty()
            && self.overrides.is_empty()
            && self.hook_overrides.is_empty()
            && self.custom_env.is_empty()
            && OptiScalerGameConfig::is_none_or_empty(&self.optiscaler)
    }

    pub fn is_empty(&self) -> bool {
        self.name.as_deref().is_none_or(|s| s.trim().is_empty()) && self.has_no_settings()
    }

    /// Counts per-game single overrides (excluding assigned preset and OptiScaler toggle).
    pub fn override_count(&self) -> usize {
        self.overrides.len()
            + self.hook_overrides.len()
            + self.custom_env.len()
            + self.custom_outer_wrappers.len()
            + self.custom_inner_wrappers.len()
            + self.custom_game_args.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "PathsConfig::is_empty")]
    pub paths: PathsConfig,
    #[serde(default, skip_serializing_if = "HookSettings::is_default")]
    pub hook_settings: HookSettings,
    #[serde(default, skip_serializing_if = "OptiScalerGlobalConfig::is_default")]
    pub optiscaler: OptiScalerGlobalConfig,
    #[serde(default, skip_serializing_if = "ProtonConfig::is_default")]
    pub proton: ProtonConfig,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub session_rules: BTreeMap<String, SessionRule>,
    #[serde(default)]
    pub options: Vec<OptionDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<HookDef>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub presets: BTreeMap<String, PresetConfig>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub games: BTreeMap<String, GameConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self::empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OptionReferenceCounts {
    pub presets: usize,
    pub games: usize,
    pub session_rules: usize,
    pub inject_targets: usize,
}

impl OptionReferenceCounts {
    pub fn total(&self) -> usize {
        self.presets + self.games + self.session_rules + self.inject_targets
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HookReferenceCounts {
    pub presets: usize,
    pub games: usize,
    pub session_rules: usize,
}

impl HookReferenceCounts {
    pub fn total(&self) -> usize {
        self.presets + self.games + self.session_rules
    }
}

impl Config {
    /// Clean empty valid config (`schema_version = 1`, zero hard-coded options/hooks/games,
    /// with the mandatory `default` preset).
    pub fn empty() -> Self {
        let mut presets = BTreeMap::new();
        presets.insert(DEFAULT_PRESET_ID.to_string(), PresetConfig::new_default());
        Self {
            schema_version: SCHEMA_VERSION,
            paths: PathsConfig::default(),
            hook_settings: HookSettings::default(),
            optiscaler: OptiScalerGlobalConfig::default(),
            proton: ProtonConfig::default(),
            session_rules: BTreeMap::new(),
            options: Vec::new(),
            hooks: Vec::new(),
            presets,
            games: BTreeMap::new(),
        }
    }

    /// Guarantees the mandatory `default` preset always exists.
    pub fn ensure_default_preset(&mut self) {
        self.presets
            .entry(DEFAULT_PRESET_ID.to_string())
            .or_insert_with(PresetConfig::new_default);
    }

    /// Returns preset IDs in UI display order (`default` first, then remaining IDs alphabetically).
    pub fn ordered_preset_ids(&self) -> Vec<String> {
        let mut ids = Vec::with_capacity(self.presets.len());
        if self.presets.contains_key(DEFAULT_PRESET_ID) {
            ids.push(DEFAULT_PRESET_ID.to_string());
        }
        for id in self.presets.keys() {
            if id != DEFAULT_PRESET_ID {
                ids.push(id.clone());
            }
        }
        ids
    }

    /// Returns session IDs in UI display order (`steamos` always first, then custom sessions alphabetically).
    pub fn ordered_session_ids(&self) -> Vec<String> {
        let mut ids = vec![STEAMOS_SESSION_ID.to_string()];
        for id in self.session_rules.keys() {
            if id != STEAMOS_SESSION_ID {
                ids.push(id.clone());
            }
        }
        ids
    }

    /// Removes a custom session rule, refusing to delete the built-in `steamos` session.
    pub fn delete_session_rule(&mut self, session_id: &str) -> bool {
        if session_id == STEAMOS_SESSION_ID {
            return false;
        }
        self.session_rules.remove(session_id).is_some()
    }

    pub fn from_toml_str(content: &str, path: &Path) -> Result<Self> {
        let mut cfg: Config =
            toml::from_str(content).map_err(|source| GamerunError::TomlDeserialize {
                path: path.to_path_buf(),
                source,
            })?;
        if cfg.schema_version != SCHEMA_VERSION {
            return Err(GamerunError::UnsupportedSchemaVersion(cfg.schema_version));
        }
        cfg.ensure_default_preset();
        cfg.prune_empty_launcher_games();
        Ok(cfg)
    }

    pub fn to_toml_pretty(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Loads config from `path`. If the file does not exist, initializes an empty valid config
    /// and writes it atomically to `path`.
    pub fn load_or_init(path: &Path) -> Result<Self> {
        if !path.exists() {
            let empty = Self::empty();
            empty.save_atomic(path)?;
            return Ok(empty);
        }
        Self::load(path)
    }

    /// Loads config from `path`, returning an error if missing.
    pub fn load(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path).map_err(|source| GamerunError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&content, path)
    }

    /// Loads config from `path` if it exists, or returns an empty in-memory config without writing.
    pub fn load_or_empty_in_memory(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::empty());
        }
        Self::load(path)
    }

    /// Atomically saves config to `path` (write temp file in same directory, sync, rename).
    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let content = self.to_toml_pretty()?;
        atomic_write(path, content.as_bytes())
    }

    pub fn find_option(&self, id: &str) -> Option<&OptionDef> {
        self.options.iter().find(|opt| opt.id == id)
    }

    pub fn find_option_mut(&mut self, id: &str) -> Option<&mut OptionDef> {
        self.options.iter_mut().find(|opt| opt.id == id)
    }

    pub fn find_hook(&self, id: &str) -> Option<&HookDef> {
        self.hooks.iter().find(|h| h.id == id)
    }

    pub fn find_hook_mut(&mut self, id: &str) -> Option<&mut HookDef> {
        self.hooks.iter_mut().find(|h| h.id == id)
    }

    /// Counts how many presets, games, session rules, and other options' `inject_args` reference `option_id`.
    pub fn count_option_references(&self, option_id: &str) -> OptionReferenceCounts {
        let presets = self
            .presets
            .values()
            .filter(|p| p.overrides.contains_key(option_id))
            .count();
        let games = self
            .games
            .values()
            .filter(|g| g.overrides.contains_key(option_id))
            .count();
        let session_rules = self
            .session_rules
            .values()
            .filter(|r| r.force.contains_key(option_id) || r.remap.contains_key(option_id))
            .count();
        let inject_targets = self
            .options
            .iter()
            .filter(|opt| opt.id != option_id)
            .filter(|opt| {
                opt.inject_args
                    .as_ref()
                    .is_some_and(|inj| inj.target == option_id)
                    || opt.choices.iter().any(|c| {
                        c.inject_args
                            .as_ref()
                            .is_some_and(|inj| inj.target == option_id)
                    })
            })
            .count();

        OptionReferenceCounts {
            presets,
            games,
            session_rules,
            inject_targets,
        }
    }

    /// Removes a single non-custom (`steam:*` / `heroic:*`) game entry if it has no actual
    /// settings (ignoring any cached display `name`).
    pub fn prune_empty_game(&mut self, game_key: &str) -> bool {
        if crate::launchers::LauncherKind::from_game_key(game_key)
            == crate::launchers::LauncherKind::Custom
        {
            return false;
        }
        if self
            .games
            .get(game_key)
            .is_some_and(GameConfig::has_no_settings)
        {
            self.games.remove(game_key);
            return true;
        }
        false
    }

    /// Removes all non-custom (`steam:*` / `heroic:*`) game entries that have no actual settings.
    pub fn prune_empty_launcher_games(&mut self) -> usize {
        let before = self.games.len();
        self.games.retain(|key, cfg| {
            crate::launchers::LauncherKind::from_game_key(key)
                == crate::launchers::LauncherKind::Custom
                || !cfg.has_no_settings()
        });
        before - self.games.len()
    }

    /// Removes `option_id` from `options` and cleans up orphan overrides, session rules, and inject targets.
    pub fn delete_option_and_cleanup(&mut self, option_id: &str) -> bool {
        let before = self.options.len();
        self.options.retain(|opt| opt.id != option_id);
        if self.options.len() == before {
            return false;
        }
        for preset in self.presets.values_mut() {
            preset.overrides.remove(option_id);
        }
        for game in self.games.values_mut() {
            game.overrides.remove(option_id);
        }
        self.prune_empty_launcher_games();
        for rule in self.session_rules.values_mut() {
            rule.force.remove(option_id);
            rule.remap.remove(option_id);
        }
        for opt in &mut self.options {
            if opt
                .inject_args
                .as_ref()
                .is_some_and(|inj| inj.target == option_id)
            {
                opt.inject_args = None;
            }
            for choice in &mut opt.choices {
                if choice
                    .inject_args
                    .as_ref()
                    .is_some_and(|inj| inj.target == option_id)
                {
                    choice.inject_args = None;
                }
            }
        }
        true
    }

    /// Renames an option ID everywhere (presets, games, session rules, inject_args targets).
    pub fn rename_option_id(&mut self, old_id: &str, new_id: &str) -> bool {
        if old_id == new_id || new_id.is_empty() || self.find_option(new_id).is_some() {
            return false;
        }
        let Some(opt) = self.find_option_mut(old_id) else {
            return false;
        };
        opt.id = new_id.to_string();

        for preset in self.presets.values_mut() {
            if let Some(val) = preset.overrides.remove(old_id) {
                preset.overrides.insert(new_id.to_string(), val);
            }
        }
        for game in self.games.values_mut() {
            if let Some(val) = game.overrides.remove(old_id) {
                game.overrides.insert(new_id.to_string(), val);
            }
        }
        for rule in self.session_rules.values_mut() {
            if let Some(val) = rule.force.remove(old_id) {
                rule.force.insert(new_id.to_string(), val);
            }
            if let Some(val) = rule.remap.remove(old_id) {
                rule.remap.insert(new_id.to_string(), val);
            }
        }
        for opt in &mut self.options {
            if let Some(inj) = opt.inject_args.as_mut()
                && inj.target == old_id
            {
                inj.target = new_id.to_string();
            }
            for choice in &mut opt.choices {
                if let Some(inj) = choice.inject_args.as_mut()
                    && inj.target == old_id
                {
                    inj.target = new_id.to_string();
                }
            }
        }
        true
    }

    /// Counts how many presets, games, and session rules reference `hook_id`.
    pub fn count_hook_references(&self, hook_id: &str) -> HookReferenceCounts {
        let presets = self
            .presets
            .values()
            .filter(|p| p.is_hook_enabled(hook_id))
            .count();
        let games = self
            .games
            .values()
            .filter(|g| g.hook_overrides.contains_key(hook_id))
            .count();
        let session_rules = self
            .session_rules
            .values()
            .filter(|r| r.force_hooks.contains_key(hook_id))
            .count();
        HookReferenceCounts {
            presets,
            games,
            session_rules,
        }
    }

    /// Removes `hook_id` from `hooks` and cleans up orphan references in presets, games, and session rules.
    pub fn delete_hook_and_cleanup(&mut self, hook_id: &str) -> bool {
        let before = self.hooks.len();
        self.hooks.retain(|h| h.id != hook_id);
        if self.hooks.len() == before {
            return false;
        }
        for preset in self.presets.values_mut() {
            preset.set_hook_enabled(hook_id, false);
        }
        for game in self.games.values_mut() {
            game.hook_overrides.remove(hook_id);
        }
        self.prune_empty_launcher_games();
        for rule in self.session_rules.values_mut() {
            rule.force_hooks.remove(hook_id);
        }
        true
    }

    /// Renames a hook ID everywhere (hook catalog, presets, games, session rules).
    pub fn rename_hook_id(&mut self, old_id: &str, new_id: &str) -> bool {
        if old_id == new_id || new_id.is_empty() || self.find_hook(new_id).is_some() {
            return false;
        }
        let Some(hook) = self.find_hook_mut(old_id) else {
            return false;
        };
        hook.id = new_id.to_string();

        for preset in self.presets.values_mut() {
            if preset.is_hook_enabled(old_id) {
                preset.set_hook_enabled(old_id, false);
                preset.set_hook_enabled(new_id, true);
            }
        }
        for game in self.games.values_mut() {
            if let Some(val) = game.hook_overrides.remove(old_id) {
                game.hook_overrides.insert(new_id.to_string(), val);
            }
        }
        for rule in self.session_rules.values_mut() {
            if let Some(val) = rule.force_hooks.remove(old_id) {
                rule.force_hooks.insert(new_id.to_string(), val);
            }
        }
        true
    }

    /// Removes a preset (refusing to delete `default`) and clears any references to it from `[games]`.
    pub fn delete_preset_and_cleanup(&mut self, preset_id: &str) -> bool {
        if preset_id == DEFAULT_PRESET_ID {
            return false;
        }
        if self.presets.remove(preset_id).is_none() {
            return false;
        }
        for game in self.games.values_mut() {
            if game.effective_preset() == Some(preset_id) {
                game.preset = None;
            }
        }
        self.prune_empty_launcher_games();
        true
    }
}

pub fn default_config_path() -> PathBuf {
    if let Some(cfg) = dirs::config_dir() {
        return cfg.join("gamerun").join("config.toml");
    }
    home_dir_fallback()
        .join(".config")
        .join("gamerun")
        .join("config.toml")
}

pub fn default_state_dir() -> PathBuf {
    if let Some(state) = dirs::state_dir() {
        return state.join("gamerun");
    }
    home_dir_fallback()
        .join(".local")
        .join("state")
        .join("gamerun")
}

pub fn default_data_dir() -> PathBuf {
    if let Some(data) = dirs::data_local_dir() {
        return data.join("gamerun");
    }
    home_dir_fallback()
        .join(".local")
        .join("share")
        .join("gamerun")
}

pub fn last_launch_log_path() -> PathBuf {
    default_state_dir().join("last_launch.log")
}

pub fn backups_dir() -> PathBuf {
    default_state_dir().join("backups")
}

pub fn home_dir_fallback() -> PathBuf {
    dirs::home_dir()
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn sanitize_slug(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_dash = false;
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|source| GamerunError::Io {
        path: parent.to_path_buf(),
        source,
    })?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("gamerun");
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = parent.join(format!(".{file_name}.{pid}.{nanos}.tmp"));

    let mut file = fs::File::create(&tmp_path).map_err(|source| GamerunError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    if let Err(source) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(GamerunError::Io {
            path: tmp_path,
            source,
        });
    }
    drop(file);

    fs::rename(&tmp_path, path).map_err(|source| {
        let _ = fs::remove_file(&tmp_path);
        GamerunError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}
