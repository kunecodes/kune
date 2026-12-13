mod items;
mod status;
mod thread_view;
mod title;

use gpui::{App, actions};
use keymap::Command;

pub use status::ThreadStatusIcon;
pub use thread_view::ThreadView;

actions!(thread_view, [Interrupt]);

const CONTEXT: &str = "ThreadView";

/// Registers the thread view's commands. Call once at startup, after `keymap::init`.
pub fn init(cx: &mut App) {
    keymap::register(
        cx,
        [Command::new("Stop", Interrupt)
            .description("Stops the running turn")
            .group("Threads")
            .default_keys("escape")
            .context(CONTEXT)],
    );
}
