mod list;
mod model;
mod row;
mod sidebar;
mod thread_card;

use gpui::{App, KeyBinding, actions};

pub use sidebar::{NavItem, Sidebar};

actions!(sidebar, [SelectNext, SelectPrev, Confirm, Collapse, Expand]);

const CONTEXT: &str = "Sidebar";

pub fn init(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrev, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new("left", Collapse, context),
        KeyBinding::new("right", Expand, context),
    ]);
}
