//! Opens Windows' Character Map and Calculator, on a real desktop, and leaves the person's mouse, keyboard and
//! front window alone: `cargo test -p computer_use --test open -- --ignored`.
#![cfg(windows)]

use std::{thread, time::Duration};

use computer_use::{Agent, CursorStyle, Error, How, Look, Open, Window};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{
        GetForegroundWindow, PostMessageW, SW_SHOWMINNOACTIVE, ShowWindowAsync, WM_CLOSE,
    },
};

const APP: &str = "Character Map";

struct Closed(HWND);

impl Drop for Closed {
    fn drop(&mut self) {
        let _ = unsafe { PostMessageW(Some(self.0), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

fn minimize(window: HWND) {
    let _ = unsafe { ShowWindowAsync(window, SW_SHOWMINNOACTIVE) };
    thread::sleep(Duration::from_millis(500));
}

#[test]
#[ignore]
fn opens_an_app_behind_the_others() {
    let agent = Agent::start(CursorStyle {
        color: [0x7f, 0xb8, 0xf0],
        look: Look::DARK,
    })
    .unwrap();
    let is_it = |window: &Window| window.app.eq_ignore_ascii_case("charmap");
    let open = agent.windows().unwrap();
    assert!(!open.iter().any(is_it), "close Character Map first");
    let by_name = || agent.open(Open::App(APP.into())).unwrap();

    let started = by_name();
    let id = started.windows[0].id;
    let window = HWND(id as usize as *mut _);
    let _closed = Closed(window);
    assert_eq!((started.app.as_str(), started.how), (APP, How::Started));
    assert!(started.windows.iter().all(is_it));
    // Some apps push themselves to the front, but not for long.
    let in_front = || unsafe { GetForegroundWindow() } == window;
    assert!(!in_front());
    assert_eq!(by_name().how, How::AlreadyOpen);

    minimize(window);
    assert!(matches!(agent.read(id), Err(Error::Minimized)));
    assert_eq!(by_name().how, How::Restored);
    assert!(!in_front());
    minimize(window);
    let restored = agent.open(Open::Window(id)).unwrap();
    assert_eq!(restored.how, How::Restored);
    assert!(is_it(&restored.windows[0]) && !restored.windows[0].minimized);
    assert!(!in_front());
    agent.read(id).unwrap();

    let refused = |name: &str| agent.open(Open::App(name.into())).unwrap_err();
    assert!(matches!(refused("Command Prompt"), Error::Terminal(_)));
    assert!(matches!(refused("Zyxwvut 4711"), Error::NoApp(_)));

    // From the Store, whose windows take the front before they show.
    let is_it = |window: &Window| window.app == "CalculatorApp";
    let open = agent.windows().unwrap();
    assert!(!open.iter().any(is_it), "close Calculator first");
    for _ in 0..3 {
        let started = agent.open(Open::App("Calculator".into())).unwrap();
        let window = HWND(started.windows[0].id as usize as *mut _);
        let closed = Closed(window);
        assert_eq!(started.how, How::Started);
        assert!(is_it(&started.windows[0]), "{started:?}");
        assert_ne!(unsafe { GetForegroundWindow() }, window);
        drop(closed);
        thread::sleep(Duration::from_secs(1));
    }
}
