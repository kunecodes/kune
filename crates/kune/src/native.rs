// What GPUI has no way to say about windows of two processes changing places. Only Windows
// needs it; elsewhere the new window simply opens over the old one.

use gpui::Window;
use updater::Stand;

#[cfg(windows)]
mod imp {
    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use updater::Stand;
    use windows_sys::Win32::{
        Foundation::HWND,
        Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute},
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, IsIconic, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SetWindowPos,
        },
    };

    fn hwnd(window: &Window) -> Option<HWND> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
            _ => None,
        }
    }

    // Windows zooms and fades windows in and out, which would show the seam.
    fn stop_animations(hwnd: HWND, stop: bool) {
        let stop = i32::from(stop);
        // SAFETY: the attribute takes a BOOL, which outlives the call.
        let result = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED as u32,
                (&raw const stop).cast(),
                size_of::<i32>() as u32,
            )
        };
        if result < 0 {
            tracing::debug!(result, "couldn't change the window's animations");
        }
    }

    pub fn let_go(window: &Window, process: u32) {
        if let Some(hwnd) = hwnd(window) {
            stop_animations(hwnd, true);
        }
        // Only the active process can hand that on; if this isn't, the other needn't be.
        // SAFETY: takes any ID.
        unsafe { AllowSetForegroundWindow(process) };
    }

    pub fn is_minimized(window: &Window) -> bool {
        // SAFETY: takes any handle.
        hwnd(window).is_some_and(|hwnd| unsafe { IsIconic(hwnd) } != 0)
    }

    pub fn handle(window: &Window) -> Option<i64> {
        hwnd(window).map(|hwnd| hwnd as i64)
    }

    pub fn show_over(window: &mut Window, stand: &Stand) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        if stand.minimized {
            return window.minimize_window();
        }
        if stand.active {
            stop_animations(hwnd, true);
            window.activate_window();
            return;
        }
        // Behind another app's window: right under the old one instead of on top.
        if let Some(old) = stand.handle {
            // SAFETY: fails for a window that's gone.
            unsafe {
                SetWindowPos(
                    hwnd,
                    old as HWND,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                )
            };
        }
    }

    pub fn settled(window: &Window) {
        if let Some(hwnd) = hwnd(window) {
            stop_animations(hwnd, false);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use gpui::Window;
    use updater::Stand;

    pub fn let_go(_: &Window, _: u32) {}

    pub fn is_minimized(_: &Window) -> bool {
        false
    }

    pub fn handle(_: &Window) -> Option<i64> {
        None
    }

    pub fn show_over(window: &mut Window, stand: &Stand) {
        if stand.active {
            window.activate_window();
        }
    }

    pub fn settled(_: &Window) {}
}

// The old window, before `process` shows its own.
pub fn let_go(window: &Window, process: u32) {
    imp::let_go(window, process);
}

pub fn is_minimized(window: &Window) -> bool {
    imp::is_minimized(window)
}

pub fn handle(window: &Window) -> Option<i64> {
    imp::handle(window)
}

pub fn show_over(window: &mut Window, stand: &Stand) {
    imp::show_over(window, stand);
}

// Once the old window is gone.
pub fn settled(window: &Window) {
    imp::settled(window);
}
