mod access;
mod arrival;
mod attachments;
mod blocks;
mod command_menu;
mod composer;
mod context;
mod device;
mod mention_menu;
mod motion;
mod questions;
mod status;
mod thread_view;
mod timeline;
mod title;
mod tools;

use gpui::{App, actions};
use keymap::Command;

pub use status::ThreadStatusIcon;
pub use thread_view::{ThreadTarget, ThreadView, ThreadViewEvent, generate_title};

actions!(
    thread_view,
    [
        Interrupt,
        StopSession,
        AllowApproval,
        AllowApprovalForSession,
        DenyApproval,
        CycleAccess
    ]
);

const CONTEXT: &str = "ThreadView";
// In the composer it's bound as deep as the text input's own `shift-tab`, so it wins over
// focusing back; anywhere else in the shell (the app shell sends it to the active thread)
// other inputs' and dialogs' `shift-tab` still win.
const CYCLE_ACCESS_CONTEXT: &str = "(ThreadView > TextInput) || AppShell";

// Call after `keymap::init`.
pub fn init(cx: &mut App) {
    markdown::warm_up();
    model_picker::init(cx);
    mention_menu::init(cx);
    command_menu::init(cx);
    keymap::register(
        cx,
        [
            Command::new("Stop", Interrupt)
                .description("Stops the running turn")
                .group("Threads")
                .default_keys("escape")
                .context(CONTEXT),
            Command::new("Switch access", CycleAccess)
                .description("Switches what the agent may do without asking")
                .group("Threads")
                .default_keys("shift-tab")
                .context(CYCLE_ACCESS_CONTEXT),
        ],
    );
}

#[cfg(test)]
mod tests {
    use gpui::{Action, KeyBinding, KeyContext, Keymap, Keystroke, actions};

    use super::*;

    actions!(test, [FocusPrev]);

    // Later bindings win at the same depth, as the keymap binds commands last.
    #[test]
    fn shift_tab_cycles_access_except_in_other_inputs() {
        let keymap = Keymap::new(vec![
            KeyBinding::new("shift-tab", FocusPrev, Some("TextInput")),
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
            first(&["AppShell", "Sidebar", "TextInput"]),
            Some(FocusPrev.name())
        );
    }
}
