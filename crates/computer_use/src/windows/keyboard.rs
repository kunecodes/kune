use std::{
    cell::Cell,
    path::PathBuf,
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::{
            SystemInformation::GetTickCount,
            Threading::{AttachThreadInput, GetCurrentThreadId},
        },
        UI::{
            Controls::EM_REPLACESEL,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::{
                GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
                MSG, PM_NOREMOVE, PeekMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
                SetForegroundWindow,
            },
        },
    },
    core::HSTRING,
};

use super::list;
use crate::{
    Error,
    keys::{Chord, Key},
};

/// How long the person must have left the keyboard and mouse alone.
const PAUSE: Duration = Duration::from_millis(700);
const PAUSE_LIMIT: Duration = Duration::from_secs(20);
/// When to start telling them what the agent waits for, as most pauses come sooner.
const PATIENCE: Duration = Duration::from_millis(1500);
const FRONT_LIMIT: Duration = Duration::from_millis(600);
const POLL: Duration = Duration::from_millis(20);
/// No keyboard has it and apps ignore it, so it can show that an app has read all keys before it.
const MARKER: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
/// How long an app gets to read keys: what it hasn't when the focus moves on is lost.
const READ_LIMIT: Duration = Duration::from_secs(5);
/// After this, an app counts as one that doesn't show that it read the marker.
const FIRST_LIMIT: Duration = Duration::from_millis(500);
/// How long those get for each key, and in the end.
const KEY_GUESS: Duration = Duration::from_millis(15);
const READ_GUESS: Duration = Duration::from_millis(250);
/// How long text gets to show in the field.
const SHOW_LIMIT: Duration = Duration::from_millis(500);
/// How much goes into an editor between looks at whether to stop.
const RUN: usize = 48;
const HOLD: Duration = Duration::from_millis(40);
/// Between shortcuts, as each can open something that takes the focus.
const BETWEEN: Duration = Duration::from_millis(60);

/// Who else is using the keyboard.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    Person,
    Agent,
}

/// There's one keyboard focus for all agents.
static KEYBOARD: Mutex<()> = Mutex::new(());
/// When the last input was, if it was an agent's: those count for the system too.
static OURS: AtomicU32 = AtomicU32::new(0);

/// The keyboard, taken from the person for a moment. Dropping it gives the focus back.
pub(super) struct Keyboard {
    before: HWND,
    app: PathBuf,
    /// Whether the app shows that it read a marker, once that's known.
    marks: Cell<Option<bool>>,
    _turn: MutexGuard<'static, ()>,
}

/// Whether an agent is typing.
pub(super) fn in_use() -> bool {
    matches!(KEYBOARD.try_lock(), Err(TryLockError::WouldBlock))
}

impl Keyboard {
    /// Waits for the person to pause. `waiting` is called if that takes a while.
    pub fn take(
        window: HWND,
        going: &dyn Fn() -> Result<(), Error>,
        waiting: &dyn Fn(Busy),
    ) -> Result<Self, Error> {
        let app = list::app(window).ok_or(Error::NotFocused)?;
        let start = Instant::now();
        let mut told = None;
        let turn = loop {
            going()?;
            let turn = match KEYBOARD.try_lock() {
                Ok(turn) => Some(turn),
                Err(TryLockError::Poisoned(turn)) => Some(turn.into_inner()),
                Err(TryLockError::WouldBlock) => None,
            };
            let busy = match turn {
                Some(turn) if person_paused() => break turn,
                Some(turn) => {
                    drop(turn);
                    Busy::Person
                }
                None => Busy::Agent,
            };
            if start.elapsed() >= PAUSE_LIMIT {
                return Err(Error::PersonTyping);
            }
            if start.elapsed() >= PATIENCE && told != Some(busy) {
                told = Some(busy);
                waiting(busy);
            }
            thread::sleep(POLL);
        };
        let keyboard = Self {
            before: unsafe { GetForegroundWindow() },
            app,
            marks: Cell::new(None),
            _turn: turn,
        };
        keyboard.bring(window)?;
        Ok(keyboard)
    }

    /// To the front, for another window of the same app too.
    pub fn bring(&self, window: HWND) -> Result<(), Error> {
        if unsafe { GetForegroundWindow() } == window {
            return Ok(());
        }
        to_front(window);
        let start = Instant::now();
        while start.elapsed() < FRONT_LIMIT {
            if unsafe { GetForegroundWindow() } == window {
                return Ok(());
            }
            thread::sleep(POLL);
        }
        Err(Error::NotFocused)
    }

    pub fn is_for(&self, window: HWND) -> bool {
        list::app(window).is_some_and(|app| app == self.app)
    }

    /// Whether keys still go to the app: what's typed must never land in another one, Kune's own
    /// windows least of all.
    fn focused(&self) -> Result<(), Error> {
        let front = unsafe { GetForegroundWindow() };
        match !front.is_invalid() && !list::is_off_limits(front) && self.is_for(front) {
            true => Ok(()),
            false => Err(Error::FocusLost),
        }
    }

