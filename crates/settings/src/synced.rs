use std::collections::BTreeMap;

use gpui::Global;
use serde::{Deserialize, Serialize};

use crate::VERSION;

/// Settings that follow the user across devices, stored in `paths::settings_file()`.
///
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
}

impl Default for SyncedSettings {
    fn default() -> Self {
        Self {
            version: VERSION,
            theme: "dark".into(),
            keybindings: BTreeMap::new(),
        }
    }
}

impl Global for SyncedSettings {}
