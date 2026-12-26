use std::{
    thread,
    time::{Duration, Instant},
};

use objc2_app_kit::NSWorkspace;
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};

use super::{
    ax::Element,
    list::{self, Handle, Shown},
};

const FRONT_LIMIT: Duration = Duration::from_millis(600);
const POLL: Duration = Duration::from_millis(5);

/// The app the person is in.
pub(super) fn app() -> Option<i32> {
    let is_front = |pid: &i32| Element::app(*pid).flag("AXFrontmost");
    // It's only kept up to date where the main thread handles events, so it's just a first guess.
    let known = (NSWorkspace::sharedWorkspace().frontmostApplication())
        .map(|app| app.processIdentifier())
        .filter(|&pid| pid == std::process::id() as i32 || is_front(&pid));
    known.or_else(|| {
        let mut asked = Vec::new();
        (list::on_screen().into_iter().map(|window| window.pid))
            .chain(list::all_running())
            .find(|pid| {
                let is_new = !asked.contains(pid);
                asked.push(*pid);
                is_new && is_front(pid)
            })
    })
}

/// Whether it got there.
pub(super) fn bring(pid: i32) -> bool {
    let app = Element::app(pid);
    let _ = app.set_flag("AXFrontmost", true);
    let start = Instant::now();
    while !app.flag("AXFrontmost") {
        if start.elapsed() >= FRONT_LIMIT {
            return false;
        }
        thread::sleep(POLL);
    }
    true
}

/// How often the person has pressed a key or button. What agents send doesn't count.
pub(super) fn presses() -> u32 {
    [
        CGEventType::LeftMouseDown,
        CGEventType::RightMouseDown,
        CGEventType::KeyDown,
    ]
    .into_iter()
    .map(|kind| CGEventSource::counter_for_event_type(CGEventSourceStateID::HIDSystemState, kind))
    .fold(0, u32::wrapping_add)
}

/// Where a window was among the others. Some apps raise theirs when clicked, or take the front.
pub(super) struct Stand {
    window: u32,
    pid: i32,
    front: Option<i32>,
    /// Other apps' windows over it, topmost first.
    above: Vec<Shown>,
    presses: u32,
}

impl Stand {
    pub fn of(window: &Handle) -> Self {
        Self {
            window: window.id,
            pid: window.pid,
            front: app(),
            above: above(window.id, window.pid),
            presses: presses(),
        }
    }

    /// Unless the person did something meanwhile, as then it may be their doing.
    pub fn put_back(&self) {
        if self.front == Some(self.pid) || presses() != self.presses {
            return;
        }
        if let Some(front) = self.front
            && Element::app(self.pid).flag("AXFrontmost")
        {
            bring(front);
        }
        let now = above(self.window, self.pid);
        let is_above = |window: &Shown| now.iter().any(|other| other.id == window.id);
        let shown = list::on_screen();
        let below: Vec<&Shown> = (self.above.iter())
            .filter(|window| !is_above(window) && shown.iter().any(|other| other.id == window.id))
            .collect();
        // The lowest first, so that they end up as they were.
        for window in below.into_iter().rev() {
            raise(window, &shown);
        }
    }
}

fn above(id: u32, pid: i32) -> Vec<Shown> {
    let shown = list::on_screen();
    if !shown.iter().any(|window| window.id == id) {
        return Vec::new();
    }
    (shown.into_iter())
        .take_while(|window| window.id != id)
        .filter(|window| window.layer == 0 && window.pid != pid)
        .collect()
}

/// Among the windows, without giving its app the focus. It never gets over the front app's.
fn raise(window: &Shown, shown: &[Shown]) {
    let own = list::handles(window.pid, shown);
    if let Some(handle) = own.iter().find(|handle| handle.id == window.id) {
        let _ = handle.element.perform("AXRaise");
    }
}
