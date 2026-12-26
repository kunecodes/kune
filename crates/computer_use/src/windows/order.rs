use windows::Win32::{
    Foundation::{COLORREF, HWND, POINT, RECT},
    Graphics::Gdi::{
        CombineRgn, CreateRectRgnIndirect, DeleteObject, HRGN, NULLREGION, RGN_AND, RGN_DIFF,
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_RBUTTON, VK_RETURN,
            VK_RWIN, VK_TAB,
        },
        WindowsAndMessaging::*,
    },
};

use super::{keyboard, list};

/// Browsers and apps made with their engines don't draw while other windows cover them fully.
const SLEEPERS: [&str; 2] = [list::CHROMIUM, "MozillaWindowClass"];

/// Where a window was among the others. Some raise themselves when clicked, even in the
/// background, and would end up over what the person is looking at.
pub(super) struct Stand {
    window: HWND,
    above: Option<HWND>,
    below: Option<HWND>,
    front: HWND,
    input: u32,
}

impl Stand {
    pub fn of(window: HWND) -> Option<Self> {
        let order = shown();
        let at = order.iter().position(|&hwnd| hwnd == window)?;
        let own = |hwnd: &&HWND| list::belongs_to(**hwnd, window);
        Some(Self {
            window,
            above: order[..at].iter().rev().find(|hwnd| !own(hwnd)).copied(),
            below: order.get(at + 1).copied(),
            front: unsafe { GetForegroundWindow() },
            input: {
                has_pressed();
                keyboard::last_input()
            },
        })
    }

    /// `at_once` is for right after an action. Later, a mouse over the window counts as the person
    /// having brought it to the front, as other apps can take the sign that they pressed something.
    pub fn put_back(&self, at_once: bool) {
        let front = unsafe { GetForegroundWindow() };
        if front != self.front && list::belongs_to(front, self.window) {
            let person_did = keyboard::last_input() != self.input
                && (has_pressed() || !at_once && list::belongs_to(pointed_at(), self.window));
            if person_did {
                return;
            }
            keyboard::to_front(self.front);
        } else if front == self.window {
            return;
        }
        let order = shown();
        let place = |window: HWND| order.iter().position(|&hwnd| hwnd == window);
        let (Some(now), Some(above)) = (place(self.window), self.above.and_then(place)) else {
            return;
        };
        // The person may have moved the one above it to the back instead.
        let stayed = self.below.and_then(place).is_none_or(|below| above < below);
        if now < above && stayed {
            let keep = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS;
            let _ = unsafe { SetWindowPos(self.window, self.above, 0, 0, 0, 0, keep) };
        }
    }
}

/// Whether the person has pressed anything that switches windows since the last time this was asked.
pub(super) fn has_pressed() -> bool {
    let keys = [
        VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_TAB, VK_ESCAPE, VK_RETURN, VK_LWIN, VK_RWIN,
    ];
    // Without stopping at the first, or the others' signs would stay for next time.
    keys.map(|key| unsafe { GetAsyncKeyState(key.0.into()) } != 0)
        .contains(&true)
}

pub(super) fn pointed_at() -> HWND {
    let mut at = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut at);
        GetAncestor(WindowFromPoint(at), GA_ROOT)
    }
}

/// Behind all others, but never one that's meant to stay on top, as it would lose that.
pub(super) fn to_back(window: HWND) {
    let style = WINDOW_EX_STYLE(unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32);
    if !style.contains(WS_EX_TOPMOST) {
        let keep = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS;
        let _ = unsafe { SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, keep) };
    }
}

pub(super) fn is_above(window: HWND, other: HWND) -> bool {
    let order = shown();
    let place = |window: HWND| order.iter().position(|&hwnd| hwnd == window);
    (place(window).zip(place(other))).is_some_and(|(window, other)| window < other)
}

/// Topmost first.
fn shown() -> Vec<HWND> {
    let mut all = list::all();
    all.retain(|&hwnd| {
        let shows = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
        shows && !list::is_cloaked(hwnd)
    });
    all
}

/// Whether its pictures may be old, as it doesn't draw at the moment.
pub(super) fn sleeps(window: HWND) -> bool {
    let class = list::class(window);
    SLEEPERS.iter().any(|sleeper| class.starts_with(sleeper)) && is_covered(window)
}

fn is_covered(window: HWND) -> bool {
    let Some(frame) = list::frame(window) else {
        return false;
    };
    let mut on_screen = RECT {
        left: unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) },
        top: unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) },
        ..Default::default()
    };
    on_screen.right = on_screen.left + unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    on_screen.bottom = on_screen.top + unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    let left = Region::new(&frame);
    let mut empty = left.combine(&Region::new(&on_screen), RGN_AND);
    for above in (shown().into_iter())
        .take_while(|&hwnd| hwnd != window)
        .filter(|&hwnd| is_solid(hwnd))
    {
        if empty {
            break;
        }
        if let Some(frame) = list::frame(above) {
            empty = left.combine(&Region::new(&frame), RGN_DIFF);
        }
    }
    empty
}

fn is_solid(hwnd: HWND) -> bool {
    let style = WINDOW_EX_STYLE(unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32);
    if style.contains(WS_EX_TRANSPARENT) || style.contains(WS_EX_TOOLWINDOW) {
        return false;
    }
    if !style.contains(WS_EX_LAYERED) {
        return true;
    }
    let (mut color, mut alpha, mut flags) = (COLORREF(0), 0, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
    let known = unsafe {
        GetLayeredWindowAttributes(hwnd, Some(&mut color), Some(&mut alpha), Some(&mut flags))
    };
    known.is_ok() && !flags.contains(LWA_COLORKEY) && (!flags.contains(LWA_ALPHA) || alpha == 255)
}

struct Region(HRGN);

impl Region {
    fn new(area: &RECT) -> Self {
        Self(unsafe { CreateRectRgnIndirect(area) })
    }

    /// Whether nothing is left of it.
    fn combine(&self, other: &Self, how: windows::Win32::Graphics::Gdi::RGN_COMBINE_MODE) -> bool {
        unsafe { CombineRgn(Some(self.0), Some(self.0), Some(other.0), how) == NULLREGION }
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}
