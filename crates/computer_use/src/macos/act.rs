use std::{thread, time::Duration};

use super::{ax::Element, tree};
use crate::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Done,
    /// Sent, but the app hasn't returned from it.
    Busy,
}

const ANSWER_LIMIT: f32 = 2.0;

/// How to click it through its app, which takes neither the mouse nor the focus. `None` if only
/// the mouse can.
pub(super) fn click(element: &Element, role: &str) -> Option<Result<Outcome, Error>> {
    let actions = element.actions();
    // First, since an item's other actions are what a double click does.
    if matches!(role, "item" | "treeitem") && element.settable("AXSelected") {
        return Some(element.set_flag("AXSelected", true).map(|()| Outcome::Done));
    }
    let action = ["AXPress", "AXPick"]
        .into_iter()
        .find(|action| actions.iter().any(|own| own == action))?;
    tree::wait_awake(element);
    element.limit(ANSWER_LIMIT);
    let result = match element.perform(action) {
        // An app with a menu or dialog open answers only once it's closed, but it can be read.
        Err(Error::NotResponding) => match element.pid().map(Element::app) {
            Some(app) if app.get("AXRole").is_ok() => Ok(Outcome::Done),
            _ => Ok(Outcome::Busy),
        },
        result => result.map(|()| Outcome::Done),
    };
    Some(result)
}

/// Whether the field took it.
pub(super) fn set_text(element: &Element, text: &str) -> Result<bool, Error> {
    element.set_text("AXValue", text)?;
    // Some fields take the call and ignore it. Passwords don't read back.
    let password = element.text("AXSubrole").as_deref() == Some("AXSecureTextField");
    let plain = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n");
    for _ in 0..10 {
        let now = element.text("AXValue");
        if password || now.is_some_and(|now| plain(now.trim_end()) == plain(text.trim_end())) {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(false)
}
