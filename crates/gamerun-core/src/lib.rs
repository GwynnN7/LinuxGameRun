pub mod config;
pub mod error;
pub mod hooks;
pub mod launchers;
pub mod optiscaler;
pub mod proton;
pub mod resolve;

pub use config::{
    ChoiceDef, Config, DEFAULT_PRESET_ID, DEFAULT_PRESET_NAME, GameConfig, HookDef,
    HookReferenceCounts, HookSettings, InjectArgs, OptionDef, OptionKind, OptionReferenceCounts,
    OverrideValue, PathsConfig, PresetConfig, SCHEMA_VERSION, STEAMOS_SESSION_ID, SessionRule,
    Slot,
};
pub use error::{GamerunError, Result};
