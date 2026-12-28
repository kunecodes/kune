use gpui::{Hsla, Window};

// A dot over the app's icon in the taskbar. Windows only; elsewhere it does nothing.
pub struct TaskbarBadge {
    imp: imp::Badge,
    color: Option<Hsla>,
}

impl TaskbarBadge {
    pub fn new(window: &Window) -> Self {
        Self {
            imp: imp::Badge::new(window),
            color: None,
        }
    }

    pub fn set(&mut self, color: Option<Hsla>) {
        if self.color != color {
            self.color = color;
            self.imp.set(color);
        }
    }

    pub fn is_shown(&self) -> bool {
        self.color.is_some()
    }
}

#[cfg(windows)]
mod imp {
    use std::cell::Cell;

    use gpui::{Hsla, Rgba, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            UI::{
                HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
                Shell::{
                    DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass,
                    TaskbarList,
                },
                WindowsAndMessaging::{
                    CreateIcon, DestroyIcon, HICON, PostMessageW, RegisterWindowMessageW,
                    SM_CXSMICON, WM_NCDESTROY,
                },
            },
        },
        core::{PCWSTR, Result, w},
    };

    const SUBCLASS: usize = 1;
    const NONE: u32 = 0;

    pub struct Badge(Option<HWND>);

    // Owned by the window's subclass, which frees it with the window.
    struct State {
        // 0xRRGGBBAA, or `NONE`.
        color: Cell<u32>,
        set: u32,
        // Explorer has made the window's button: soon after the window shows, and again after
        // Explorer restarts. What was set before that is lost.
        button_created: u32,
    }

    impl Badge {
        pub fn new(window: &Window) -> Self {
            let hwnd = match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
                Ok(RawWindowHandle::Win32(handle)) => HWND(handle.hwnd.get() as *mut _),
                _ => return Self(None),
            };
            let state = Box::into_raw(Box::new(State {
                color: Cell::new(NONE),
                set: set_message(),
                // SAFETY: takes a static string.
                button_created: unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) },
            }));
            // SAFETY: called on the window's thread; `state` lives until WM_NCDESTROY.
            if !unsafe { SetWindowSubclass(hwnd, Some(on_message), SUBCLASS, state as usize) }
                .as_bool()
            {
                tracing::warn!("couldn't watch the window for its taskbar button");
                // SAFETY: nothing else got it.
                drop(unsafe { Box::from_raw(state) });
                return Self(None);
            }
            Self(Some(hwnd))
        }

        // Posted, since talking to Explorer runs other messages, which mustn't reach GPUI in the
        // middle of an update.
        pub fn set(&self, color: Option<Hsla>) {
            let Some(hwnd) = self.0 else {
                return;
            };
            let color = color.map_or(NONE, |color| u32::from(Rgba::from(color)) | 0xff);
            // SAFETY: fails for a window that's gone.
            let posted = unsafe {
                PostMessageW(Some(hwnd), set_message(), WPARAM(color as usize), LPARAM(0))
            };
            if let Err(err) = posted {
                tracing::debug!("couldn't change the taskbar badge: {err}");
            }
        }
    }

    fn set_message() -> u32 {
        // SAFETY: takes a static string.
        unsafe { RegisterWindowMessageW(w!("KuneSetTaskbarBadge")) }
    }

    unsafe extern "system" fn on_message(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        state: usize,
    ) -> LRESULT {
        let state = state as *mut State;
        if message == WM_NCDESTROY {
            // SAFETY: the window's last message, so nothing uses the state after it.
            unsafe {
                _ = RemoveWindowSubclass(hwnd, Some(on_message), SUBCLASS);
                drop(Box::from_raw(state));
                return DefSubclassProc(hwnd, message, wparam, lparam);
            }
        }
        // SAFETY: made in `Badge::new` and freed above. Not held over `show`, which can run
        // other messages.
        let color = unsafe {
            let state = &*state;
            if message == state.set {
                state.color.set(wparam.0 as u32);
                Some(state.color.get())
            } else if message == state.button_created {
                Some(state.color.get()).filter(|color| *color != NONE)
            } else {
                None
            }
        };
        if let Some(color) = color
            && let Err(err) = show(hwnd, color)
        {
            tracing::debug!("couldn't change the taskbar badge: {err}");
        }
        // SAFETY: passes on what came in.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    fn show(hwnd: HWND, color: u32) -> Result<()> {
        // SAFETY: GPUI has set up COM on this thread. The icon's pixels outlive `CreateIcon`,
        // and Explorer copies the icon.
        unsafe {
            let taskbar: ITaskbarList3 =
                CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            taskbar.HrInit()?;
            if color == NONE {
                return taskbar.SetOverlayIcon(hwnd, HICON::default(), PCWSTR::null());
            }
            let size = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(hwnd)).max(16);
            let pixels = dot(size as usize, color);
            // One bit per pixel, unused where the pixels have alpha; never more than `pixels`.
            let mask = vec![0u8; pixels.len()];
            let icon = CreateIcon(None, size, size, 1, 32, mask.as_ptr(), pixels.as_ptr())?;
            let set = taskbar.SetOverlayIcon(hwnd, icon, w!("Unread threads"));
            _ = DestroyIcon(icon);
            set
        }
    }

    // BGRA, not premultiplied.
    fn dot(size: usize, color: u32) -> Vec<u8> {
        let [r, g, b, _] = color.to_be_bytes();
        let center = size as f32 / 2.;
        let radius = size as f32 * 5. / 16.;
        (0..size * size)
            .flat_map(|ix| {
                let x = (ix % size) as f32 + 0.5 - center;
                let y = (ix / size) as f32 + 0.5 - center;
                let coverage = (radius + 0.5 - x.hypot(y)).clamp(0., 1.);
                [b, g, r, (coverage * 255.).round() as u8]
            })
            .collect()
    }
}

#[cfg(not(windows))]
mod imp {
    use gpui::{Hsla, Window};

    pub struct Badge;

    impl Badge {
        pub fn new(_: &Window) -> Self {
            Self
        }

        pub fn set(&self, _: Option<Hsla>) {}
    }
}
