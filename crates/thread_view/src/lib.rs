mod blocks;
mod composer;
mod model_picker;
mod motion;
mod status;
mod thread_view;
mod timeline;
mod title;
mod tools;

use gpui::{App, actions};
use keymap::Command;

pub use status::ThreadStatusIcon;
pub use thread_view::{ThreadTarget, ThreadView, ThreadViewEvent};

actions!(
    thread_view,
    [
        Interrupt,
        StopSession,
        AllowApproval,
        AllowApprovalForSession,
        DenyApproval
    ]
);

const CONTEXT: &str = "ThreadView";

// Call after `keymap::init`.
pub fn init(cx: &mut App) {
    markdown::warm_up();
    model_picker::bind_keys(cx);
    keymap::register(
        cx,
        [
            Command::new("Stop", Interrupt)
                .description("Stops the running turn")
                .group("Threads")
                .default_keys("escape")
                .context(CONTEXT),
            Command::new("Stop session", StopSession)
                .description("Ends the thread's agent session; the next message starts a new one")
                .group("Threads")
                .context(CONTEXT),
            Command::new("Allow", AllowApproval)
                .description("Allows what the agent is asking to do")
                .group("Threads")
                .context(CONTEXT),
            Command::new("Allow for session", AllowApprovalForSession)
                .description("Allows it, and the same again until the session ends")
                .group("Threads")
                .context(CONTEXT),
            Command::new("Deny", DenyApproval)
                .description("Denies what the agent is asking to do")
                .group("Threads")
                .context(CONTEXT),
        ],
    );
}
