mod app_shell;
mod rail;
mod top_bar;
mod workbench;

use gpui::{Action, App, actions};
use keymap::Command;
use ui::Tooltip;

pub use app_shell::AppShell;
pub use workbench::Workbench;

actions!(
    app_shell,
    [
        AddProject,
        CloseTab,
        GoBack,
        GoForward,
        NewThread,
        NextTab,
        PreviousTab,
        ToggleCommandPalette,
        ToggleLeftSidebar,
        ToggleRightSidebar,
        ToggleSettings
    ]
);

const CONTEXT: &str = "AppShell";

/// Registers the shell's commands and their default shortcuts. Call once at startup, after
/// `keymap::init`.
pub fn init(cx: &mut App) {
    keymap::register(
        cx,
        [
            command("Command palette", ToggleCommandPalette)
                .description("Searches and runs commands")
                .group("General")
                .default_keys("secondary-shift-p")
                .in_palette(false),
            command("Settings", ToggleSettings)
                .description("Opens or closes the settings")
                .group("General")
                .default_keys("secondary-,"),
            command("Add project…", AddProject)
                .description("Adds a folder as a project")
                .group("Projects"),
            command("New thread", NewThread)
                .description("Starts a thread in the selected project")
                .group("Threads")
                .default_keys("secondary-n"),
            command("Close tab", CloseTab)
                .description("Closes the active tab")
                .group("Tabs")
                .default_keys("secondary-w"),
            command("Next tab", NextTab)
                .description("Switches to the tab on the right")
                .group("Tabs")
                .default_keys("ctrl-tab"),
            command("Previous tab", PreviousTab)
                .description("Switches to the tab on the left")
                .group("Tabs")
                .default_keys("ctrl-shift-tab"),
            command("Go back", GoBack)
                .description("Goes back to the tab you were on before")
                .group("Tabs")
                .default_keys("secondary-["),
            command("Go forward", GoForward)
                .description("Goes forward again after going back")
                .group("Tabs")
                .default_keys("secondary-]"),
            command("Left sidebar", ToggleLeftSidebar)
                .description("Shows or hides the left sidebar")
                .group("Workbench")
                .default_keys("secondary-b"),
            command("Right sidebar", ToggleRightSidebar)
                .description("Shows or hides the right sidebar")
                .group("Workbench")
                .default_keys("secondary-alt-b"),
        ],
    );
}

fn command(label: &'static str, action: impl Action) -> Command {
    Command::new(label, action).context(CONTEXT)
}

/// A tooltip that shows `action`'s current shortcut, if it has one.
fn tooltip(title: &'static str, action: &dyn Action, cx: &App) -> Tooltip {
    let tooltip = Tooltip::new(title);
    match keymap::keys_for(action, cx) {
        Some(keys) => tooltip.keybinding(keys),
        None => tooltip,
    }
}
