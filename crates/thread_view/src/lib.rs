mod access;
mod action;
mod approval;
mod arrival;
mod attachments;
mod background;
mod blocks;
mod changes;
mod code_files;
mod commands;
mod composer;
mod composer_menu;
mod context;
mod diagrams;
mod dictation;
mod drafts;
mod goal;
mod mcp;
mod motion;
mod output;
mod placeholder;
mod questions;
mod row_action;
mod secret;
mod secret_paste;
mod secret_scan;
mod status;
mod subagent_bar;
mod thread_view;
mod timeline;
mod title;
mod titling;
mod tools;
mod trail;
mod updates;
mod usage_notice;

use gpui::{App, KeyBinding, actions};
use keymap::Command;

pub use changes::file_diff;
pub use composer::ComposerPlace;
pub use drafts::{DraftId, DraftKey, DraftSummary, Drafts, Kept, flush_drafts, init_drafts};
pub use status::ThreadStatusIcon;
pub use thread_view::{ThreadTarget, ThreadView, ThreadViewEvent, generate_title};
pub use timeline::clock;
pub use titling::Titling;

actions!(
    thread_view,
    [
        Interrupt,
        SteerQueued,
        StopAndSendQueued,
        StopSession,
        AllowApproval,
        AllowApprovalForSession,
        DenyApproval,
        CycleAccess,
        AcceptSuggestion,
        // The app shell opens the folder browser for it.
        AddFirstProject,
        // The app shell opens the settings for it.
        SetUpDictation,
        FinishDictating
    ]
);

const CONTEXT: &str = "ThreadView";
// In the composer it's bound as deep as the text input's own `shift-tab`, so it wins over
// focusing back; anywhere else in the shell (the app shell sends it to the active thread)
// other inputs' and dialogs' `shift-tab` still win, as does the mention menu's.
const CYCLE_ACCESS_CONTEXT: &str = "((ThreadView > TextInput) && !MentionMenu) || AppShell";
// As deep as the text input's own `tab`, which it falls back to with nothing to accept.
const ACCEPT_SUGGESTION_CONTEXT: &str = "ThreadView > TextInput";
// Around the composer while the microphone is on.
const DICTATING: &str = "Dictating";

// Call after `keymap::init`.
pub fn init(cx: &mut App) {
    markdown::warm_up();
    model_picker::init(cx);
    project_picker::init(cx);
    composer_menu::init(cx);
    let dictating = Some("Dictating > TextInput");
    cx.bind_keys([KeyBinding::new("escape", FinishDictating, dictating)]);
    keymap::register(
        cx,
        [
            Command::new("Stop", Interrupt)
                .description("Stops the running turn")
                .keywords("cancel interrupt abort")
                .group("Threads")
                .default_keys("escape")
                .context(CONTEXT),
            Command::new("Steer queued message", SteerQueued)
                .description("Sends the next queued message into the running turn")
                .keywords("queue follow up now")
                .group("Threads")
                .default_keys("secondary-shift-enter")
                .context(CONTEXT),
            Command::new("Stop and send queued message", StopAndSendQueued)
                .description("Stops the running turn so the next queued message goes")
                .keywords("queue interrupt follow up now")
                .group("Threads")
                .default_keys("secondary-alt-enter")
                .context(CONTEXT),
            Command::new("Switch access", CycleAccess)
                .description("Switches what the agent may do without asking")
                .keywords("permissions mode approvals plan")
                .group("Threads")
                .default_keys("shift-tab")
                .context(CYCLE_ACCESS_CONTEXT),
            Command::new("Use suggested prompt", AcceptSuggestion)
                .description("Takes the agent's guess at your next message")
                .group("Threads")
                .default_keys("tab")
                .context(ACCEPT_SUGGESTION_CONTEXT),
        ],
    );
}