    /// `read` gives the text of what has the focus, to see that it's there in the end.
    pub fn write(
        &self,
        text: &str,
        read: &dyn Fn() -> Option<String>,
        going: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let text = text.replace("\r\n", "\n");
        let chars: Vec<char> = text.chars().collect();
        let mut rest = chars.as_slice();
        while !rest.is_empty() {
            going()?;
            self.focused()?;
            let editor = notepad_editor();
            let (now, later) =
                rest.split_at(rest.len().min(if editor.is_some() { RUN } else { 1 }));
            match editor {
                Some(editor) => insert(editor, now)?,
                None => self.send_and_wait(typed(now[0]))?,
            }
            rest = later;
        }
        self.finish();
        let text = plain(&text);
        let start = Instant::now();
        while let Some(shown) = read().map(|shown| plain(&shown)) {
            // Enter may have sent it, which leaves the field empty.
            if shown.is_empty() || shown.contains(&text) {
                break;
            }
            if start.elapsed() >= SHOW_LIMIT {
                return Err(Error::Differs);
            }
            thread::sleep(POLL);
        }
        Ok(())
    }

    pub fn press(
        &self,
        chords: &[Chord],
        going: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        for chord in chords {
            going()?;
            self.focused()?;
            self.press_one(*chord)?;
            thread::sleep(BETWEEN);
        }
        self.finish();
        Ok(())
    }

    /// Holds the keys for a moment: apps that handle them late look at what's down late too, and
    /// would type an s for ctrl+s.
    fn press_one(&self, chord: Chord) -> Result<(), Error> {
        let (key, shifted) =
            virtual_key(chord.key).ok_or_else(|| Error::UnknownKey(format!("{:?}", chord.key)))?;
        let keys: Vec<VIRTUAL_KEY> = [
            (chord.ctrl, VK_CONTROL),
            (chord.alt, VK_MENU),
            (chord.shift || shifted, VK_SHIFT),
            (true, key),
        ]
        .into_iter()
        .filter_map(|(held, key)| held.then_some(key))
        .collect();
        let read = self.send_and_wait(keys.iter().map(|&key| input(key, false)).collect());
        thread::sleep(HOLD);
        let up: Vec<INPUT> = keys.iter().rev().map(|&key| input(key, true)).collect();
        send(&up)?;
        read
    }

    /// Returns once the app has read them.
    fn send_and_wait(&self, mut inputs: Vec<INPUT>) -> Result<(), Error> {
        if self.marks.get() == Some(false) {
            send(&inputs)?;
            thread::sleep(KEY_GUESS);
            return Ok(());
        }
        // Threads that share their input see a key change when the one it's for reads it.
        let _shared = SharedInput::with(focused_thread());
        let toggled = || unsafe { GetKeyState(MARKER.0.into()) } & 1;
        let before = toggled();
        inputs.extend(stroke(MARKER));
        send(&inputs)?;
        let limit = match self.marks.get() {
            Some(_) => READ_LIMIT,
            None => FIRST_LIMIT,
        };
        let start = Instant::now();
        while toggled() == before {
            if start.elapsed() >= limit {
                return match self.marks.replace(Some(false)) {
                    Some(_) => Err(Error::NotResponding),
                    None => Ok(()),
                };
            }
            thread::sleep(Duration::from_millis(1));
        }
        self.marks.set(Some(true));
        Ok(())
    }

    fn finish(&self) {
        if self.marks.get() == Some(false) {
            thread::sleep(READ_GUESS);
        }
    }
}

fn plain(text: &str) -> String {
    text.split_whitespace().collect()
}

/// The control with the focus, which can be on another thread than its window.
fn focused_control() -> HWND {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GetGUIThreadInfo(0, &mut info);
        match info.hwndFocus.is_invalid() {
            true => GetForegroundWindow(),
            false => info.hwndFocus,
        }
    }
}

fn focused_thread() -> u32 {
    unsafe { GetWindowThreadProcessId(focused_control(), None) }
}

/// Notepad's editor reads keys at once but only later looks up what they type, so it would type the
/// last one sent over and over, and it drops characters that come soon after a key.
fn notepad_editor() -> Option<HWND> {
    let control = focused_control();
    (list::class(control) == "RichEditD2DPT").then_some(control)
}

