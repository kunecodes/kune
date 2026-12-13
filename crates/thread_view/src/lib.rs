mod items;
mod status;
mod thread_view;
mod title;

use gpui::{App, actions};
use keymap::Command;

pub use status::ThreadStatusIcon;
pub use thread_view::{ThreadTarget, ThreadView, ThreadViewEvent};

actions!(thread_view, [Interrupt]);

const CONTEXT: &str = "ThreadView";

/// Call after `keymap::init`.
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
