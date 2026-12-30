use std::{collections::BTreeMap, time::Duration};

use gpui::{Global, Pixels, px};
use serde::{Deserialize, Serialize};

use crate::VERSION;

/// Keep this close to flat key/value pairs: sync merges it last-write-wins per key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncedSettings {
    pub version: u32,
    // A theme's ID: a file stem in `assets/themes/`, or `user:` and one in the themes folder.
    pub theme: String,
    // Use `light_theme` and `dark_theme` instead, whichever the system is.
    pub match_system: bool,
    pub light_theme: String,
    pub dark_theme: String,
    /// Action name to keystrokes, overriding that action's default shortcut. `None` (`null`)
    /// unbinds it.
    pub keybindings: BTreeMap<String, Option<String>>,
    /// The harness new threads run, e.g. `claude_code`.
    pub default_harness: String,
    // Harnesses turned off: not offered for new threads; their threads still run.
    pub disabled_harnesses: Vec<String>,
    // Those of `OFF_BY_DEFAULT` turned on. Read both through `harness_enabled()`.
    pub enabled_harnesses: Vec<String>,
    /// Whether new threads run in their own git worktree.
    pub default_worktree: bool,
    pub worktree_base: WorktreeStart,
    // Goes before the names of worktrees' branches; read it through `branch_prefix()`.
    pub branch_prefix: String,
    pub branch_naming: BranchNaming,
    // Ignored files new worktrees get a copy of, separated by commas; read it through
    // `worktree_files()`.
    pub worktree_files: String,
    // Delete a thread's worktree when it's archived, if nothing in it would be lost.
    pub remove_archived_worktrees: bool,
    // Off, a removed project's threads come back when it's added again.
    pub delete_threads_with_project: bool,
    // Archive this device's threads once they've been inactive for a while; read both through
    // `cleanup_after()`.
    pub auto_cleanup: bool,
    pub cleanup_days: u32,
    /// Model IDs the model picker lists first.
    pub starred_models: Vec<String>,
    // The access new threads start with, as the protocol spells it (`full_access`); the last
    // one picked. `None` leaves it to the harness.
    pub default_access: Option<String>,
    // By harness: the model, effort and fast mode its new threads start with; the last ones
    // picked. A harness without an entry uses its own defaults.
    pub default_models: BTreeMap<String, ModelDefaults>,
    // By harness: when it summarizes a conversation by itself. A harness without an entry uses
    // its own default.
    pub auto_compact: BTreeMap<String, AutoCompact>,
    pub idle_compact: IdleCompact,
    // The model short text (titles, commit messages) is written with. `None` leaves it to
    // whatever asks.
    pub text_generation_model: Option<ModelRef>,
    pub time_format: TimeFormat,
    pub chat_width: ChatWidth,
    // Of user and assistant messages, in px; read it through `chat_font_size()`.
    pub chat_font_size: f32,
    // In px; read it through `terminal_font_size()`.
    pub terminal_font_size: f32,
    // Programs in a terminal can ask for another cursor.
    pub terminal_cursor: TerminalCursor,
    pub terminal_cursor_blink: bool,
    pub show_project_icons: bool,
    // How much of each agent's limits is gone.
    pub show_rail_usage: bool,
    // Once its last tab is closed.
    pub close_empty_right_sidebar: bool,
    // Off, a new thread is titled from its first message without asking a model.
    pub generate_titles: bool,
    pub send_key: SendKey,
    // What a message sent while the agent works does.
    pub follow_up: FollowUp,
    // Show the agent's guess at the next message in the empty composer.
    pub suggest_prompts: bool,
    // Beside the composer's context ring.
    pub show_context_percentage: bool,
    pub expand_tool_calls: bool,
    pub show_reasoning: bool,
    pub show_elapsed_time: bool,
    // Show links in the agent's messages as their page's icon and title, fetched from the site.
    pub link_previews: bool,
    // The system's, while the window isn't active.
    pub desktop_notifications: bool,
    pub notification_sounds: bool,
    // In percent; read it through `notification_volume()`.
    pub notification_volume: f32,
    // What a thread notifies about, by sound, toast or the system.
    pub notify_finished: bool,
    pub notify_needs_you: bool,
    pub notify_failed: bool,
    pub sidebar_group_by: SidebarGroupBy,
    pub sidebar_show_time: bool,
    // As a second line.
    pub sidebar_show_project: bool,
    // On collapsed groups.
    pub sidebar_show_count: bool,
    // The buttons on a hovered thread.
    pub sidebar_pin_action: bool,
    pub sidebar_read_action: bool,
    pub sidebar_done_action: bool,
    // The user's order, as `<host>/<thread>` and `<host>/<project>`. What's missing comes last.
    pub sidebar_pins: Vec<String>,
    pub sidebar_projects: Vec<String>,
    pub sidebar_sections: Vec<SidebarSection>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarGroupBy {
    #[default]
    Status,
    Project,
    None,
}

