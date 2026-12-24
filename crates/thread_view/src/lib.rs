mod access;
mod action;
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
mod drafts;
mod goal;
mod motion;
mod questions;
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
mod updates;
mod usage_notice;

use gpui::{App, actions};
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
        StopSession,
        AllowApproval,
        AllowApprovalForSession,
        DenyApproval,
        CycleAccess,
        AcceptSuggestion,
        // The app shell opens the folder browser for it.
        AddFirstProject
    ]
);

const CONTEXT: &str = "ThreadView";
// In the composer it's bound as deep as the text input's own `shift-tab`, so it wins over
// focusing back; anywhere else in the shell (the app shell sends it to the active thread)
// other inputs' and dialogs' `shift-tab` still win, as does the mention menu's.
const CYCLE_ACCESS_CONTEXT: &str = "((ThreadView > TextInput) && !MentionMenu) || AppShell";
// As deep as the text input's own `tab`, which it falls back to with nothing to accept.
const ACCEPT_SUGGESTION_CONTEXT: &str = "ThreadView > TextInput";

// Call after `keymap::init`.
pub fn init(cx: &mut App) {
    markdown::warm_up();
    model_picker::init(cx);
    project_picker::init(cx);
    composer_menu::init(cx);
    keymap::register(
        cx,
        [
            Command::new("Stop", Interrupt)
                .description("Stops the running turn")
                .keywords("cancel interrupt abort")
                .group("Threads")
                .default_keys("escape")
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

#[cfg(test)]
mod tests {
    use gpui::{Action, KeyBinding, KeyContext, Keymap, Keystroke, actions};

    use super::*;

    actions!(test, [FocusNext, FocusPrev, PreviousTab]);

    #[test]
    fn tab_takes_the_suggestion_before_moving_focus() {
        let keymap = Keymap::new(vec![
            KeyBinding::new("tab", FocusNext, Some("TextInput")),
            KeyBinding::new("tab", AcceptSuggestion, Some(ACCEPT_SUGGESTION_CONTEXT)),
        ]);
        let actions = |stack: &[&str]| -> Vec<&str> {
            let stack: Vec<KeyContext> = (stack.iter())
                .map(|context| KeyContext::parse(context).unwrap())
                .collect();
            let (bindings, _) =
                keymap.bindings_for_input(&[Keystroke::parse("tab").unwrap()], &stack);
            (bindings.iter())
                .map(|binding| binding.action().name())
                .collect()
        };
        let (accept, focus) = (AcceptSuggestion.name(), FocusNext.name());
        assert_eq!(
            actions(&["AppShell", "ThreadView", "TextInput"]),
            [accept, focus]
        );
        assert_eq!(actions(&["AppShell", "Sidebar", "TextInput"]), [focus]);
    }

    // Later bindings win at the same depth, as the keymap binds commands last.
    #[test]
    fn shift_tab_cycles_access_except_in_other_inputs() {
        let keymap = Keymap::new(vec![
            KeyBinding::new("shift-tab", FocusPrev, Some("TextInput")),
            KeyBinding::new("shift-tab", PreviousTab, Some("MentionMenu > TextInput")),
            KeyBinding::new("shift-tab", CycleAccess, Some(CYCLE_ACCESS_CONTEXT)),
        ]);
        let first = |stack: &[&str]| {
            let stack: Vec<KeyContext> = (stack.iter())
                .map(|context| KeyContext::parse(context).unwrap())
                .collect();
            let (bindings, _) =
                keymap.bindings_for_input(&[Keystroke::parse("shift-tab").unwrap()], &stack);
            bindings.first().map(|binding| binding.action().name())
        };
        let cycle = Some(CycleAccess.name());
        assert_eq!(first(&["AppShell", "ThreadView", "TextInput"]), cycle);
        assert_eq!(first(&["AppShell", "ThreadView", "TextSelection"]), cycle);
        assert_eq!(first(&["AppShell", "Sidebar"]), cycle);
        assert_eq!(first(&["AppShell"]), cycle);
        assert_eq!(
            first(&["AppShell", "ThreadView", "MentionMenu", "TextInput"]),
            Some(PreviousTab.name())
        );
        assert_eq!(
            first(&["AppShell", "Sidebar", "TextInput"]),
            Some(FocusPrev.name())
        );
    }
}
