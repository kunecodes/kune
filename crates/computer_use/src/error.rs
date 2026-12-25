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
