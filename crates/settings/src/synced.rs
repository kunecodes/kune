use std::collections::BTreeMap;

use gpui::{Global, Pixels, px};
use serde::{Deserialize, Serialize};

use crate::VERSION;

/// Keep this close to flat key/value pairs: sync merges it last-write-wins per key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncedSettings {
    pub version: u32,
    /// File stem of a theme in `assets/themes/`.
    pub theme: String,
    /// Action name to keystrokes, overriding that action's default shortcut. `None` (`null`)
    /// unbinds it.
    pub keybindings: BTreeMap<String, Option<String>>,
    /// The harness new threads run, e.g. `claude_code`.
    pub default_harness: String,
    /// Whether new threads run in their own git worktree.
    pub default_worktree: bool,
    /// Model IDs the model picker lists first.
    pub starred_models: Vec<String>,
    // The access new threads start with, as the protocol spells it (`full_access`); the last
    // one picked. `None` leaves it to the harness.
    pub default_access: Option<String>,
    // The model short text (titles, commit messages) is written with. `None` leaves it to
    // whatever asks.
    pub text_generation_model: Option<ModelRef>,
    pub time_format: TimeFormat,
    pub chat_width: ChatWidth,
    pub show_project_icons: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatWidth {
    Narrow,
    #[default]
    Medium,
    Wide,
    Full,
}

impl ChatWidth {
    pub fn max_width(self) -> Option<Pixels> {
        match self {
            ChatWidth::Narrow => Some(px(640.)),
            ChatWidth::Medium => Some(px(760.)),
            ChatWidth::Wide => Some(px(960.)),
            ChatWidth::Full => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeFormat {
    #[default]
    #[serde(rename = "24h")]
    TwentyFourHour,
    #[serde(rename = "12h")]
    TwelveHour,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRef {
    pub harness: String,
    pub model: String,
}

impl Default for SyncedSettings {
    fn default() -> Self {
        Self {
            version: VERSION,
            theme: "dark".into(),
            keybindings: BTreeMap::new(),
            default_harness: "claude_code".into(),
            default_worktree: false,
            starred_models: Vec::new(),
            default_access: None,
            text_generation_model: None,
            time_format: TimeFormat::default(),
            chat_width: ChatWidth::default(),
            show_project_icons: true,
        }
    }
}

impl Global for SyncedSettings {}
