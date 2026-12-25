use std::{
    mem,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::HWND,
        UI::{
            Input::{
                GetRawInputData, HRAWINPUT,
                KeyboardAndMouse::{VIRTUAL_KEY, VK_ESCAPE},
                RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE,
                RIM_TYPEKEYBOARD, RegisterRawInputDevices,
            },
            WindowsAndMessaging::{
                CreateWindowExW, HWND_MESSAGE, MSG, RI_KEY_BREAK, WINDOW_EX_STYLE, WINDOW_STYLE,
                WM_INPUT,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::keyboard;

const TWICE: Duration = Duration::from_millis(400);
const GENERIC_DESKTOP: u16 = 1;
const KEYBOARD: u16 = 6;

/// Hears the person press escape twice, whichever app they're in. The app gets the keys too.
/// Raw input and not a hook, which every key on the computer would have to wait for.
pub(super) struct Escapes {
    window: Option<HWND>,
    listening: bool,
    taps: Taps,
}

impl Escapes {
    /// On the thread that gets its messages.
    pub fn new(class: PCWSTR) -> Self {
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        };
        Self {
            window: window
                .inspect_err(|error| tracing::warn!(%error, "can't listen for escape"))
                .ok(),
            listening: false,
            taps: Taps::default(),
        }
    }

    pub fn listen(&mut self, on: bool) {
        let Some(window) = self.window.filter(|_| on != self.listening) else {
            return;
        };
        self.listening = on;
        self.taps = Taps::default();
        let (flags, target) = match on {
            true => (RIDEV_INPUTSINK, window),
            false => (RIDEV_REMOVE, HWND::default()),
        };
        let device = RAWINPUTDEVICE {
            usUsagePage: GENERIC_DESKTOP,
            usUsage: KEYBOARD,
            dwFlags: flags,
            hwndTarget: target,
        };
        let size = size_of::<RAWINPUTDEVICE>() as u32;
        if let Err(error) = unsafe { RegisterRawInputDevices(&[device], size) } {
            tracing::warn!(%error, on, "couldn't change whether escape is listened for");
        }
    }

    /// Whether the message is the second press.
    pub fn twice(&mut self, message: &MSG) -> bool {
        if message.message != WM_INPUT || !self.listening {
            return false;
        }
        let Some((key, down)) = pressed(HRAWINPUT(message.lParam.0 as *mut _)) else {
            return false;
        };
        self.taps.key(key == VK_ESCAPE, down, Instant::now())
    }
}

/// The key, and whether it went down. Not those an agent typed.
fn pressed(input: HRAWINPUT) -> Option<(VIRTUAL_KEY, bool)> {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let read = unsafe {
        GetRawInputData(
            input,
            RID_INPUT,
            Some((&raw mut raw).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX || raw.header.dwType != RIM_TYPEKEYBOARD.0 {
        return None;
    }
    // Keys sent by programs have no device. The person's may come from one too, when they've
    // remapped a key to escape.
    if raw.header.hDevice.is_invalid() && keyboard::in_use() {
        return None;
    }
    let key = unsafe { raw.data.keyboard };
    let down = u32::from(key.Flags) & RI_KEY_BREAK == 0;
    Some((VIRTUAL_KEY(key.VKey), down))
}

#[derive(Default)]
struct Taps {
    held: bool,
    first: Option<Instant>,
}

impl Taps {
    fn key(&mut self, escape: bool, down: bool, now: Instant) -> bool {
        if !escape {
            if down {
                self.first = None;
            }
            return false;
        }
        // A held key goes down over and over.
        if !mem::replace(&mut self.held, down) && down {
            let twice = (self.first.take()).is_some_and(|first| now - first <= TWICE);
            self.first = (!twice).then_some(now);
            return twice;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_two_quick_presses_count() {
        let start = Instant::now();
        let heard = |keys: &[(bool, bool, u64)]| {
            let mut taps = Taps::default();
            let twice = (keys.iter()).filter(|(escape, down, at)| {
                taps.key(*escape, *down, start + Duration::from_millis(*at))
            });
            twice.count()
        };
        let (esc, other) = (true, false);
        let (down, up) = (true, false);
        assert_eq!(heard(&[(esc, down, 0), (esc, up, 60), (esc, down, 200)]), 1);
        assert_eq!(
            heard(&[(esc, down, 0), (esc, down, 100), (esc, down, 130)]),
            0,
            "held"
        );
        assert_eq!(
            heard(&[(esc, down, 0), (esc, up, 60), (esc, down, 900)]),
            0,
            "slow"
        );
        assert_eq!(
            heard(&[
                (esc, down, 0),
                (esc, up, 50),
                (other, down, 80),
                (other, up, 100),
                (esc, down, 200),
            ]),
            0,
            "another key between them"
        );
        assert_eq!(
            heard(&[
                (esc, down, 0),
                (esc, up, 50),
                (esc, down, 100),
                (esc, up, 150),
                (esc, down, 200),
            ]),
            1,
            "a third is a new first"
        );
    }
}