// The user's own group of threads, in their order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidebarSection {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub threads: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendKey {
    // Shift+Enter adds a line.
    #[default]
    Enter,
    // Ctrl+Enter (Cmd+Enter on macOS); Enter adds a line.
    ModEnter,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUp {
    // Waits for the turn to end, then goes as the next message.
    #[default]
    Queue,
    // Goes into the running turn; the agent reads it after its next tool call.
    Steer,
    // Stops the turn and goes once it has.
    Interrupt,
}

// What happens to a big idle thread as its prompt cache expires.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdleCompact {
    // Offers to compact it once it has.
    #[default]
    OnReturn,
    // The host compacts it just before.
    BeforeCacheExpires,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoCompact {
    // In tokens.
    At(u32),
    Never,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeStart {
    // The one checked out in the project's folder.
    #[default]
    CurrentBranch,
    DefaultBranch,
}

// What a worktree's branch is named after.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchNaming {
    // The title the text generation model writes; the first message until it has.
    #[default]
    Title,
    FirstMessage,
}

// Harnesses most people don't need. Not a default of `disabled_harnesses`, which settings saved
// before they existed have as empty.
const OFF_BY_DEFAULT: &[&str] = &["grok", "ollama"];

impl SyncedSettings {
    pub fn harness_enabled(&self, harness: &str) -> bool {
        let listed = |ids: &[String]| ids.iter().any(|id| id == harness);
        match OFF_BY_DEFAULT.contains(&harness) {
            true => listed(&self.enabled_harnesses),
            false => !listed(&self.disabled_harnesses),
        }
    }

    pub fn harnesses_off(&self) -> impl Iterator<Item = &str> {
        (OFF_BY_DEFAULT.iter().copied())
            .chain(self.disabled_harnesses.iter().map(String::as_str))
            .filter(|id| !self.harness_enabled(id))
    }

    pub fn set_harness_enabled(&mut self, harness: &str, enabled: bool) {
        self.disabled_harnesses.retain(|id| id != harness);
        self.enabled_harnesses.retain(|id| id != harness);
        match (OFF_BY_DEFAULT.contains(&harness), enabled) {
            (true, true) => self.enabled_harnesses.push(harness.to_owned()),
            (false, false) => self.disabled_harnesses.push(harness.to_owned()),
            _ => {}
        }
    }

    // Without what git refuses in a branch's name.
    pub fn branch_prefix(&self) -> String {
        let kept: String = (self.branch_prefix.trim().chars())
            .map(|c| if c.is_whitespace() { '-' } else { c })
            .filter(|c| !c.is_control() && !"~^:?*[\\{".contains(*c))
            .collect();
        let parts: Vec<&str> = (kept.split('/'))
            .map(|part| part.trim_start_matches(['.', '-']).trim_end_matches('.'))
            .map(|part| part.trim_end_matches(".lock"))
            .filter(|part| !part.is_empty())
            .collect();
        let mut prefix = parts.join("/");
        while prefix.contains("..") {
            prefix = prefix.replace("..", ".");
        }
        if kept.ends_with('/') && !prefix.is_empty() {
            prefix.push('/');
        }
        prefix
    }

