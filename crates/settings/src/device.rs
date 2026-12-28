use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use gpui::{Bounds, Global, Pixels, point, px, size};
use serde::{Deserialize, Serialize};

use crate::VERSION;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    pub version: u32,
    /// The main window as it was last left.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowState>,
    #[serde(skip_serializing_if = "WorkbenchState::is_empty")]
    pub workbench: WorkbenchState,
    #[serde(skip_serializing_if = "TabsState::is_empty")]
    pub tabs: TabsState,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub harness_paths: BTreeMap<String, PathBuf>,
    // Where this device keeps new worktrees.
    pub worktree_location: WorktreeLocation,
    pub terminal_shell: TerminalShell,
    // By thread: when automatic cleanup last had a reason to leave it alone, in Unix ms.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub kept_threads: BTreeMap<String, i64>,
    // Whether the welcome screen is over: done, skipped, or never needed.
    pub welcomed: bool,
    pub update_channel: UpdateChannel,
    // Off, new versions are only looked for when asked to.
    pub check_for_updates: bool,
    // Lets agents see and use this device's apps, each thread once the user allows it.
    pub computer_use: bool,
    // Each thread, before it first uses them.
    pub computer_use_asks: bool,
    // Typing and shortcuts, which take the user's keyboard for a moment.
    pub computer_use_types: bool,
    // Those agents can't see or use.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked_apps: Vec<BlockedApp>,
    // Whether the composer has a microphone button.
    pub dictation: bool,
    // `None` for the system's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microphone: Option<Microphone>,
}

impl DeviceSettings {
    pub fn harness_path(&self, harness: &str) -> Option<&Path> {
        self.harness_paths.get(harness).map(PathBuf::as_path)
    }
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            version: VERSION,
            window: None,
            workbench: WorkbenchState::default(),
            tabs: TabsState::default(),
            harness_paths: BTreeMap::new(),
            worktree_location: WorktreeLocation::default(),
            terminal_shell: TerminalShell::default(),
            kept_threads: BTreeMap::new(),
            welcomed: false,
            update_channel: UpdateChannel::default(),
            check_for_updates: true,
            computer_use: false,
            computer_use_asks: true,
            computer_use_types: true,
            blocked_apps: Vec::new(),
            dictation: true,
            microphone: None,
        }
    }
}

impl Global for DeviceSettings {}

// `computer_use`'s `KnownApp`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockedApp {
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<PathBuf>,
}

// The name is for when it isn't connected.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Microphone {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorktreeLocation {
    // `paths::worktrees_dir()`.
    #[default]
    DataFolder,
    BesideProject,
    Folder {
        path: PathBuf,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    Stable,
    // Stable's versions too, when they're newer.
    Preview,
}

// The channel this build came from, set by `init`.
pub(crate) static BUILD_CHANNEL: OnceLock<UpdateChannel> = OnceLock::new();

impl Default for UpdateChannel {
    fn default() -> Self {
        BUILD_CHANNEL.get().copied().unwrap_or(Self::Stable)
    }
}

// What terminals on this device run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalShell {
    // This device's usual one.
    #[default]
    Automatic,
    Program {
        path: PathBuf,
    },
    Wsl {
        distribution: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkbenchState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_sidebar_open: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_sidebar_open: Option<bool>,
    /// In logical pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_sidebar_width: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_sidebar_width: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_tree_open: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_tree_width: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_tree_show_hidden: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_tabs: Option<Vec<String>>,
    // One for each `"file"` in `right_tabs`, which older versions only read as strings.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub right_files: Vec<SavedFile>,
    // One for each `"terminal"` in `right_tabs`: where its shell was, if it has had one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub right_terminals: Vec<Option<SavedTerminal>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_active_tab: Option<usize>,
    // The last one opened first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_files: Vec<SavedFile>,
}

impl WorkbenchState {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedFile {
    // `None` for this device's own host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    pub project_id: String,
    // Whose worktree it's in, if not the project's folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTerminal {
    // `None` for this device's own host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    // `None` if it started in the home folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    // The one the shell was in, if its host could tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabsState {
    pub open: Vec<SavedTab>,
    /// Index into `open`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<usize>,
}

impl TabsState {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SavedTab {
    // `host_id` is None for this device's own host, and in tabs saved before there were
    // other hosts.
    Thread {
        thread_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
    },
    Draft {
        project_id: String,
        // Which draft, if it's kept; `None` in tabs saved before they were.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
    },
    Subagent {
        thread_id: String,
        call_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
    },
    /// A tab kind from a newer version; skipped when restoring.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub mode: WindowMode,
    /// Restore bounds, in the platform's coordinates for `display`.
    pub bounds: Rect,
    pub display: Option<DisplayState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayState {
    pub uuid: String,
    pub bounds: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl From<Bounds<Pixels>> for Rect {
    fn from(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: bounds.origin.x.as_f32(),
            y: bounds.origin.y.as_f32(),
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
        }
    }
}

impl From<Rect> for Bounds<Pixels> {
    fn from(rect: Rect) -> Self {
        Bounds::new(
            point(px(rect.x), px(rect.y)),
            size(px(rect.width), px(rect.height)),
        )
    }
}
