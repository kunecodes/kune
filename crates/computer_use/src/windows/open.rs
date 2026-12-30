use std::{
    thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, SW_SHOWNOACTIVATE, ShowWindowAsync},
};

use super::{Worker, apps, apps::App, hwnd, keyboard, list, order};
use crate::{Error, How, Open, Opened, Window};

const POLL: Duration = Duration::from_millis(30);
/// Agents' own tools give up after about a minute.
const OPEN_LIMIT: Duration = Duration::from_secs(25);
/// How long an app's windows must have stayed the same: many show a splash first.
const CALM: Duration = Duration::from_millis(900);
/// With a title bar, which splashes don't have.
const SHORT_CALM: Duration = Duration::from_millis(350);
/// When a new window counts as the app's though nothing tells that it is.
const GUESS_AFTER: Duration = Duration::from_millis(2500);
const RESTORE_LIMIT: Duration = Duration::from_secs(3);
const RESTORE_CALM: Duration = Duration::from_millis(400);
/// How long a Store app may keep the front before it shows.
const HIDDEN_LIMIT: Duration = Duration::from_secs(3);
/// How soon after a press of the person's a window in front is their doing.
const THEIR_DOING: Duration = Duration::from_millis(400);

impl Worker {
    pub fn open(&mut self, what: Open) -> Result<Opened, Error> {
        self.cursor.show();
        self.forget_closed();
        let open = list::windows()?;
        let by_window = matches!(what, Open::Window(_));
        let (app, windows) = match what {
            Open::Window(id) => {
                let window = open.into_iter().find(|window| window.id == id);
                let window = window.ok_or(Error::NoWindow(id))?;
                (window.app.clone(), vec![window])
            }
            Open::App(name) => match apps::find(&name) {
                Ok(app) => {
                    app.allowed()?;
                    let (own, other): (Vec<_>, Vec<_>) = open
                        .into_iter()
                        .partition(|window| app.owns(hwnd(window.id)));
                    if own.is_empty() {
                        return self.start(app, other);
                    }
                    (app.name, own)
                }
                Err(error) => {
                    // Not everything that runs is installed.
                    let named = |window: &Window| window.app.eq_ignore_ascii_case(name.trim());
                    let own: Vec<_> = open.into_iter().filter(named).collect();
                    let app = own.first().ok_or(error)?.app.clone();
                    (app, own)
                }
            },
        };
        let how = match windows.iter().all(|window| window.minimized) {
            true => {
                self.restore(hwnd(windows[0].id))?;
                How::Restored
            }
            false => How::AlreadyOpen,
        };
        let ids: Vec<u32> = windows.iter().map(|window| window.id).collect();
        let windows = described(&ids)?;
        // A minimized Store app can't be told by its window.
        let app = match windows.first() {
            Some(window) if by_window => window.app.clone(),
            _ => app,
        };
        Ok(Opened {
            app,
            how,
            windows,
            outline: None,
        })
    }

    fn restore(&self, window: HWND) -> Result<(), Error> {
        let mut front = Front::now();
        let _ = unsafe { ShowWindowAsync(window, SW_SHOWNOACTIVATE) };
        let start = Instant::now();
        while unsafe { IsIconic(window) }.as_bool() {
            self.going()?;
            if start.elapsed() >= RESTORE_LIMIT {
                return Err(Error::NotResponding);
            }
            thread::sleep(POLL);
        }
        let start = Instant::now();
        order::to_back(window);
        while start.elapsed() < RESTORE_CALM {
            self.going()?;
            front.keep_from(&[window], &|hwnd| list::belongs_to(hwnd, window));
            thread::sleep(POLL);
        }
        Ok(())
    }

