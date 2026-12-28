use std::{
    thread,
    time::{Duration, Instant},
};

use objc2::rc::Retained;
use objc2_app_kit::{
    NSEvent, NSEventModifierFlags, NSEventType, NSPasteboard, NSPasteboardNameDrag,
};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{CGEvent, CGEventField, CGEventType};
use objc2_foundation::NSProcessInfo;

use super::{area::Area, screen::main_height};
use crate::{Direction, Error, Tap, motion::Path};

const HOLD: Duration = Duration::from_millis(30);
const MOVE_STEP: Duration = Duration::from_millis(12);
/// Before letting go, as some apps only see where a drag is a moment later.
const DROP_WAIT: Duration = Duration::from_millis(60);
/// A frame, to draw the last of a stroke.
const STROKE_WAIT: Duration = Duration::from_millis(17);
const CANCEL_WAIT: Duration = Duration::from_millis(100);
const ESCAPE: u16 = 53;
/// Scrolling by a page goes in these many steps.
const NOTCHES: i32 = 5;

/// A spot in a window, for events that go only to its app: the person's mouse stays where it is.
pub(super) struct Hit {
    pub pid: i32,
    /// The window itself, or something it has open.
    pub window: u32,
    pub area: Area,
    pub x: i32,
    pub y: i32,
    /// Whether a web page is there.
    pub web: bool,
}

impl Hit {
    pub fn tap(&self, tap: Tap) -> Result<(), Error> {
        let (down, up) = match tap {
            Tap::Right => (NSEventType::RightMouseDown, NSEventType::RightMouseUp),
            _ => (NSEventType::LeftMouseDown, NSEventType::LeftMouseUp),
        };
        // AppKit drops the first click on a window that isn't in front, unless its view asks for
        // it. It goes only by a click count of 1. A page makes a click of any other but 0, and 2
        // is a double click. With a second one AppKit lets both through.
        let counts: &[isize] = match tap {
            Tap::Single if self.web => &[3],
            Tap::Single => &[0],
            Tap::Double => &[1, 2],
            Tap::Right => &[1],
        };
        let at = (self.x.into(), self.y.into());
        for &count in counts {
            self.send(down, at, count)?;
            thread::sleep(HOLD);
            self.send(up, at, count)?;
            thread::sleep(HOLD);
        }
        Ok(())
    }

    /// Along `path`, in step with the cursor.
    pub fn drag(
        &self,
        path: &Path,
        frame: f32,
        going: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut at = (f64::from(self.x), f64::from(self.y));
        let dragged = drags();
        self.send(NSEventType::LeftMouseDown, at, 0)?;
        let start = Instant::now();
        let mut moved = || -> Result<(), Error> {
            // AppKit merges moves that come faster than an app takes them, so a stroke is only the
            // points that make it.
            if path.draws() {
                for (point, when) in path.steps(frame) {
                    thread::sleep(when.saturating_sub(start.elapsed()));
                    going()?;
                    at = (point.x.into(), point.y.into());
                    self.send(NSEventType::LeftMouseDragged, at, 0)?;
                    self.cancel_drag_and_drop(dragged)?;
                }
                thread::sleep(STROKE_WAIT);
                return self.cancel_drag_and_drop(dragged);
            }
            loop {
                thread::sleep(MOVE_STEP);
                going()?;
                let next = path.at(start.elapsed());
                let point = next.unwrap_or(path.end());
                at = (point.x.into(), point.y.into());
                self.send(NSEventType::LeftMouseDragged, at, 0)?;
                self.cancel_drag_and_drop(dragged)?;
                if next.is_none() {
                    thread::sleep(DROP_WAIT);
                    return self.cancel_drag_and_drop(dragged);
                }
            }
        };
        let result = moved();
        // Whatever happened, or the app would think the button is still down.
        let let_go = self.send(NSEventType::LeftMouseUp, at, 0);
        result.and(let_go)
    }

    /// macOS runs a drag and drop with the real mouse, so it would end up wherever the person has
    /// theirs. `before` is how many there had been.
    fn cancel_drag_and_drop(&self, before: isize) -> Result<(), Error> {
        if drags() == before {
            return Ok(());
        }
        for down in [true, false] {
            let escape = CGEvent::new_keyboard_event(None, ESCAPE, down);
            CGEvent::post_to_pid(self.pid, escape.as_deref());
        }
        thread::sleep(CANCEL_WAIT);
        Err(Error::DragAndDrop)
    }

    /// By most of `page`, how long what scrolls there is.
    pub fn scroll(&self, direction: Direction, page: i32) -> Result<(), Error> {
        let step = i64::from((page * 4 / 5 / NOTCHES).max(20));
        let (down, right) = match direction {
            Direction::Up => (step, 0),
            Direction::Down => (-step, 0),
            Direction::Left => (0, step),
            Direction::Right => (0, -step),
        };
        for _ in 0..NOTCHES {
            // There's no public way to make a wheel event for a window but this one.
            let event = self.event(NSEventType::MouseMoved, (self.x.into(), self.y.into()), 0)?;
            let event = Some(&*event);
            CGEvent::set_type(event, CGEventType::ScrollWheel);
            let set = |field, value| CGEvent::set_integer_value_field(event, field, value);
            set(CGEventField::ScrollWheelEventIsContinuous, 1);
            for (delta, lines, fixed, points) in [
                (
                    down,
                    CGEventField::ScrollWheelEventDeltaAxis1,
                    CGEventField::ScrollWheelEventFixedPtDeltaAxis1,
                    CGEventField::ScrollWheelEventPointDeltaAxis1,
                ),
                (
                    right,
                    CGEventField::ScrollWheelEventDeltaAxis2,
                    CGEventField::ScrollWheelEventFixedPtDeltaAxis2,
                    CGEventField::ScrollWheelEventPointDeltaAxis2,
                ),
            ] {
                // Setting one changes the others, and points are what apps go by.
                set(lines, delta / 10);
                CGEvent::set_double_value_field(event, fixed, delta as f64 / 10.0);
                set(points, delta);
            }
            CGEvent::post_to_pid(self.pid, event);
            thread::sleep(MOVE_STEP);
        }
        Ok(())
    }

    fn send(&self, kind: NSEventType, at: (f64, f64), count: isize) -> Result<(), Error> {
        CGEvent::post_to_pid(self.pid, Some(&*self.event(kind, at, count)?));
        Ok(())
    }

    /// AppKit makes events for one window, which a plain `CGEvent` can't be. It takes the place in
    /// another app's window as if it were on the screen, from the bottom. Setting the location
    /// afterwards would lose it.
    fn event(
        &self,
        kind: NSEventType,
        (x, y): (f64, f64),
        count: isize,
    ) -> Result<CFRetained<CGEvent>, Error> {
        let place = CGPoint::new(
            x - f64::from(self.area.left),
            main_height() - (y - f64::from(self.area.top)),
        );
        let is_up = matches!(kind, NSEventType::LeftMouseUp | NSEventType::RightMouseUp);
        let event: Option<Retained<NSEvent>> = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            place,
            NSEventModifierFlags::empty(),
            NSProcessInfo::processInfo().systemUptime(),
            self.window as isize,
            None,
            0,
            count,
            if is_up { 0.0 } else { 1.0 },
        );
        (event.and_then(|event| event.CGEvent()))
            .map(Into::into)
            .ok_or_else(|| Error::Os("the click couldn't be made".into()))
    }
}

/// How many drag and drops there have been, by any app. Each puts what it takes along there.
fn drags() -> isize {
    NSPasteboard::pasteboardWithName(unsafe { NSPasteboardNameDrag }).changeCount()
}
