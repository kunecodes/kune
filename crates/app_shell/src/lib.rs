mod app_shell;
mod rail;
mod top_bar;
mod workbench;

use gpui::actions;

pub use app_shell::AppShell;
pub use workbench::Workbench;

actions!(
    app_shell,
    [ToggleLeftSidebar, ToggleRightSidebar, OpenSettings]
);
