use crate::Access;

/// Agents read these, so each says what to do next.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("there's no open window {0}; list the windows again")]
    NoWindow(u32),
    #[error("the window is minimized; open it with its ID first")]
    Minimized,
    #[error("there's no app called {0:?} on this computer")]
    NoApp(String),
    #[error("there's no app called {name:?} on this computer; similar ones: {similar}")]
    SimilarApps { name: String, similar: String },
    #[error("several apps fit {name:?}; say which one: {found}")]
    SeveralApps { name: String, found: String },
    #[error("{0} runs commands, so you can't open it; use your own tools for those")]
    Terminal(String),
    #[error(
        "the person doesn't let agents use {0}; do without it, and don't look for a way around"
    )]
    AppBlocked(String),
    #[error(
        "{0} was started but shows no window yet; it may need longer or something from the person, so list the windows in a moment and don't start it again"
    )]
    NoWindowYet(String),
    #[error("the window isn't responding; wait a moment and try again")]
    NotResponding,
    #[error("the window shows no elements; take a screenshot to see it")]
    Empty,
    #[error("there's no {0}, or not anymore; read the window again")]
    UnknownElement(String),
    #[error("the window shows nothing called {0}; read it to see what it does")]
    NoElement(String),
    #[error("the window shows nothing called {name}; similar: {similar}")]
    SimilarElements { name: String, similar: String },
    #[error("several elements are called {name}; use a ref instead: {found}")]
    SeveralElements { name: String, found: String },
    #[error("waited {seconds} seconds, but {text} didn't show; read the window to see what does")]
    NotShown { text: String, seconds: u64 },
    #[error("waited {seconds} seconds, but {text} still shows; wait again if it needs longer")]
    StillShown { text: String, seconds: u64 },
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
    #[error("there was no picture of that window yet, and positions are in its pixels")]
    NoPicture,
    #[error("that's outside the latest picture of the window")]
    Outside,
    #[error(
        "the window's size has changed since your latest picture of it, so nothing was done there; use the new one"
    )]
    Resized,
    #[error(
        "something else is at that spot by now, so nothing was done there; use the new picture"
    )]
    Changed,
    #[error(
        "the window shows something else than in your latest picture, so nothing was done there; the person may be using it, so look at the new picture before going on"
    )]
    OtherPage,
    #[error("that's the window's frame or a scroll bar, which can't be used in the background")]
    Frame,
    #[error(
        "this app hears only the real mouse there; read the window for an element to use instead"
    )]
    OnlyRealMouse,
    #[error(
        "another window covers that spot, and this app doesn't scroll there then; press pagedown in it instead"
    )]
    Covered,
    #[error(
        "the app turned that into a drag and drop, which would land under the person's own mouse, so it was cancelled; use cut and paste or a menu instead"
    )]
    DragAndDrop,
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
    #[error(
        "macOS doesn't let this app do that yet; ask the person to allow it under {} in System Settings, Privacy & Security, and don't look for a way around", .0.name()
    )]
    NoAccess(Access),
    #[error("computer use isn't available on this system yet")]
    Unsupported,
    #[error("the person stopped it")]
    Cancelled,
    #[error("computer use has stopped")]
    Stopped,
    #[error("{0}")]
    Os(String),
}
