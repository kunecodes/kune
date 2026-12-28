use std::collections::HashSet;

use client::ThreadRef;
use gpui::{App, Global};

/// The threads whose title is being generated, for whoever shows titles. Notifies as a global.
#[derive(Default)]
pub struct Titling(HashSet<ThreadRef>);

impl Global for Titling {}

impl Titling {
    pub fn contains(thread: ThreadRef, cx: &App) -> bool {
        (cx.try_global::<Self>()).is_some_and(|titling| titling.0.contains(&thread))
    }

    pub(crate) fn start(thread: ThreadRef, cx: &mut App) {
        cx.default_global::<Self>().0.insert(thread);
    }

    /// For a thread that no longer waits for its title, like one the user has just named.
    pub fn stop(thread: ThreadRef, cx: &mut App) {
        if Self::contains(thread, cx) {
            cx.default_global::<Self>().0.remove(&thread);
        }
    }
}