    pub fn worktree_files(&self) -> Vec<String> {
        (self.worktree_files.split(','))
            .map(str::trim)
            .filter(|pattern| !pattern.is_empty())
            .map(str::to_owned)
            .collect()
    }

    // `None` while it's off.
    pub fn cleanup_after(&self) -> Option<Duration> {
        let days = u64::from(self.cleanup_days.max(1));
        (self.auto_cleanup).then(|| Duration::from_secs(days * 24 * 60 * 60))
    }

    pub const CHAT_FONT_SIZES: std::ops::RangeInclusive<f32> = 10.0..=24.0;

    pub const TERMINAL_FONT_SIZES: std::ops::RangeInclusive<f32> = 8.0..=32.0;

    pub fn terminal_font_size(&self) -> Pixels {
        let (min, max) = Self::TERMINAL_FONT_SIZES.into_inner();
        px(self.terminal_font_size.clamp(min, max))
    }

    pub const NOTIFICATION_VOLUMES: std::ops::RangeInclusive<f32> = 5.0..=100.0;

    pub fn notification_volume(&self) -> f32 {
        let (min, max) = Self::NOTIFICATION_VOLUMES.into_inner();
        self.notification_volume.clamp(min, max)
    }

    pub fn chat_font_size(&self) -> Pixels {
        let (min, max) = Self::CHAT_FONT_SIZES.into_inner();
        px(self.chat_font_size.clamp(min, max))
    }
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
#[serde(rename_all = "snake_case")]
pub enum TerminalCursor {
    #[default]
    Block,
    Bar,
    Underline,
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelDefaults {
    pub model: Option<String>,
    // As the protocol spells it (`xhigh`).
    pub effort: Option<String>,
    pub fast_mode: bool,
}

impl Default for SyncedSettings {
    fn default() -> Self {
        Self {
            version: VERSION,
            theme: "dark".into(),
            match_system: false,
            light_theme: "light".into(),
            dark_theme: "dark".into(),
            keybindings: BTreeMap::new(),
            default_harness: "claude_code".into(),
            disabled_harnesses: Vec::new(),
            enabled_harnesses: Vec::new(),
            default_worktree: false,
            worktree_base: WorktreeStart::default(),
            branch_prefix: "kune/".into(),
            branch_naming: BranchNaming::default(),
            worktree_files: ".env*".into(),
            remove_archived_worktrees: false,
            delete_threads_with_project: false,
            auto_cleanup: false,
            cleanup_days: 7,
            starred_models: Vec::new(),
            default_access: None,
            default_models: BTreeMap::new(),
            auto_compact: BTreeMap::new(),
            idle_compact: IdleCompact::default(),
            text_generation_model: None,
            time_format: TimeFormat::default(),
            chat_width: ChatWidth::default(),
            chat_font_size: 14.,
            terminal_font_size: 13.,
            terminal_cursor: TerminalCursor::default(),
            terminal_cursor_blink: true,
            show_project_icons: true,
            show_rail_usage: true,
            close_empty_right_sidebar: true,
            generate_titles: true,
            send_key: SendKey::default(),
            follow_up: FollowUp::default(),
            suggest_prompts: true,
            show_context_percentage: true,
            expand_tool_calls: false,
            show_reasoning: true,
            show_elapsed_time: true,
            link_previews: true,
            desktop_notifications: true,
            notification_sounds: true,
            notification_volume: 50.,
            notify_finished: true,
            notify_needs_you: true,
            notify_failed: true,
            sidebar_group_by: SidebarGroupBy::default(),
            sidebar_show_time: true,
            sidebar_show_project: false,
            sidebar_show_count: true,
            sidebar_pin_action: true,
            sidebar_read_action: true,
            sidebar_done_action: true,
            sidebar_pins: Vec::new(),
            sidebar_projects: Vec::new(),
            sidebar_sections: Vec::new(),
        }
    }
}

impl Global for SyncedSettings {}
