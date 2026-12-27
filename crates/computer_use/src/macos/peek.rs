use std::{cell::LazyCell, thread, time::Duration};

use objc2::rc::autoreleasepool;
use objc2_core_graphics::{CGDisplayBounds, CGGetActiveDisplayList};

use super::{
    area::Area,
    ax::Element,
    list,
    list::{Handle, MENU_LAYER, Shown},
    tree,
};
use crate::motion::Point;

/// How long a page takes to draw again.
const WAKE: Duration = Duration::from_millis(250);
const MENU_BAR_LAYER: i64 = 24;
const DOCK_LAYER: i64 = 20;

/// Chromium puts a page to sleep once other windows cover all of its own: it draws nothing, and its
/// elements stay as they were. Apps that draw themselves often stop too. A single point that shows wakes it, so for as long as this lives the
/// window is moved as little as that takes.
pub(super) enum Peek {
    /// It draws as it is.
    Awake,
    /// Until this is dropped.
    Moved(#[expect(dead_code)] Moved),
    /// There's nowhere it could show.
    Asleep,
}

pub(super) struct Moved {
    window: Element,
    from: (i32, i32),
    to: (i32, i32),
}

impl Peek {
    pub fn of(window: &Handle) -> Self {
        if !tree::is_chromium(window) && !tree::draws_itself(window) {
            return Self::Awake;
        }
        let (by_x, by_y) = match shift(&window.area, &free(window.id)) {
            Some((0, 0)) => return Self::Awake,
            Some(by) => by,
            None => return Self::Asleep,
        };
        let from = (window.area.left, window.area.top);
        let moved = Moved {
            window: window.element.clone(),
            from,
            to: (from.0 + by_x, from.1 + by_y),
        };
        if moved.window.set_place(moved.to).is_err() {
            return Self::Asleep;
        }
        thread::sleep(WAKE);
        Self::Moved(moved)
    }
}

impl Drop for Moved {
    fn drop(&mut self) {
        // The person may have moved it meanwhile.
        let now = self.window.area().map(|area| (area.left, area.top));
        if now == Some(self.to) {
            let _ = self.window.set_place(self.from);
        }
    }
}

/// The parts of the screens that nothing over the window covers.
fn free(window: u32) -> Vec<Area> {
    let displays = displays();
    let covers = covers(window, list::on_screen(), &displays);
    covers.iter().fold(displays, |free, cover| {
        (free.iter())
            .flat_map(|part| part.without(&cover.area))
            .collect()
    })
}

/// What hides the things below it, of all that's over the window, topmost first.
fn covers(window: u32, shown: Vec<Shown>, displays: &[Area]) -> Vec<Shown> {
    let apps = LazyCell::new(list::all_running);
    (shown.into_iter())
        .take_while(|other| other.id != window)
        // The Dock's window spans the whole screen, but shows only at its edge.
        .filter(|cover| cover.layer < DOCK_LAYER || cover.layer == MENU_BAR_LAYER)
        .filter(|cover| {
            // Helpers that dim or blur the screen lay a window over all of it that shows what's
            // below.
            let whole = (displays.iter()).any(|display| display.within(&cover.area) == *display);
            !whole || apps.contains(&cover.pid)
        })
        .collect()
}

/// Whether what the person sees at a point is the window, or a menu or sheet of it. `None` if it
/// can't be told right now. Asks no app, as the thread that draws the cursors can't wait for one.
pub(crate) fn shows_at(window: u32, at: Point) -> Option<bool> {
    autoreleasepool(|_| {
        let shown = list::on_screen();
        let Some(own) = shown.iter().find(|other| other.id == window).cloned() else {
            return Some(false);
        };
        let is_there =
            |other: &Shown| (other.area).contains(at.x.round() as i32, at.y.round() as i32);
        let is_menu = |other: &Shown| other.pid == own.pid && other.layer == MENU_LAYER;
        if shown.iter().any(|other| is_menu(other) && is_there(other)) {
            return Some(true);
        }
        match covers(window, shown, &displays())
            .into_iter()
            .find(is_there)
        {
            None => Some(is_there(&own)),
            Some(cover) if cover.pid == own.pid => list::is_known(cover.id).map(|known| !known),
            Some(_) => Some(false),
        }
    })
}

/// The smallest move after which it shows somewhere.
fn shift(window: &Area, free: &[Area]) -> Option<(i32, i32)> {
    let along = |start: i32, end: i32, from: i32, to: i32| {
        if end <= from {
            from - end + 1
        } else if start >= to {
            to - start - 1
        } else {
            0
        }
    };
    (free.iter())
        .map(|part| {
            (
                along(window.left, window.right, part.left, part.right),
                along(window.top, window.bottom, part.top, part.bottom),
            )
        })
        .min_by_key(|(x, y)| x.abs() + y.abs())
}

fn displays() -> Vec<Area> {
    const MOST: usize = 16;
    let mut ids = [0; MOST];
    let mut count = 0;
    unsafe { CGGetActiveDisplayList(MOST as u32, ids.as_mut_ptr(), &mut count) };
    (ids.iter().take(count as usize))
        .map(|&id| {
            let bounds = CGDisplayBounds(id);
            Area::new(bounds.origin, bounds.size)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: i32, top: i32, right: i32, bottom: i32) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn a_covered_window_moves_only_until_a_point_shows() {
        let screen = area(0, 0, 1000, 800);
        let free = screen.without(&area(0, 30, 1000, 750));
        assert_eq!(free, [area(0, 0, 1000, 30), area(0, 750, 1000, 800)]);
        let covered = area(100, 200, 500, 600);
        assert_eq!(shift(&covered, &free), Some((0, 151)));
        assert_eq!(shift(&area(100, 700, 500, 760), &free), Some((0, 0)));
        assert_eq!(shift(&covered, &[]), None);
    }

    #[test]
    fn what_a_window_leaves_free_is_split_around_it() {
        let screen = area(0, 0, 10, 10);
        assert_eq!(screen.without(&area(20, 20, 30, 30)), [screen]);
        assert!(screen.without(&screen).is_empty());
        let around = screen.without(&area(2, 3, 5, 6));
        let size = |area: &Area| area.size().0 * area.size().1;
        assert_eq!(around.iter().map(size).sum::<i32>(), 100 - 9);
    }
}