    /// `others` are the windows open so far.
    fn start(&self, app: App, others: Vec<Window>) -> Result<Opened, Error> {
        let mut front = Front::now();
        let mut launch = Some(app.launch()?);
        let start = Instant::now();
        let mut raised: Vec<u32> = Vec::new();
        let mut unknown: Option<Instant> = None;
        let mut found: Vec<u32> = Vec::new();
        let mut since = Instant::now();
        loop {
            self.going()?;
            if let Some(answer) = launch.as_ref().and_then(|launch| launch.try_recv().ok()) {
                answer?;
                launch = None;
            }
            // One that was running already may only bring up a window it had.
            let at_front = unsafe { GetForegroundWindow() }.0 as usize as u32;
            if at_front != front.window.0 as usize as u32
                && others.iter().any(|window| window.id == at_front)
                && !raised.contains(&at_front)
                && !front.is_theirs()
                && app.may_own(hwnd(at_front))
            {
                raised.push(at_front);
            }
            let is_new = |window: &Window| {
                let before = others.iter().find(|other| other.id == window.id);
                before.is_none_or(|before| before.minimized && !window.minimized)
            };
            let new: Vec<u32> = (list::windows()?.iter())
                .filter(|window| is_new(window))
                .map(|window| window.id)
                .collect();
            let mut now: Vec<u32> = (new.iter().copied())
                .filter(|&window| app.may_own(hwnd(window)))
                .chain(raised.iter().copied())
                .collect();
            if now.is_empty() && !new.is_empty() {
                let seen = *unknown.get_or_insert_with(Instant::now);
                if seen.elapsed() >= GUESS_AFTER {
                    now = new;
                }
            }
            for window in now.iter().filter(|window| !found.contains(window)) {
                if front.window != hwnd(*window) {
                    order::to_back(hwnd(*window));
                }
            }
            if now != found {
                found = now;
                since = Instant::now();
            }
            let windows: Vec<HWND> = found.iter().map(|&window| hwnd(window)).collect();
            front.keep_from(&windows, &|hwnd| {
                let of_found = |window: &HWND| list::belongs_to(hwnd, *window);
                windows.iter().any(of_found) || app.may_own(hwnd)
            });
            let late = start.elapsed() >= OPEN_LIMIT;
            // A Store app's window is there a moment before the app is in it.
            let whole = |&window: &HWND| list::has_title_bar(window) && list::app(window).is_some();
            let calm = match windows.iter().all(whole) {
                true => SHORT_CALM,
                false => CALM,
            };
            if !found.is_empty() && (since.elapsed() >= calm || late) {
                return Ok(Opened {
                    app: app.name,
                    how: How::Started,
                    windows: described(&found)?,
                    outline: None,
                });
            }
            if late {
                return Err(Error::NoWindowYet(app.name));
            }
            thread::sleep(POLL);
        }
    }
}

fn described(ids: &[u32]) -> Result<Vec<Window>, Error> {
    let mut windows = list::windows()?;
    windows.retain(|window| ids.contains(&window.id));
    Ok(windows)
}

/// The window the person is using, which stays in front while another one opens.
struct Front {
    window: HWND,
    /// What was in front at the last look, which can be something that pushed itself there.
    last: HWND,
    pressed: Option<Instant>,
    /// Since when a window that doesn't show yet has the front.
    hidden: Option<Instant>,
}

impl Front {
    fn now() -> Self {
        order::has_pressed();
        let window = unsafe { GetForegroundWindow() };
        Self {
            window,
            last: window,
            pressed: None,
            hidden: None,
        }
    }

    fn is_theirs(&self) -> bool {
        (self.pressed).is_some_and(|pressed| pressed.elapsed() < THEIR_DOING)
    }

    /// `opens` tells whether a window belongs to what's opening; `opened` are its windows so far.
    fn keep_from(&mut self, opened: &[HWND], opens: &dyn Fn(HWND) -> bool) {
        let presses = order::has_pressed();
        if presses {
            self.pressed = Some(Instant::now());
        }
        let front = unsafe { GetForegroundWindow() };
        if front.is_invalid() {
            return;
        }
        // Windows gives up on starting a Store app that loses the front before it shows.
        if front != self.window && list::is_cloaked(front) {
            if self.hidden.get_or_insert_with(Instant::now).elapsed() < HIDDEN_LIMIT {
                return;
            }
        } else {
            self.hidden = None;
        }
        if front != self.window {
            // Pressing something later isn't what brought it there, unless they click in it.
            let clicks = presses && list::belongs_to(order::pointed_at(), front);
            if clicks || front != self.last && self.is_theirs() {
                self.window = front;
            } else if opens(front) && !self.window.is_invalid() {
                keyboard::to_front(self.window);
            }
        }
        self.last = front;
        for &window in opened {
            if window != self.window && order::is_above(window, self.window) {
                order::to_back(window);
            }
        }
    }
}
