use std::{
    thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    UI::{
        HiDpi::{
            GetWindowDpiAwarenessContext, PhysicalToLogicalPointForPerMonitorDPI,
            SetThreadDpiAwarenessContext,
        },
        Input::KeyboardAndMouse::{IsWindowEnabled, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

use super::list;
use crate::{Direction, Error, Tap, motion::Path};

const HOLD: Duration = Duration::from_millis(30);
const MOVE_STEP: Duration = Duration::from_millis(12);
/// Before letting go, as some apps only see where a drag is a moment later.
const DROP_WAIT: Duration = Duration::from_millis(60);
/// A frame, to draw the last of a stroke.
const STROKE_WAIT: Duration = Duration::from_millis(17);
const CANCEL_WAIT: Duration = Duration::from_millis(100);
const ANSWER_LIMIT_MS: u32 = 500;
/// About a page.
const NOTCHES: usize = 5;
/// What has the mouse while Windows runs a drag and drop.
const DRAG_AND_DROP: &str = "CLIPBRDWNDCLASS";

/// What a click at a point would reach if nothing covered the window.
#[derive(Clone, Copy)]
pub(super) struct Hit {
    /// The window itself, or a menu or dialog of it.
    pub over: HWND,
    target: HWND,
    at: POINT,
    closes: bool,
}

pub(super) fn hit(over: HWND, at: POINT) -> Result<Hit, Error> {
    if !unsafe { IsWindowEnabled(over) }.as_bool() {
        return Err(Error::Blocked("that spot".into()));
    }
    let closes = match part(over, at)? as u32 {
        HTCLOSE => true,
        HTCLIENT | HTNOWHERE => false,
        part if part == HTTRANSPARENT as u32 => false,
        _ => return Err(Error::Frame),
    };
    let mut target = over;
    if !closes {
        loop {
            let mut local = at;
            let _ = unsafe { ScreenToClient(target, &mut local) };
            let skip = CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT;
            let child = unsafe { ChildWindowFromPointEx(target, local, skip) };
            if child.is_invalid() || child == target {
                break;
            }
            target = child;
        }
        // Chromium's inner windows pass messages on to the outer one, some of them twice. Labels
        // and the like let clicks through.
        while target != over && (is_chromium_inside(target) || part(target, at)? == HTTRANSPARENT) {
            target = unsafe { GetParent(target) }?;
        }
        if matches!(part(target, at)? as u32, HTVSCROLL | HTHSCROLL) {
            return Err(Error::Frame);
        }
    }
    Ok(Hit {
        over,
        target,
        at,
        closes,
    })
}

fn part(hwnd: HWND, at: POINT) -> Result<i32, Error> {
    let mut answer = 0;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            packed(logical(hwnd, at)),
            SMTO_ABORTIFHUNG,
            ANSWER_LIMIT_MS,
            Some(&mut answer),
        )
    };
    match sent.0 {
        0 => Err(Error::NotResponding),
        _ => Ok(answer as i32),
    }
}

fn is_chromium_inside(hwnd: HWND) -> bool {
    matches!(
        list::class(hwnd).as_str(),
        "Chrome_RenderWidgetHostHWND" | "Intermediate D3D Window"
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Hears {
    Messages,
    /// WPF gets them, but asks where the real mouse is before it presses a button.
    Some,
    /// Store apps and WinUI read the mouse another way.
    Nothing,
}

impl Hit {
    pub fn hears(&self) -> Hears {
        let class = list::class(self.target);
        if self.closes {
            Hears::Messages
        } else if class.starts_with("HwndWrapper[") {
            Hears::Some
        } else if class.starts_with("Windows.UI.")
            || class.starts_with("Microsoft.UI.")
            || class.starts_with("ApplicationFrame")
            || class.starts_with("InputSite")
        {
            Hears::Nothing
        } else {
            Hears::Messages
        }
    }

    /// Whether an element there is the better way to click. WinForms hears the button, but makes a
    /// click of it only if no other window covers the spot.
    pub fn prefers_elements(&self) -> bool {
        self.hears() != Hears::Messages
            || !self.closes && list::class(self.target).starts_with("WindowsForms10.")
    }

    pub fn tap(&self, tap: Tap) -> Result<(), Error> {
        if self.closes {
            return match tap {
                Tap::Single => self.post(WM_SYSCOMMAND, SC_CLOSE as usize, self.at),
                _ => Err(Error::Frame),
            };
        }
        let (down, up, held) = match tap {
            Tap::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP, 2),
            _ => (WM_LBUTTONDOWN, WM_LBUTTONUP, 1),
        };
        self.at_client(WM_MOUSEMOVE, 0, self.at)?;
        self.at_client(down, held, self.at)?;
        thread::sleep(HOLD);
        self.at_client(up, 0, self.at)?;
        if tap == Tap::Double {
            thread::sleep(HOLD);
            // Windows sends this only to windows that ask for it, and others count for themselves.
            let asks = unsafe { GetClassLongW(self.target, GCL_STYLE) } & CS_DBLCLKS.0 != 0;
            let again = if asks { WM_LBUTTONDBLCLK } else { down };
            self.at_client(again, held, self.at)?;
            thread::sleep(HOLD);
            self.at_client(up, 0, self.at)?;
        }
        Ok(())
    }

    /// Along `path`, in step with the cursor.
    pub fn drag(&self, path: &Path, going: &dyn Fn() -> Result<(), Error>) -> Result<(), Error> {
        if self.closes {
            return Err(Error::Frame);
        }
        self.at_client(WM_MOUSEMOVE, 0, self.at)?;
        self.at_client(WM_LBUTTONDOWN, 1, self.at)?;
        let start = Instant::now();
        let mut at = self.at;
        let mut last = Duration::ZERO;
        let mut moved = || -> Result<(), Error> {
            loop {
                thread::sleep(MOVE_STEP);
                going()?;
                let now = start.elapsed();
                let next = path.at(now);
                for point in path.corners(last, now).chain([next.unwrap_or(path.end())]) {
                    at = POINT {
                        x: point.x.round() as i32,
                        y: point.y.round() as i32,
                    };
                    self.at_client(WM_MOUSEMOVE, 1, at)?;
                }
                last = now;
                self.cancel_drag_and_drop()?;
                if next.is_none() {
                    thread::sleep(if path.draws() { STROKE_WAIT } else { DROP_WAIT });
                    return self.cancel_drag_and_drop();
                }
            }
        };
        let result = moved();
        // Whatever happened, or the app would think the button is still down.
        let let_go = self.at_client(WM_LBUTTONUP, 0, at);
        result.and(let_go)
    }

    /// A drag and drop between apps follows the real mouse, so its drop would land wherever the
    /// person has theirs.
    fn cancel_drag_and_drop(&self) -> Result<(), Error> {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let thread = unsafe { GetWindowThreadProcessId(self.target, None) };
        if unsafe { GetGUIThreadInfo(thread, &mut info) }.is_err()
            || info.hwndCapture.is_invalid()
            || list::class(info.hwndCapture) != DRAG_AND_DROP
        {
            return Ok(());
        }
        let escape = WPARAM(VK_ESCAPE.0 as usize);
        unsafe {
            PostMessageW(
                Some(info.hwndCapture),
                WM_KEYDOWN,
                escape,
                LPARAM(0x0001_0001),
            )?;
            PostMessageW(
                Some(info.hwndCapture),
                WM_KEYUP,
                escape,
                LPARAM(0xC001_0001),
            )?;
        }
        thread::sleep(CANCEL_WAIT);
        Err(Error::DragAndDrop)
    }

    pub fn scroll(&self, direction: Direction) -> Result<(), Error> {
        let (message, delta) = match direction {
            Direction::Up => (WM_MOUSEWHEEL, WHEEL_DELTA as i32),
            Direction::Down => (WM_MOUSEWHEEL, -(WHEEL_DELTA as i32)),
            Direction::Right => (WM_MOUSEHWHEEL, WHEEL_DELTA as i32),
            Direction::Left => (WM_MOUSEHWHEEL, -(WHEEL_DELTA as i32)),
        };
        self.at_client(WM_MOUSEMOVE, 0, self.at)?;
        for _ in 0..NOTCHES {
            self.post(message, ((delta as u16 as u32) << 16) as usize, self.at)?;
            thread::sleep(MOVE_STEP);
        }
        Ok(())
    }

    /// Chromium hands the wheel to whichever window shows at that spot, which may be the person's.
    pub fn loses_wheel(&self) -> bool {
        list::class(self.over).starts_with(list::CHROMIUM)
            && unsafe { GetAncestor(WindowFromPoint(self.at), GA_ROOT) } != self.over
    }

    fn at_client(&self, message: u32, held: usize, at: POINT) -> Result<(), Error> {
        let mut local = logical(self.target, at);
        // Mouse messages are in the app's own pixels, which Windows scales for some apps.
        let _ = unsafe {
            let own = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(self.target));
            let changed = ScreenToClient(self.target, &mut local);
            SetThreadDpiAwarenessContext(own);
            changed
        };
        self.send(message, held, local)
    }

    fn post(&self, message: u32, w: usize, at: POINT) -> Result<(), Error> {
        self.send(message, w, logical(self.target, at))
    }

    fn send(&self, message: u32, w: usize, at: POINT) -> Result<(), Error> {
        Ok(unsafe { PostMessageW(Some(self.target), message, WPARAM(w), packed(at)) }?)
    }
}

/// A point on the screen as the app counts it.
fn logical(hwnd: HWND, mut at: POINT) -> POINT {
    let _ = unsafe { PhysicalToLogicalPointForPerMonitorDPI(Some(hwnd), &mut at) };
    at
}

fn packed(at: POINT) -> LPARAM {
    LPARAM(((at.y as u16 as u32) << 16 | at.x as u16 as u32) as i32 as isize)
}