/// At the caret, like typing it, and it can be undone.
fn insert(editor: HWND, text: &[char]) -> Result<(), Error> {
    let text: String = text.iter().collect();
    let text = HSTRING::from(text.replace('\n', "\r"));
    let sent = unsafe {
        SendMessageTimeoutW(
            editor,
            EM_REPLACESEL,
            WPARAM(1),
            LPARAM(text.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            READ_LIMIT.as_millis() as u32,
            None,
        )
    };
    match sent.0 {
        0 => Err(Error::NotResponding),
        _ => Ok(()),
    }
}

fn typed(char: char) -> Vec<INPUT> {
    match char {
        '\n' | '\r' => stroke(VK_RETURN),
        '\t' => stroke(VK_TAB),
        char => (char.encode_utf16(&mut [0; 2]).iter())
            .flat_map(|&unit| [unit_input(unit, false), unit_input(unit, true)])
            .collect(),
    }
}

struct SharedInput {
    ours: u32,
    theirs: u32,
}

impl SharedInput {
    fn with(theirs: u32) -> Option<Self> {
        unsafe {
            let ours = GetCurrentThreadId();
            // A thread has no input to share before it asks for messages.
            let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
            AttachThreadInput(ours, theirs, true)
                .as_bool()
                .then_some(Self { ours, theirs })
        }
    }
}

impl Drop for SharedInput {
    fn drop(&mut self) {
        let _ = unsafe { AttachThreadInput(self.ours, self.theirs, false) };
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // Not if the person has moved on to something else themselves.
        let ours = self.focused().is_ok();
        if ours && !self.before.is_invalid() && unsafe { GetForegroundWindow() } != self.before {
            to_front(self.before);
        }
        // Input counts a moment after it's sent.
        thread::sleep(POLL);
        if ours {
            OURS.store(last_input(), Ordering::Relaxed);
        }
    }
}

/// Windows only lets the process with the latest input change the front window, and an empty
/// mouse move counts.
pub(super) fn to_front(window: HWND) {
    let _ = send(&[INPUT {
        r#type: INPUT_MOUSE,
        ..Default::default()
    }]);
    let _ = unsafe { SetForegroundWindow(window) };
}

pub(super) fn last_input() -> u32 {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetLastInputInfo(&mut info) };
    info.dwTime
}

fn person_paused() -> bool {
    // A held key would become part of the agent's shortcuts, and a drag would end up elsewhere.
    let held = [
        VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON, VK_MBUTTON,
    ]
    .into_iter()
    .any(|key| unsafe { GetAsyncKeyState(key.0.into()) } < 0);
    let last = last_input();
    let since = unsafe { GetTickCount() }.wrapping_sub(last);
    !held && (last == OURS.load(Ordering::Relaxed) || since >= PAUSE.as_millis() as u32)
}

/// The key, and whether it takes shift on the layout the app uses.
fn virtual_key(key: Key) -> Option<(VIRTUAL_KEY, bool)> {
    let key = match key {
        Key::Char(char @ ('a'..='z' | '0'..='9')) => VIRTUAL_KEY(char.to_ascii_uppercase() as u16),
        Key::Char(char) => {
            let unit = u16::try_from(char as u32).ok()?;
            let found = unsafe {
                let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
                VkKeyScanExW(unit, GetKeyboardLayout(thread))
            };
            let [code, state] = found.to_le_bytes();
            // Those that take AltGr would press ctrl and alt.
            return (found != -1 && state & !1 == 0)
                .then_some((VIRTUAL_KEY(code.into()), state & 1 != 0));
        }
        Key::Function(number) => VIRTUAL_KEY(VK_F1.0 + u16::from(number) - 1),
        Key::Enter => VK_RETURN,
        Key::Tab => VK_TAB,
        Key::Escape => VK_ESCAPE,
        Key::Space => VK_SPACE,
        Key::Backspace => VK_BACK,
        Key::Delete => VK_DELETE,
        Key::Insert => VK_INSERT,
        Key::Home => VK_HOME,
        Key::End => VK_END,
        Key::PageUp => VK_PRIOR,
        Key::PageDown => VK_NEXT,
        Key::Up => VK_UP,
        Key::Down => VK_DOWN,
        Key::Left => VK_LEFT,
        Key::Right => VK_RIGHT,
    };
    Some((key, false))
}

fn stroke(key: VIRTUAL_KEY) -> Vec<INPUT> {
    vec![input(key, false), input(key, true)]
}

fn input(key: VIRTUAL_KEY, up: bool) -> INPUT {
    // Without this, arrows and the like are those of the number pad.
    let extended = matches!(
        key,
        VK_DELETE
            | VK_INSERT
            | VK_HOME
            | VK_END
            | VK_PRIOR
            | VK_NEXT
            | VK_UP
            | VK_DOWN
            | VK_LEFT
            | VK_RIGHT
    );
    let mut flags = KEYBD_EVENT_FLAGS::default();
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = unsafe { MapVirtualKeyW(key.0.into(), MAPVK_VK_TO_VSC) } as u16;
    keyboard_input(key, scan, flags, up)
}

fn unit_input(unit: u16, up: bool) -> INPUT {
    keyboard_input(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE, up)
}

fn keyboard_input(key: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: scan,
                dwFlags: if up { flags | KEYEVENTF_KEYUP } else { flags },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> Result<(), Error> {
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    match sent as usize == inputs.len() {
        true => Ok(()),
        false => Err(Error::Denied),
    }
}
