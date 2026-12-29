use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use chrono::Local;

use crate::config::{
    Config, DEFAULT_PRESET_ID, OptionDef, OptionKind, OverrideValue, Slot, atomic_write,
};
use crate::error::{GamerunError, Result};
use crate::optiscaler::{ResolvedOptiScalerConfig, merge_winedlloverrides};

pub const DEFAULT_MONITOR_HZ: &str = "60";
pub const MAX_LOG_ENTRIES: usize = 20;
const LOG_ENTRY_DELIMITER: &str = "=== gamerun launch ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherFilter {
    Steam,
    Heroic,
    Custom,
}

impl LauncherFilter {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "steam" => Some(Self::Steam),
            "heroic" => Some(Self::Heroic),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Steam => "steam",
            Self::Heroic => "heroic",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedCli {
    pub dry_run: bool,
    pub preset: Option<String>,
    pub game: Option<String>,
    pub launcher: Option<LauncherFilter>,
    pub session: Option<String>,
    pub no_session_rules: bool,
    pub no_hooks: bool,
    pub config_path: Option<PathBuf>,
    pub env_overrides: Vec<(String, String)>,
    pub list_options: bool,
    pub list_hooks: bool,
    pub list_presets: bool,
    pub show_help: bool,
    pub show_version: bool,
    pub dynamic_overrides: BTreeMap<String, OverrideValue>,
    pub hook_overrides: BTreeMap<String, bool>,
    pub game_cmd: Vec<String>,
}

/// Pre-scans argv (before `--` or the first non-flag token) for `--config <path>` / `--config=<path>`.
pub fn extract_config_path_from_args(args: &[String]) -> Option<PathBuf> {
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" || !arg.starts_with('-') {
            break;
        }
        if arg == "--config" {
            if let Some(val) = args.get(i + 1) {
                return Some(PathBuf::from(val));
            }
            break;
        }
        if let Some(val) = arg.strip_prefix("--config=") {
            return Some(PathBuf::from(val));
        }
        // Skip values of built-in options that take an argument so a path starting with anything
        // doesn't prematurely stop scanning.
        if matches!(
            arg.as_str(),
            "--preset" | "--game" | "--launcher" | "--session" | "--env"
        ) {
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

/// Parses built-in flags and dynamic flags defined in `config.options` from `args` (excluding argv[0]).
pub fn parse_cli_args(args: &[String], config: &Config) -> Result<ParsedCli> {
    let mut parsed = ParsedCli::default();

    // Build lookup tables for dynamic CLI flags.
    // Toggle flag -> (option_id, bool_value)
    // Choice flag -> (option_id, choice_id)
    // Choice option-level flag -> option_id (accepts value `--flag <choice_id>` or `--flag=<choice_id>`)
    let mut flag_actions: HashMap<String, (String, OverrideValue)> = HashMap::new();
    let mut choice_value_flags: HashMap<String, String> = HashMap::new();
    let mut hook_flag_actions: HashMap<String, (String, bool)> = HashMap::new();

    for hook in &config.hooks {
        if let Some(flag) = hook
            .cli_flag
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
        {
            let clean = flag.trim_start_matches('-');
            hook_flag_actions.insert(format!("--{clean}"), (hook.id.clone(), true));
            hook_flag_actions.insert(format!("--no-{clean}"), (hook.id.clone(), false));
        }
    }

    for opt in &config.options {
        match opt.kind {
            OptionKind::Toggle => {
                if let Some(flag) = opt
                    .cli_flag
                    .as_deref()
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                {
                    let clean = flag.trim_start_matches('-');
                    flag_actions.insert(
                        format!("--{clean}"),
                        (opt.id.clone(), OverrideValue::Bool(true)),
                    );
                    flag_actions.insert(
                        format!("--no-{clean}"),
                        (opt.id.clone(), OverrideValue::Bool(false)),
                    );
                }
            }
            OptionKind::Choice => {
                if let Some(flag) = opt
                    .cli_flag
                    .as_deref()
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                {
                    let clean = flag.trim_start_matches('-');
                    choice_value_flags.insert(format!("--{clean}"), opt.id.clone());
                }
                for choice in &opt.choices {
                    if let Some(flag) = choice
                        .cli_flag
                        .as_deref()
                        .map(str::trim)
                        .filter(|f| !f.is_empty())
                    {
                        let clean = flag.trim_start_matches('-');
                        flag_actions.insert(
                            format!("--{clean}"),
                            (opt.id.clone(), OverrideValue::Choice(choice.id.clone())),
                        );
                    }
                }
            }
        }
    }

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];

        if arg == "--" {
            parsed.game_cmd = args[i + 1..].to_vec();
            break;
        }

        if !arg.starts_with('-') || arg == "-" {
            parsed.game_cmd = args[i..].to_vec();
            break;
        }

        match arg.as_str() {
            "--dry-run" => {
                parsed.dry_run = true;
                i += 1;
            }
            "--no-session-rules" => {
                parsed.no_session_rules = true;
                i += 1;
            }
            "--no-hooks" => {
                parsed.no_hooks = true;
                i += 1;
            }
            "--list-options" => {
                parsed.list_options = true;
                i += 1;
            }
            "--list-hooks" => {
                parsed.list_hooks = true;
                i += 1;
            }
            "--list-presets" => {
                parsed.list_presets = true;
                i += 1;
            }
            "--help" | "-h" => {
                parsed.show_help = true;
                i += 1;
            }
            "--version" | "-V" => {
                parsed.show_version = true;
                i += 1;
            }
            "--preset" => {
                let val = next_arg(args, &mut i, "--preset")?;
                parsed.preset = Some(val);
            }
            "--game" => {
                let val = next_arg(args, &mut i, "--game")?;
                parsed.game = Some(val);
            }
            "--launcher" => {
                let val = next_arg(args, &mut i, "--launcher")?;
                parsed.launcher = Some(parse_launcher_value(&val)?);
            }
            "--session" => {
                let val = next_arg(args, &mut i, "--session")?;
                parsed.session = Some(val);
            }
            "--config" => {
                let val = next_arg(args, &mut i, "--config")?;
                parsed.config_path = Some(PathBuf::from(val));
            }
            "--env" => {
                let val = next_arg(args, &mut i, "--env")?;
                parsed.env_overrides.push(parse_env_pair(&val)?);
            }
            _ => {
                if let Some(val) = arg.strip_prefix("--preset=") {
                    parsed.preset = Some(val.to_string());
                    i += 1;
                } else if let Some(val) = arg.strip_prefix("--game=") {
                    parsed.game = Some(val.to_string());
                    i += 1;
                } else if let Some(val) = arg.strip_prefix("--launcher=") {
                    parsed.launcher = Some(parse_launcher_value(val)?);
                    i += 1;
                } else if let Some(val) = arg.strip_prefix("--session=") {
                    parsed.session = Some(val.to_string());
                    i += 1;
                } else if let Some(val) = arg.strip_prefix("--config=") {
                    parsed.config_path = Some(PathBuf::from(val));
                    i += 1;
                } else if let Some(val) = arg.strip_prefix("--env=") {
                    parsed.env_overrides.push(parse_env_pair(val)?);
                    i += 1;
                } else if let Some((opt_id, value)) = flag_actions.get(arg) {
                    parsed
                        .dynamic_overrides
                        .insert(opt_id.clone(), value.clone());
                    i += 1;
                } else if let Some((hook_id, enabled)) = hook_flag_actions.get(arg) {
                    parsed.hook_overrides.insert(hook_id.clone(), *enabled);
                    i += 1;
                } else if let Some(opt_id) = choice_value_flags.get(arg) {
                    let val = next_arg(args, &mut i, arg)?;
                    validate_choice_id(config, opt_id, &val)?;
                    parsed
                        .dynamic_overrides
                        .insert(opt_id.clone(), OverrideValue::Choice(val));
                } else if let Some((flag_part, val_part)) = arg.split_once('=')
                    && let Some(opt_id) = choice_value_flags.get(flag_part)
                {
                    validate_choice_id(config, opt_id, val_part)?;
                    parsed
                        .dynamic_overrides
                        .insert(opt_id.clone(), OverrideValue::Choice(val_part.to_string()));
                    i += 1;
                } else {
                    return Err(GamerunError::CliParse(format!(
                        "Unknown flag '{arg}'. Run `gamerun --list-options` to see dynamic flags, or pass `--` before the game command."
                    )));
                }
            }
        }
    }

