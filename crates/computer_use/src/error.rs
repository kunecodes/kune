/// Agents read these, so each says what to do next.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("there's no open window {0}; list the windows again")]
    NoWindow(u32),
    #[error("the window is minimized; ask the person to restore it")]
    Minimized,
    #[error("the window isn't responding; wait a moment and try again")]
    NotResponding,
    #[error("the window shows no elements; take a screenshot to see it")]
    Empty,
    #[error("there's no {0}, or not anymore; read the window again")]
    UnknownElement(String),
    #[error("{0} is gone or has changed; read the window again")]
    Stale(String),
    #[error("{0} is disabled")]
    Disabled(String),
    #[error("{0} is behind an open dialog; answer that first")]
    Blocked(String),
    #[error("{0} didn't take the text")]
    Ignored(String),
    #[error("{element} can't be {action} in the background")]
    Unable {
        element: String,
        action: &'static str,
    },
    #[error("there's no key called {0}; use names like ctrl+s, enter or f5")]
    UnknownKey(String),
    #[error("{0} isn't for the app but for the whole computer, so you can't press it")]
    SystemKeys(String),
    #[error(
        "the person is busy at their computer, and typing would interrupt them; do without it or try again later"
    )]
    PersonTyping,
    #[error(
        "the app took the text, but it reads differently there, which may be the app correcting it; read the window to check"
    )]
    Differs,
    #[error("{0} doesn't take keys; type in the window itself instead")]
    NoKeys(String),
    #[error("the window couldn't be brought to the front to type in it")]
    NotFocused,
    #[error(
        "another app came to the front, so the typing stopped; read the window to see how far it got"
    )]
    FocusLost,
    #[error("Windows refused; the app may be running as administrator")]
    Denied,
    #[error("computer use isn't available on this system yet")]
    Unsupported,
    #[error("the person stopped it")]
    Cancelled,
    #[error("computer use has stopped")]
    Stopped,
    #[error("{0}")]
    Os(String),
}
