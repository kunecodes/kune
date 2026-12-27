mod app_shell;
mod approval;
mod category;
mod connection;
#[cfg(test)]
mod fake_host;
mod file_tree;
mod layout;
mod rail;
mod right_sidebar;
mod top_bar;
mod transition;
mod update;
mod welcome;
mod workbench;

use gpui::{Action, App, actions};
use keymap::Command;
use ui::Tooltip;

pub use app_shell::AppShell;
pub use category::Category;
pub use right_sidebar::{PanelKind, PanelTab, PanelTabId, RightSidebar};
pub use transition::COVERED;
pub use workbench::Workbench;

actions!(
    app_shell,
    [
        ActivateTab1,
        ActivateTab2,
        ActivateTab3,
        ActivateTab4,
        ActivateTab5,
        ActivateTab6,
        ActivateTab7,
        ActivateTab8,
        ActivateLastTab,
        AddProject,
        CloseTab,
        GoBack,
        GoForward,
        NewTerminal,
        NewThread,
        NextTab,
        PreviousTab,
        ReopenTab,
        ShowThreads,
        ShowWelcome,
        ToggleChanges,
        ToggleCommandPalette,
        ToggleLeftSidebar,
        ToggleFileTree,
        ToggleHistory,
        ToggleRightSidebar,
        ToggleRightSidebarMaximized,
        ToggleSettings
    ]
);

const CONTEXT: &str = "AppShell";

/// Call after `keymap::init`.
pub fn init(cx: &mut App) {
    file_view::init(cx);
    terminal::init(cx);
    keymap::register(
        cx,
        [
            command("Command palette", ToggleCommandPalette)
                .description("Finds chats, projects and commands")
                .group("General")
                .default_keys("secondary-shift-p")
                .in_palette(false),
            command("Settings", ToggleSettings)
                .description("Opens or closes the settings")
                .keywords("preferences options configuration theme account")
                .group("General")
                .default_keys("secondary-,"),
            command("Welcome screen", ShowWelcome)
                .description("Sets up agents and projects, as on the first run")
                .keywords("onboarding start setup install sign in")
                .group("General")
                .in_settings(false),
            command("Add project…", AddProject)
                .description("Adds a folder as a project")
                .keywords("open import repository directory")
                .group("Projects")
                .default_keys("secondary-o"),
            command("New thread", NewThread)
                .description("Starts a thread in the selected project")
                .keywords("chat ask create agent")
                .group("Threads")
                .default_keys("secondary-t"),
            command("Close tab", CloseTab)
                .description("Closes the active tab")
                .keywords("chat")
                .group("Tabs")
                .default_keys("secondary-w"),
            command("Reopen closed tab", ReopenTab)
                .description("Brings back the last closed tab")
                .keywords("undo restore")
                .group("Tabs")
                .default_keys("secondary-shift-t"),
            command("Next tab", NextTab)
                .description("Switches to the tab on the right")
                .group("Tabs")
                .default_keys("ctrl-tab"),
            command("Previous tab", PreviousTab)
                .description("Switches to the tab on the left")
                .group("Tabs")
                .default_keys("ctrl-shift-tab"),
            tab_command("Tab 1", ActivateTab1, 1),
            tab_command("Tab 2", ActivateTab2, 2),
            tab_command("Tab 3", ActivateTab3, 3),
            tab_command("Tab 4", ActivateTab4, 4),
            tab_command("Tab 5", ActivateTab5, 5),
            tab_command("Tab 6", ActivateTab6, 6),
            tab_command("Tab 7", ActivateTab7, 7),
            tab_command("Tab 8", ActivateTab8, 8),
            command("Last tab", ActivateLastTab)
                .description("Switches to the last tab")
                .group("Tabs")
                .default_keys("secondary-9")
                .in_palette(false),
            command("Go back", GoBack)
                .description("Goes back to what you had open before, in any tab")
                .keywords("previous history")
                .group("Tabs")
                .default_keys("secondary-["),
            command("Go forward", GoForward)
                .description("Goes forward again after going back")
                .keywords("history")
                .group("Tabs")
                .default_keys("secondary-]"),
            command("Left sidebar", ToggleLeftSidebar)
                .description("Shows or hides the left sidebar")
                .keywords("toggle panel chats threads")
                .group("Panels")
                .default_keys("secondary-b"),
            command("File tree", ToggleFileTree)
                .description("Shows or hides the project file tree")
                .keywords("toggle explorer browse")
                .group("Panels")
                .default_keys("secondary-shift-e"),
            command("Right sidebar", ToggleRightSidebar)
                .description("Shows or hides the right sidebar")
                .keywords("toggle panel")
                .group("Panels")
                .default_keys("secondary-alt-b"),
            command("Maximize right sidebar", ToggleRightSidebarMaximized)
                .description("Lets the right sidebar fill the center, or puts it back")
                .keywords("fullscreen expand")
                .group("Panels")
                .default_keys("secondary-alt-shift-b"),
            command("New terminal", NewTerminal)
                .description("Opens a new terminal")
                .keywords("shell console command line powershell bash create tab")
                .group("Panels")
                .default_keys("secondary-shift-j"),
            command("Changes", ToggleChanges)
                .description("Goes to the files that changed, or hides them")
                .keywords("toggle git diff review uncommitted turn branch")
                .group("Panels")
                .default_keys("secondary-shift-d"),
            command("Git history", ToggleHistory)
                .description("Goes to the project’s commits, or hides them")
                .keywords("toggle log commits branches github graph changes repository")
                .group("Panels")
                .default_keys("secondary-shift-h"),
        ],
    );
}

fn command(label: &'static str, action: impl Action) -> Command {
    Command::new(label, action).context(CONTEXT)
}

fn tab_command(label: &'static str, action: impl Action, n: usize) -> Command {
    command(label, action)
        .description(format!("Switches to tab {n}"))
        .group("Tabs")
        .fold("Go to a tab")
        .default_keys(format!("secondary-{n}"))
        .in_palette(false)
}

fn tooltip(title: &'static str, action: &dyn Action, cx: &App) -> Tooltip {
    let tooltip = Tooltip::new(title);
    match keymap::keys_for(action, cx) {
        Some(keys) => tooltip.keybinding(keys),
        None => tooltip,
    }
}