    Ok(parsed)
}

fn next_arg(args: &[String], i: &mut usize, flag: &str) -> Result<String> {
    let Some(val) = args.get(*i + 1) else {
        return Err(GamerunError::CliParse(format!(
            "Flag '{flag}' requires a value"
        )));
    };
    *i += 2;
    Ok(val.clone())
}

fn parse_launcher_value(val: &str) -> Result<LauncherFilter> {
    LauncherFilter::parse(val).ok_or_else(|| {
        GamerunError::CliParse(format!(
            "Invalid --launcher value '{val}' (expected steam, heroic, or custom)"
        ))
    })
}

fn parse_env_pair(val: &str) -> Result<(String, String)> {
    let Some((k, v)) = val.split_once('=') else {
        return Err(GamerunError::CliParse(format!(
            "Invalid --env value '{val}' (expected KEY=VALUE)"
        )));
    };
    if k.is_empty() {
        return Err(GamerunError::CliParse(format!(
            "Invalid --env value '{val}': variable name cannot be empty"
        )));
    }
    Ok((k.to_string(), v.to_string()))
}

fn validate_choice_id(config: &Config, opt_id: &str, choice_id: &str) -> Result<()> {
    if let Some(opt) = config.find_option(opt_id)
        && opt.choices.iter().any(|c| c.id == choice_id)
    {
        return Ok(());
    }
    Err(GamerunError::CliParse(format!(
        "Invalid choice '{choice_id}' for option '{opt_id}'"
    )))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolutionSource {
    Preset(String),
    GameOverride,
    CliFlag,
    SessionForce(String),
    SessionRemap { session: String, from: String },
}

impl ResolutionSource {
    pub fn display_label(&self) -> String {
        match self {
            Self::Preset(id) => format!("Preset ({id})"),
            Self::GameOverride => "Game Override".to_string(),
            Self::CliFlag => "CLI Flag".to_string(),
            Self::SessionForce(s) => format!("Session Force ({s})"),
            Self::SessionRemap { session, from } => format!("Session Remap ({session}: {from})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedOption {
    pub option_id: String,
    pub value: OverrideValue,
    pub source: ResolutionSource,
    pub pre_session_value: OverrideValue,
    pub pre_session_source: ResolutionSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedHook {
    pub hook_id: String,
    pub enabled: bool,
    pub source: ResolutionSource,
    pub pre_session_enabled: bool,
    pub pre_session_source: ResolutionSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapperExecutable {
    pub source: String,
    pub binary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutableErrorKind {
    NotFound,
    NotExecutable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutableError {
    pub source: String,
    pub binary: String,
    pub kind: ExecutableErrorKind,
}

impl ExecutableError {
    pub fn format_human(&self) -> String {
        match self.kind {
            ExecutableErrorKind::NotFound => {
                format!("{}: '{}' was not found", self.source, self.binary)
            }
            ExecutableErrorKind::NotExecutable => format!(
                "{}: '{}' exists but is not executable (missing +x permission)",
                self.source, self.binary
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedHooks {
    pub enabled: bool,
    pub end_delay_ms: u64,
    pub command_timeout_ms: u64,
    pub on_start: Vec<String>,
    pub on_end: Vec<String>,
}

impl Default for ResolvedHooks {
    fn default() -> Self {
        Self {
            enabled: false,
            end_delay_ms: 0,
            command_timeout_ms: crate::config::DEFAULT_HOOK_TIMEOUT_MS,
            on_start: Vec::new(),
            on_end: Vec::new(),
        }
    }
}

impl ResolvedHooks {
    pub fn is_empty(&self) -> bool {
        !self.enabled || (self.on_start.is_empty() && self.on_end.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCommand {
    pub session: Option<String>,
    pub game_key: Option<String>,
    pub preset_id: String,
    pub resolved_options: Vec<ResolvedOption>,
    pub resolved_hooks: Vec<ResolvedHook>,
    pub merged_env: BTreeMap<String, String>,
    pub uses_env_wrapper: bool,
    pub process_env: BTreeMap<String, String>,
    pub argv: Vec<String>,
    pub wrapper_executables: Vec<WrapperExecutable>,
    pub hooks: ResolvedHooks,
    pub optiscaler: Option<ResolvedOptiScalerConfig>,
}

impl ResolvedCommand {
    /// Formats a human-readable single-line command preview (including inline `KEY=VAL` prefix when
    /// env vars are passed directly via `Command::envs()`).
    pub fn format_shell_preview(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.uses_env_wrapper {
            for (k, v) in &self.process_env {
                parts.push(format!("{k}={}", shell_quote(v)));
            }
        }
        for tok in &self.argv {
            parts.push(shell_quote(tok));
        }
        parts.join(" ")
    }

    pub fn format_summary(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Session:  {}\n",
            self.session.as_deref().unwrap_or("(default)")
        ));
        out.push_str(&format!(
            "Game:     {}\n",
            self.game_key.as_deref().unwrap_or("(none)")
        ));
        out.push_str(&format!("Preset:   {}\n", self.preset_id));
        out.push_str("Options:\n");
        if self.resolved_options.is_empty() {
            out.push_str("  (none)\n");
        } else {
            for opt in &self.resolved_options {
                let val_str = match &opt.value {
                    OverrideValue::Bool(b) => b.to_string(),
                    OverrideValue::Choice(c) => c.clone(),
                };
                out.push_str(&format!(
                    "  {} = {} [{}]\n",
                    opt.option_id,
                    val_str,
                    opt.source.display_label()
                ));
            }
        }
        out.push_str("Env:\n");
        if self.merged_env.is_empty() {
            out.push_str("  (none)\n");
        } else {
            let mode = if self.uses_env_wrapper {
                "via /usr/bin/env boundary"
            } else {
                "via process env"
            };
            out.push_str(&format!("  ({mode})\n"));
            for (k, v) in &self.merged_env {
                out.push_str(&format!("  {k}={v}\n"));
            }
        }
        out.push_str("Argv:\n");
        for (idx, tok) in self.argv.iter().enumerate() {
            out.push_str(&format!("  [{idx}] {tok}\n"));
        }
        out.push_str(&format!("Command:\n  {}\n", self.format_shell_preview()));
        if !self.hooks.is_empty() {
            out.push_str(&format!(
                "Hooks (end_delay_ms={}):\n",
                self.hooks.end_delay_ms
            ));
            for cmd in &self.hooks.on_start {
                out.push_str(&format!("  [on_start] {cmd}\n"));
            }
            for cmd in &self.hooks.on_end {
                out.push_str(&format!("  [on_end]   {cmd}\n"));
            }
        }
        if let Some(opti) = &self.optiscaler {
            out.push_str(&format!(
                "OptiScaler: enabled (channel={}, version={}, injection={}, fsr4={}:{}, fg={})\n",
                opti.channel.as_str(),
                opti.version,
                opti.injection_dll,
                opti.fsr4_variant.as_str(),
                opti.fsr4_version,
                opti.frame_gen.summary_label()
            ));
        }
        out
    }
}

pub struct RuntimeContext {
    pub env_vars: BTreeMap<String, String>,
    pub monitor_hz_provider: Box<dyn Fn() -> Option<u32>>,
}

impl RuntimeContext {
    pub fn from_system_env() -> Self {
        let env_vars: BTreeMap<String, String> = std::env::vars().collect();
        Self {
            env_vars,
            monitor_hz_provider: Box::new(detect_monitor_hz),
        }
    }

    pub fn with_env_and_hz_provider(
        env_vars: BTreeMap<String, String>,
        provider: impl Fn() -> Option<u32> + 'static,
    ) -> Self {
        Self {
            env_vars,
            monitor_hz_provider: Box::new(provider),
        }
    }

    pub fn env_non_empty(&self, key: &str) -> Option<&str> {
        self.env_vars
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    pub fn home_dir(&self) -> String {
        self.env_non_empty("HOME")
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                crate::config::home_dir_fallback()
                    .to_string_lossy()
                    .into_owned()
            })
    }
}

#[derive(Debug, Clone, Default)]
pub struct ResolveRequest {
    pub session_override: Option<String>,
    pub game_override: Option<String>,
    pub launcher_filter: Option<LauncherFilter>,
    pub preset_override: Option<String>,
    pub no_session_rules: bool,
    pub no_hooks: bool,
    pub dynamic_overrides: BTreeMap<String, OverrideValue>,
    pub hook_overrides: BTreeMap<String, bool>,
    pub env_overrides: Vec<(String, String)>,
    pub game_cmd: Vec<String>,
}

impl From<&ParsedCli> for ResolveRequest {
    fn from(cli: &ParsedCli) -> Self {
        Self {
            session_override: cli.session.clone(),
            game_override: cli.game.clone(),
            launcher_filter: cli.launcher,
            preset_override: cli.preset.clone(),
            no_session_rules: cli.no_session_rules,
            no_hooks: cli.no_hooks,
            dynamic_overrides: cli.dynamic_overrides.clone(),
            hook_overrides: cli.hook_overrides.clone(),
            env_overrides: cli.env_overrides.clone(),
            game_cmd: cli.game_cmd.clone(),
        }
    }
}

pub fn detect_session(session_override: Option<&str>, ctx: &RuntimeContext) -> Option<String> {
    if let Some(s) = session_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_string());
    }
    if is_steamos_session(ctx) {
        return Some(crate::config::STEAMOS_SESSION_ID.to_string());
    }
    None
}

fn is_steamos_session(ctx: &RuntimeContext) -> bool {
    if ctx.env_non_empty("GAMESCOPE_WAYLAND_DISPLAY").is_some() {
        return true;
    }
    if ctx
        .env_non_empty("STEAM_GAMEPADUI")
        .or_else(|| ctx.env_non_empty("SteamGamepadUI"))
        .is_some_and(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
    {
        return true;
    }
    for var in [
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "DESKTOP_SESSION",
    ] {
        if let Some(val) = ctx.env_non_empty(var) {
            let lower = val.to_ascii_lowercase();
            if lower.contains("gamescope") || lower.contains("steamos") {
                return true;
            }
        }
    }
    false
}

pub fn detect_game_key(
    game_override: Option<&str>,
    launcher_filter: Option<LauncherFilter>,
    ctx: &RuntimeContext,
) -> Option<String> {
    if let Some(g) = game_override.map(str::trim).filter(|g| !g.is_empty()) {
        return Some(g.to_string());
    }

    let allow_steam = matches!(launcher_filter, None | Some(LauncherFilter::Steam));
    if allow_steam {
        if let Some(app_id) = ctx.env_non_empty("SteamAppId")
            && app_id != "0"
        {
            return Some(format!("steam:{app_id}"));
        }
        if let Some(game_id) = ctx.env_non_empty("SteamGameId") {
            return Some(format!("steam:{game_id}"));
        }
    }

    let allow_heroic = matches!(launcher_filter, None | Some(LauncherFilter::Heroic));
    if allow_heroic && let Some(app_name) = ctx.env_non_empty("HEROIC_APP_NAME") {
        return Some(format!("heroic:{app_name}"));
    }

    None
}

pub fn resolve_command(
    config: &Config,
    req: &ResolveRequest,
    ctx: &RuntimeContext,
) -> ResolvedCommand {
    let session = detect_session(req.session_override.as_deref(), ctx);
    let game_key = detect_game_key(req.game_override.as_deref(), req.launcher_filter, ctx);
    let game_cfg = game_key.as_deref().and_then(|k| config.games.get(k));

    let preset_id = req
        .preset_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| game_cfg.and_then(|g| g.effective_preset()))
        .unwrap_or(DEFAULT_PRESET_ID)
        .to_string();
    let preset_cfg = config.presets.get(&preset_id);

    let session_rule = if req.no_session_rules {
        None
    } else {
        session.as_deref().and_then(|s| config.session_rules.get(s))
    };

    // Step 1-4: Resolve each option value (Preset -> Game Override -> CLI Flag -> Session Rule).
    let mut resolved_options: Vec<ResolvedOption> = Vec::with_capacity(config.options.len());
    let mut resolved_by_id: HashMap<String, OverrideValue> = HashMap::new();

    for opt in &config.options {
        let mut value = preset_cfg
            .and_then(|preset| preset.overrides.get(&opt.id))
            .cloned()
            .unwrap_or_else(|| opt.unset_value());
        let mut source = ResolutionSource::Preset(preset_id.clone());

        if let Some(game) = game_cfg
            && let Some(v) = game.overrides.get(&opt.id)
        {
            value = v.clone();
            source = ResolutionSource::GameOverride;
        }

        if let Some(v) = req.dynamic_overrides.get(&opt.id) {
            value = v.clone();
            source = ResolutionSource::CliFlag;
        }

        let pre_session_value = value.clone();
        let pre_session_source = source.clone();

        if let (Some(sess), Some(rule)) = (session.as_deref(), session_rule) {
            if let Some(forced) = rule.force.get(&opt.id) {
                value = forced.clone();
                source = ResolutionSource::SessionForce(sess.to_string());
            }
            if let Some(remap_map) = rule.remap.get(&opt.id)
                && let OverrideValue::Choice(cur) = &value
                && let Some(mapped) = remap_map.get(cur)
            {
                let from = cur.clone();
                value = OverrideValue::Choice(mapped.clone());
                source = ResolutionSource::SessionRemap {
                    session: sess.to_string(),
                    from,
                };
            }
        }

        resolved_by_id.insert(opt.id.clone(), value.clone());
        resolved_options.push(ResolvedOption {
            option_id: opt.id.clone(),
            value,
            source,
            pre_session_value,
            pre_session_source,
        });
    }

    // Sort options stably by (priority ASC, definition_index ASC).
    let mut active_indexed: Vec<(usize, &OptionDef)> =
        config.options.iter().enumerate().collect();
    active_indexed.sort_by_key(|(idx, opt)| (opt.priority, *idx));

    // Collect injected_args grouped by target option id (preserving (priority ASC, definition_index ASC)).
    let mut injections: HashMap<String, Vec<String>> = HashMap::new();
    for (_, opt) in &active_indexed {
        let Some(val) = resolved_by_id.get(&opt.id) else {
            continue;
        };
        match opt.kind {
            OptionKind::Toggle => {
                if val.as_bool() == Some(true)
                    && let Some(inj) = &opt.inject_args
                    && !inj.target.is_empty()
                    && !inj.args.is_empty()
                {
                    injections
                        .entry(inj.target.clone())
                        .or_default()
                        .extend(inj.args.iter().cloned());
                }
            }
            OptionKind::Choice => {
                if let Some(cid) = val.as_choice()
                    && let Some(choice) = opt.choices.iter().find(|c| c.id == cid)
                    && let Some(inj) = &choice.inject_args
                    && !inj.target.is_empty()
                    && !inj.args.is_empty()
                {
                    injections
                        .entry(inj.target.clone())
                        .or_default()
                        .extend(inj.args.iter().cloned());
                }
            }
        }
    }

    // Lazily resolved placeholders.
    let home = ctx.home_dir();
    let monitor_hz_cell: OnceCell<String> = OnceCell::new();
    let get_monitor_hz = || -> &str {
        monitor_hz_cell.get_or_init(|| {
            (ctx.monitor_hz_provider)()
                .map(|hz| hz.to_string())
                .unwrap_or_else(|| DEFAULT_MONITOR_HZ.to_string())
        })
    };

    let expand_simple = |token: &str| -> String {
        let mut s = token.to_string();
        if s.contains("{home}") {
            s = s.replace("{home}", &home);
        }
        if s.contains("{monitor_hz}") {
            let hz = get_monitor_hz();
            s = s.replace("{monitor_hz}", hz);
        }
        s
    };

    let expand_option_tokens = |opt_id: &str, raw_tokens: &[String]| -> Vec<String> {
        let mut out = Vec::new();
        let injected = injections.get(opt_id);
        for tok in raw_tokens {
            if tok == "{injected_args}" {
                if let Some(inj_tokens) = injected {
                    for it in inj_tokens {
                        out.push(expand_simple(it));
                    }
                }
                // CRITICAL: if nothing injects into this target, emit ZERO tokens.
                continue;
            }
            if tok.contains("{injected_args}") {
                let replacement = injected
                    .map(|v| {
                        v.iter()
                            .map(|it| expand_simple(it))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let replaced = tok.replace("{injected_args}", &replacement);
                out.push(expand_simple(&replaced));
                continue;
            }
            out.push(expand_simple(tok));
        }
        out
    };

    // Populate slots and merge env.
    let mut slot_outer: Vec<String> = Vec::new();
    let mut slot_pre_env: Vec<String> = Vec::new();
    let mut slot_inner: Vec<String> = Vec::new();
    let mut slot_game_args: Vec<String> = Vec::new();
    let mut wrapper_executables: Vec<WrapperExecutable> = Vec::new();

    let mut merged_env: BTreeMap<String, String> = BTreeMap::new();

    for (_, opt) in &active_indexed {
        let Some(val) = resolved_by_id.get(&opt.id) else {
            continue;
        };

        let (eff_slot, raw_args, opt_env): (
            Option<Slot>,
            &[String],
            Option<&BTreeMap<String, String>>,
        ) = match opt.kind {
            OptionKind::Toggle => match val.as_bool() {
                Some(true) => (opt.slot, &opt.on_args, Some(&opt.on_env)),
                Some(false) => (opt.slot, &opt.off_args, Some(&opt.off_env)),
                None => (None, &[], None),
            },
            OptionKind::Choice => match val
                .as_choice()
                .and_then(|cid| opt.choices.iter().find(|c| c.id == cid))
            {
                Some(choice) => (choice.slot.or(opt.slot), &choice.args, Some(&choice.env)),
                None => (None, &[], None),
            },
        };

        if let Some(env_map) = opt_env {
            for (k, v) in env_map {
                merged_env.insert(k.clone(), v.clone());
            }
        }

        if let Some(slot) = eff_slot
            && !raw_args.is_empty()
        {
            let expanded = expand_option_tokens(&opt.id, raw_args);
            if matches!(slot, Slot::Global | Slot::Outer | Slot::Inner)
                && let Some(first) = expanded.first()
                && !first.is_empty()
                && !first.starts_with('-')
            {
                wrapper_executables.push(WrapperExecutable {
                    source: format!("Option '{}' ({})", opt.name, opt.id),
                    binary: first.clone(),
                });
            }
            match slot {
                Slot::Global => slot_outer.extend(expanded),
                Slot::Outer => slot_pre_env.extend(expanded),
                Slot::Env => {}
                Slot::Inner => slot_inner.extend(expanded),
                Slot::GameArgs => slot_game_args.extend(expanded),
            }
        }
    }

    // Preset and game custom wrappers/args/env.
    if let Some(preset) = preset_cfg {
        if let Some(first) = preset.custom_outer_wrappers.first() {
            let bin = expand_simple(first);
            if !bin.is_empty() && !bin.starts_with('-') {
                wrapper_executables.push(WrapperExecutable {
                    source: format!("Preset '{}' custom outer wrapper", preset.name),
                    binary: bin,
                });
            }
        }
        for tok in &preset.custom_outer_wrappers {
            slot_outer.push(expand_simple(tok));
        }
        if let Some(first) = preset.custom_inner_wrappers.first() {
            let bin = expand_simple(first);
            if !bin.is_empty() && !bin.starts_with('-') {
                wrapper_executables.push(WrapperExecutable {
                    source: format!("Preset '{}' custom inner wrapper", preset.name),
                    binary: bin,
                });
            }
        }
        for tok in &preset.custom_inner_wrappers {
            slot_inner.push(expand_simple(tok));
        }
        for tok in &preset.custom_game_args {
            slot_game_args.push(expand_simple(tok));
        }
        for (k, v) in &preset.custom_env {
            merged_env.insert(k.clone(), v.clone());
        }
    }

    if let Some(game) = game_cfg {
        if let Some(first) = game.custom_outer_wrappers.first() {
            let bin = expand_simple(first);
            if !bin.is_empty() && !bin.starts_with('-') {
                wrapper_executables.push(WrapperExecutable {
                    source: "Game custom outer wrapper".to_string(),
                    binary: bin,
                });
            }
        }
        for tok in &game.custom_outer_wrappers {
            slot_outer.push(expand_simple(tok));
        }
        if let Some(first) = game.custom_inner_wrappers.first() {
            let bin = expand_simple(first);
            if !bin.is_empty() && !bin.starts_with('-') {
                wrapper_executables.push(WrapperExecutable {
                    source: "Game custom inner wrapper".to_string(),
                    binary: bin,
                });
            }
        }
        for tok in &game.custom_inner_wrappers {
            slot_inner.push(expand_simple(tok));
        }
        for tok in &game.custom_game_args {
            slot_game_args.push(expand_simple(tok));
        }
        for (k, v) in &game.custom_env {
            merged_env.insert(k.clone(), v.clone());
        }
    }

    for (k, v) in &req.env_overrides {
        merged_env.insert(k.clone(), v.clone());
    }

    // Resolve OptiScaler per-game settings and merge required WINEDLLOVERRIDES.
    let optiscaler = game_cfg
        .and_then(|g| g.optiscaler.as_ref())
        .filter(|o| o.enabled)
        .map(|o| ResolvedOptiScalerConfig::resolve(&config.optiscaler, o));
    if let Some(opti) = &optiscaler {
        let additions = opti.required_winedlloverrides();
        if !additions.is_empty() {
            let existing = merged_env.get("WINEDLLOVERRIDES").map(String::as_str);
            let merged = merge_winedlloverrides(existing, &additions);
            merged_env.insert("WINEDLLOVERRIDES".to_string(), merged);
        }
    }

    // Assemble final 5-slot argv.
    let has_pre_env_stage = !slot_outer.is_empty() || !slot_pre_env.is_empty();
    let uses_env_wrapper = has_pre_env_stage && !merged_env.is_empty();

    let mut argv: Vec<String> = Vec::new();
    // 1. global wrapper
    argv.extend(slot_outer);
    // 2. outer wrapper
    argv.extend(slot_pre_env);
    // 3. env boundary
    let process_env = if uses_env_wrapper {
        argv.push("/usr/bin/env".to_string());
        for (k, v) in &merged_env {
            argv.push(format!("{k}={v}"));
        }
        BTreeMap::new()
    } else {
        merged_env.clone()
    };
    // 4. inner wrapper
    argv.extend(slot_inner);
    // 5. game_cmd + game_args
    argv.extend(req.game_cmd.iter().cloned());
    argv.extend(slot_game_args);

    // Resolve lifecycle hooks from the hook catalog (Preset -> Game Override -> CLI Flag -> Session Rule).
    let (resolved_hooks, hooks) = resolve_hooks(
        config,
        &preset_id,
        preset_cfg,
        game_cfg,
        &req.hook_overrides,
        session_rule,
        req.no_hooks,
        &home,
        session.as_deref(),
        game_key.as_deref(),
    );

    ResolvedCommand {
        session,
        game_key,
        preset_id,
        resolved_options,
        resolved_hooks,
        merged_env,
        uses_env_wrapper,
        process_env,
        argv,
        wrapper_executables,
        hooks,
        optiscaler,
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_hooks(
    config: &Config,
    preset_id: &str,
    preset_cfg: Option<&crate::config::PresetConfig>,
    game_cfg: Option<&crate::config::GameConfig>,
    cli_hook_overrides: &BTreeMap<String, bool>,
    session_rule: Option<&crate::config::SessionRule>,
    no_hooks: bool,
    home: &str,
    session: Option<&str>,
    game_key: Option<&str>,
) -> (Vec<ResolvedHook>, ResolvedHooks) {
    let mut indexed: Vec<(usize, &crate::config::HookDef)> =
        config.hooks.iter().enumerate().collect();
    indexed.sort_by_key(|(idx, h)| (h.priority, *idx));

    let end_delay_ms = config.hook_settings.end_delay_ms;
    let command_timeout_ms = config.hook_settings.command_timeout_ms.max(100);
    let game_str = game_key.unwrap_or("");
    let session_str = session.unwrap_or("");

    let expand_hook = |cmd: &str| -> Option<String> {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(
            trimmed
                .replace("{home}", home)
                .replace("{session}", session_str)
                .replace("{game}", game_str),
        )
    };

    let mut resolved_hooks = Vec::with_capacity(indexed.len());
    let mut on_start = Vec::new();
    let mut on_end = Vec::new();

    for (_, hook) in indexed {
        let mut enabled = preset_cfg.is_some_and(|p| p.is_hook_enabled(&hook.id));
        let mut source = ResolutionSource::Preset(preset_id.to_string());

        if let Some(g_en) = game_cfg.and_then(|g| g.hook_overrides.get(&hook.id)) {
            enabled = *g_en;
            source = ResolutionSource::GameOverride;
        }

        if let Some(c_en) = cli_hook_overrides.get(&hook.id) {
            enabled = *c_en;
            source = ResolutionSource::CliFlag;
        }

        let pre_session_enabled = enabled;
        let pre_session_source = source.clone();

        if let (Some(sess), Some(forced)) = (
            session,
            session_rule.and_then(|r| r.force_hooks.get(&hook.id)),
        ) {
            enabled = *forced;
            source = ResolutionSource::SessionForce(sess.to_string());
        }

        if !no_hooks && enabled {
            on_start.extend(hook.on_start.iter().filter_map(|c| expand_hook(c)));
            on_end.extend(hook.on_end.iter().filter_map(|c| expand_hook(c)));
        }

        resolved_hooks.push(ResolvedHook {
            hook_id: hook.id.clone(),
            enabled,
            source,
            pre_session_enabled,
            pre_session_source,
        });
    }

    let hooks = if no_hooks || (on_start.is_empty() && on_end.is_empty()) {
        ResolvedHooks {
            enabled: false,
            end_delay_ms,
            command_timeout_ms,
            on_start: Vec::new(),
            on_end: Vec::new(),
        }
    } else {
        ResolvedHooks {
            enabled: true,
            end_delay_ms,
            command_timeout_ms,
            on_start,
            on_end,
        }
    };

    (resolved_hooks, hooks)
}

/// Detects the active/focused monitor's refresh rate across major Linux compositors and X11:
/// Hyprland (`hyprctl`) -> Sway (`swaymsg`) -> Niri (`niri`) -> KDE Plasma (`kscreen-doctor`)
/// -> wlroots (`wlr-randr`) -> X11/XWayland (`xrandr`). Returns `None` if all probes fail
/// (caller falls back to `DEFAULT_MONITOR_HZ`).
pub fn detect_monitor_hz() -> Option<u32> {
    let has_env = |k: &str| std::env::var(k).is_ok_and(|v| !v.trim().is_empty());
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();

    // 1. Hyprland
    if has_env("HYPRLAND_INSTANCE_SIGNATURE")
        && let Some(hz) = detect_hyprland_monitor_hz()
    {
        return Some(hz);
    }

    // 2. Sway
    if has_env("SWAYSOCK")
        && let Some(hz) = detect_sway_monitor_hz()
    {
        return Some(hz);
    }

    // 3. Niri
    if has_env("NIRI_SOCKET")
        && let Some(hz) = detect_niri_monitor_hz()
    {
        return Some(hz);
    }

    // 4. KDE Plasma (kscreen-doctor)
    if desktop.contains("kde")
        && let Some(hz) = detect_kscreen_monitor_hz()
    {
        return Some(hz);
    }

    // 5. Generic wlroots Wayland (wlr-randr)
    if has_env("WAYLAND_DISPLAY")
        && let Some(hz) = detect_wlr_randr_monitor_hz()
    {
        return Some(hz);
    }

    // 6. X11 / XWayland (xrandr) — also covers GNOME Wayland (via XWayland), XFCE, i3, Cinnamon
    if has_env("DISPLAY")
        && let Some(hz) = detect_xrandr_monitor_hz()
    {
        return Some(hz);
    }

    // 7. Last-resort probes if session env vars were stripped
    detect_hyprland_monitor_hz()
        .or_else(detect_kscreen_monitor_hz)
        .or_else(detect_wlr_randr_monitor_hz)
        .or_else(detect_xrandr_monitor_hz)
}

pub fn detect_hyprland_monitor_hz() -> Option<u32> {
    let output = Command::new("hyprctl")
        .args(["monitors", "-j"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    parse_hyprctl_monitors_hz(&stdout)
}

fn detect_sway_monitor_hz() -> Option<u32> {
    let output = Command::new("swaymsg")
        .args(["-t", "get_outputs"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    parse_swaymsg_outputs_hz(&stdout)
}

fn detect_niri_monitor_hz() -> Option<u32> {
    let output = Command::new("niri")
        .args(["msg", "-j", "focused-output"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    parse_niri_output_hz(&stdout)
}

fn detect_kscreen_monitor_hz() -> Option<u32> {
    let output = Command::new("kscreen-doctor").arg("-j").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    parse_kscreen_doctor_hz(&stdout)
}

fn detect_wlr_randr_monitor_hz() -> Option<u32> {
    let output = Command::new("wlr-randr").arg("--json").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    parse_wlr_randr_hz(&stdout)
}

fn detect_xrandr_monitor_hz() -> Option<u32> {
    let output = Command::new("xrandr").arg("--current").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    parse_xrandr_hz(&stdout)
}

/// Parses `hyprctl monitors -j` output and extracts the focused monitor's `refreshRate`
/// rounded to the nearest integer.
pub fn parse_hyprctl_monitors_hz(json: &str) -> Option<u32> {
    let monitors: serde_json::Value = serde_json::from_str(json).ok()?;
    let arr = monitors.as_array()?;
    let focused = arr
        .iter()
        .find(|m| m.get("focused").and_then(|v| v.as_bool()) == Some(true))?;
    let rate = focused.get("refreshRate")?.as_f64()?;
    if !rate.is_finite() || rate <= 0.0 {
        return None;
    }
    Some(rate.round() as u32)
}

/// Parses `swaymsg -t get_outputs` JSON (`current_mode.refresh` is in millihertz).
pub fn parse_swaymsg_outputs_hz(json: &str) -> Option<u32> {
    let outputs: serde_json::Value = serde_json::from_str(json).ok()?;
    let arr = outputs.as_array()?;
    let target = arr
        .iter()
        .find(|o| o.get("focused").and_then(|v| v.as_bool()) == Some(true))
        .or_else(|| {
            arr.iter()
                .find(|o| o.get("active").and_then(|v| v.as_bool()) == Some(true))
        })?;
    let mhz = target.get("current_mode")?.get("refresh")?.as_f64()?;
    if !mhz.is_finite() || mhz <= 0.0 {
        return None;
    }
    let hz = if mhz > 1000.0 { mhz / 1000.0 } else { mhz };
    Some(hz.round() as u32)
}

/// Parses `niri msg -j focused-output` JSON (`modes[current_mode].refresh_rate` is in millihertz).
pub fn parse_niri_output_hz(json: &str) -> Option<u32> {
    let val: serde_json::Value = serde_json::from_str(json).ok()?;
    let idx = val.get("current_mode")?.as_u64()? as usize;
    let modes = val.get("modes")?.as_array()?;
    let mhz = modes.get(idx)?.get("refresh_rate")?.as_f64()?;
    if !mhz.is_finite() || mhz <= 0.0 {
        return None;
    }
    let hz = if mhz > 1000.0 { mhz / 1000.0 } else { mhz };
    Some(hz.round() as u32)
}

/// Parses `kscreen-doctor -j` JSON (KDE Plasma), preferring the primary/priority-1 enabled output.
pub fn parse_kscreen_doctor_hz(json: &str) -> Option<u32> {
    let val: serde_json::Value = serde_json::from_str(json).ok()?;
    let outputs = val.get("outputs")?.as_array()?;
    let is_enabled = |o: &&serde_json::Value| o.get("enabled").and_then(|v| v.as_bool()) == Some(true);
    let target = outputs
        .iter()
        .find(|o| {
            is_enabled(o)
                && (o.get("primary").and_then(|v| v.as_bool()) == Some(true)
                    || o.get("priority").and_then(|v| v.as_u64()) == Some(1))
        })
        .or_else(|| outputs.iter().find(is_enabled))?;

    let cur_id = target.get("currentModeId")?;
    let cur_id_str = cur_id
        .as_str()
        .map(ToOwned::to_owned)
        .or_else(|| cur_id.as_u64().map(|n| n.to_string()))?;

    let modes = target.get("modes")?.as_array()?;
    let mode = modes.iter().find(|m| {
        m.get("id")
            .and_then(|id| {
                id.as_str()
                    .map(ToOwned::to_owned)
                    .or_else(|| id.as_u64().map(|n| n.to_string()))
            })
            .is_some_and(|s| s == cur_id_str)
    })?;

    let rate = mode.get("refreshRate")?.as_f64()?;
    if !rate.is_finite() || rate <= 0.0 {
        return None;
    }
    Some(rate.round() as u32)
}

/// Parses `wlr-randr --json` output, returning the current mode's refresh rate on the first enabled output.
pub fn parse_wlr_randr_hz(json: &str) -> Option<u32> {
    let outputs: serde_json::Value = serde_json::from_str(json).ok()?;
    let arr = outputs.as_array()?;
    let enabled = arr
        .iter()
        .find(|o| o.get("enabled").and_then(|v| v.as_bool()) == Some(true))?;
    let modes = enabled.get("modes")?.as_array()?;
    let cur = modes
        .iter()
        .find(|m| m.get("current").and_then(|v| v.as_bool()) == Some(true))?;
    let rate = cur.get("refresh")?.as_f64()?;
    if !rate.is_finite() || rate <= 0.0 {
        return None;
    }
    Some(rate.round() as u32)
}

/// Parses `xrandr --current` text output, preferring the active (`*`) refresh rate on the `primary` output.
pub fn parse_xrandr_hz(output: &str) -> Option<u32> {
    let mut in_primary = false;
    let mut fallback_hz: Option<u32> = None;

    for line in output.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            in_primary = line.contains(" connected ") && line.contains(" primary ");
            continue;
        }
        for tok in line.split_whitespace().skip(1) {
            if !tok.contains('*') {
                continue;
            }
            let num_str = tok.trim_end_matches(|c| c == '*' || c == '+');
            if let Ok(rate) = num_str.parse::<f64>()
                && rate.is_finite()
                && rate > 0.0
            {
                let hz = rate.round() as u32;
                if in_primary {
                    return Some(hz);
                }
                if fallback_hz.is_none() {
                    fallback_hz = Some(hz);
                }
            }
        }
    }

    fallback_hz
}

/// Appends a launch summary entry to `log_path`, keeping at most `MAX_LOG_ENTRIES` launches.
pub fn append_launch_log(log_path: &Path, resolved: &ResolvedCommand) -> Result<()> {
    append_log_entry(log_path, &resolved.format_summary())
}

/// Appends a launch failure entry to `log_path`, keeping at most `MAX_LOG_ENTRIES` entries.
pub fn append_launch_error_log(log_path: &Path, title: &str, details: &str) -> Result<()> {
    append_log_entry(log_path, &format!("ERROR: {title}\n{details}\n"))
}

fn append_log_entry(log_path: &Path, body: &str) -> Result<()> {
    let timestamp = Local::now().to_rfc3339();
    let new_entry = format!("{LOG_ENTRY_DELIMITER}{timestamp} ===\n{body}\n");

    let existing = fs::read_to_string(log_path).unwrap_or_default();
    let mut entries: Vec<String> = Vec::new();
    if !existing.is_empty() {
        for chunk in existing.split(LOG_ENTRY_DELIMITER) {
            let trimmed = chunk.trim();
            if !trimmed.is_empty() {
                entries.push(format!("{LOG_ENTRY_DELIMITER}{trimmed}\n\n"));
            }
        }
    }

    if entries.len() >= MAX_LOG_ENTRIES {
        let keep_from = entries.len() - (MAX_LOG_ENTRIES - 1);
        entries.drain(0..keep_from);
    }
    entries.push(new_entry);

    let full = entries.concat();
    atomic_write(log_path, full.as_bytes())
}

/// Validates that every active wrapper binary (and `argv[0]`) exists and is executable.
pub fn validate_executables(resolved: &ResolvedCommand) -> Vec<ExecutableError> {
    let path_var = std::env::var_os("PATH");
    validate_executables_with_path(resolved, path_var.as_deref())
}

pub fn validate_executables_with_path(
    resolved: &ResolvedCommand,
    path_env: Option<&std::ffi::OsStr>,
) -> Vec<ExecutableError> {
    let mut errors = Vec::new();
    let mut checked = std::collections::HashSet::new();

    for w in &resolved.wrapper_executables {
        if !checked.insert(w.binary.clone()) {
            continue;
        }
        if let Err(kind) = check_executable(&w.binary, path_env) {
            errors.push(ExecutableError {
                source: w.source.clone(),
                binary: w.binary.clone(),
                kind,
            });
        }
    }

    if let Some(first) = resolved.argv.first()
        && !first.is_empty()
        && checked.insert(first.clone())
        && let Err(kind) = check_executable(first, path_env)
    {
        errors.push(ExecutableError {
            source: "Command".to_string(),
            binary: first.clone(),
            kind,
        });
    }

    errors
}

fn check_executable(
    bin: &str,
    path_env: Option<&std::ffi::OsStr>,
) -> std::result::Result<(), ExecutableErrorKind> {
    use std::os::unix::fs::PermissionsExt;

    let is_exec = |p: &Path| -> std::result::Result<bool, bool> {
        let Ok(meta) = fs::metadata(p) else {
            return Err(false);
        };
        if !meta.is_file() {
            return Err(false);
        }
        if (meta.permissions().mode() & 0o111) != 0 {
            Ok(true)
        } else {
            Err(true) // exists as file, but not executable
        }
    };

    if bin.contains('/') {
        return match is_exec(Path::new(bin)) {
            Ok(_) => Ok(()),
            Err(true) => Err(ExecutableErrorKind::NotExecutable),
            Err(false) => Err(ExecutableErrorKind::NotFound),
        };
    }

    let mut found_non_exec = false;
    if let Some(paths) = path_env {
        for dir in std::env::split_paths(paths) {
            match is_exec(&dir.join(bin)) {
                Ok(_) => return Ok(()),
                Err(true) => found_non_exec = true,
                Err(false) => {}
            }
        }
    }

    if found_non_exec {
        Err(ExecutableErrorKind::NotExecutable)
    } else {
        Err(ExecutableErrorKind::NotFound)
    }
}

pub fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    if s.bytes().all(|b| {
        matches!(
            b,
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'/' | b':' | b'=' | b'+' | b',' | b'@' | b'%'
        )
    }) {
        return s.to_string();
    }
    let escaped = s.replace('\'', "'\\''");
    format!("'{escaped}'")
}
