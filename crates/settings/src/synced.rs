use std::collections::BTreeMap;

use gpui::Global;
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
        }
    }
}

impl Global for SyncedSettings {}
