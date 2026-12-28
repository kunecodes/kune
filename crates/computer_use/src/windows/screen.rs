use std::{thread, time::Duration};

use tiny_skia::Pixmap;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, POINT, SIZE, WPARAM},
        Graphics::{
            Dwm::DwmFlush,
            Gdi::{
                AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
                CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
                MONITOR_DEFAULTTONEAREST, MonitorFromPoint, SelectObject,
            },
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST,
                MSG, MsgWaitForMultipleObjects, PM_NOREMOVE, PM_REMOVE, PeekMessageW,
                PostThreadMessageW, QS_ALLINPUT, RegisterClassW, SPI_GETCLIENTAREAANIMATION,
                SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
                ShowWindow, SystemParametersInfoW, ULW_ALPHA, UpdateLayeredWindow, WM_APP,
                WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::{BOOL, PCWSTR, w},
};

use super::escape::Escapes;
use crate::{Error, motion::Point};

const CLASS: PCWSTR = w!("KuneAgentCursor");

/// What the thread that draws the cursors waits with.
pub(crate) struct Screen {
    escapes: Escapes,
}

pub(crate) struct Waker(u32);

impl Waker {
    pub fn wake(&self) {
        let _ = unsafe { PostThreadMessageW(self.0, WM_APP, WPARAM(0), LPARAM(0)) };
    }
}

impl Screen {
    /// On the thread that draws.
    pub fn open() -> (Self, Waker) {
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            // Makes the message queue, so cues can wake it from now on.
            let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                lpszClassName: CLASS,
                ..Default::default()
            });
        }
        let screen = Self {
            escapes: Escapes::new(CLASS),
        };
        (screen, Waker(unsafe { GetCurrentThreadId() }))
    }

    pub fn listen(&mut self, on: bool) {
        self.escapes.listen(on);
    }

    /// Until it's woken or the time is over: zero is for the screen's next frame. Whether the
    /// person pressed escape twice meanwhile.
    pub fn wait(&mut self, next: Option<Duration>) -> bool {
        match next {
            Some(Duration::ZERO) => {
                if unsafe { DwmFlush() }.is_err() {
                    thread::sleep(Duration::from_millis(16));
                }
            }
            wait => {
                let wait = wait.map_or(u32::MAX, |wait| wait.as_millis() as u32 + 1);
                unsafe { MsgWaitForMultipleObjects(None, false, wait, QS_ALLINPUT) };
            }
        }
        let mut twice = false;
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            twice |= self.escapes.twice(&message);
            unsafe { DispatchMessageW(&message) };
        }
        twice
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

/// How large to draw at a point, and how many pixels one of its units is.
pub(crate) fn density(at: Point) -> (f32, f32) {
    let at = pixel(at);
    let (mut x, mut y) = (96, 96);
    let _ = unsafe {
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y)
    };
    (x as f32 / 96.0, 1.0)
}

pub(super) fn pixel(at: Point) -> POINT {
    POINT {
        x: at.x.round() as i32,
        y: at.y.round() as i32,
    }
}

pub(crate) fn animations() -> bool {
    let mut on = BOOL(1);
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            Default::default(),
        )
    };
    on.as_bool()
}

/// A picture above everything that no click can hit.
pub(crate) struct Layer(HWND);

impl Layer {
    pub fn new() -> Result<Self, Error> {
        // Transparent lets clicks through, and no-activate keeps it from ever taking the focus.
        let style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        let window = unsafe {
            CreateWindowExW(
                style,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }?;
        Ok(Self(window))
    }

    pub fn raise(&self) {
        let keep = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
        let _ = unsafe { SetWindowPos(self.0, Some(HWND_TOPMOST), 0, 0, 0, 0, keep) };
    }

    pub fn hide(&self) {
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }

    /// With the pixel `tip` right and down from its corner at a point.
    pub fn show(&self, at: Point, tip: i32, mut picture: Pixmap, opacity: f32) {
        let at = pixel(at);
        let corner = POINT {
            x: at.x - tip,
            y: at.y - tip,
        };
        let (width, height) = (picture.width() as i32, picture.height() as i32);
        for pixel in picture.data_mut().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: (opacity * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            if let Ok(bitmap) =
                CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                let data = picture.data();
                std::ptr::copy_nonoverlapping(data.as_ptr(), bits.cast(), data.len());
                let previous = SelectObject(dc, bitmap.into());
                let shown = UpdateLayeredWindow(
                    self.0,
                    None,
                    Some(&corner),
                    Some(&SIZE {
                        cx: width,
                        cy: height,
                    }),
                    Some(dc),
                    Some(&POINT::default()),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                if let Err(error) = shown {
                    tracing::debug!(%error, "couldn't draw an agent's cursor");
                }
                SelectObject(dc, previous);
                let _ = DeleteObject(bitmap.into());
            }
            let _ = DeleteDC(dc);
            let _ = ShowWindow(self.0, SW_SHOWNOACTIVATE);
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}
