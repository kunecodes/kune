use std::{
    sync::{Mutex, MutexGuard, TryLockError},
    thread,
    time::{Duration, Instant},
};

use objc2_app_kit::{NSEvent, NSEventModifierFlags};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventType, CGMouseButton,
};

use super::{
    ax::Element,
    front,
    list::Handle,
    tree::{is_chromium, is_web},
};
use crate::{
    Error,
    keys::{Chord, Key},
};

/// How long the person must have left the keyboard and mouse alone.
const PAUSE: Duration = Duration::from_millis(700);
const PAUSE_LIMIT: Duration = Duration::from_secs(20);
/// When to start telling them what the agent waits for, as most pauses come sooner.
const PATIENCE: Duration = Duration::from_millis(1500);
const MAIN_LIMIT: Duration = Duration::from_millis(400);
const POLL: Duration = Duration::from_millis(20);
/// How long text gets to show in the field.
const SHOW_LIMIT: Duration = Duration::from_millis(700);
const HOLD: Duration = Duration::from_millis(15);
/// Between characters, or slow apps would mix them up.
const STROKE: Duration = Duration::from_millis(3);
/// Between shortcuts, as each can open something that takes the focus.
const BETWEEN: Duration = Duration::from_millis(60);
/// How many characters go in between looks at whether to stop.
const RUN: usize = 8;
const COMMAND: CGEventFlags = CGEventFlags::MaskCommand;
const RETURN: u16 = 36;
const TAB: u16 = 48;

/// Who else is using the keyboard.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Busy {
    Person,
    Agent,
}

/// An app has one main window, which is what gets the keys, so agents take turns.
static KEYBOARD: Mutex<()> = Mutex::new(());

/// Keys for an app. They're sent to it alone, so the person can go on in another. Only shortcuts
/// need it in front, as apps turn off their menus in the background. Dropping it gives that back.
pub(super) struct Keyboard {
    window: Handle,
    /// The app that was in front, once it had to make room.
    before: Option<i32>,
    _turn: MutexGuard<'static, ()>,
}

pub(super) struct Waiting<'a> {
    pub going: &'a dyn Fn() -> Result<(), Error>,
    /// Called if the person or another agent keeps it for a while.
    pub tell: &'a dyn Fn(Option<Busy>),
}

impl Waiting<'_> {
    fn until<T>(&self, mut free: impl FnMut() -> Result<T, Busy>) -> Result<T, Error> {
        let start = Instant::now();
        let mut told = None;
        let result = loop {
            if let Err(error) = (self.going)() {
                break Err(error);
            }
            let busy = match free() {
                Ok(got) => break Ok(got),
                Err(busy) => busy,
            };
            if start.elapsed() >= PAUSE_LIMIT {
                break Err(Error::PersonTyping);
            }
            if start.elapsed() >= PATIENCE && told != Some(busy) {
                told = Some(busy);
                (self.tell)(told);
            }
            thread::sleep(POLL);
        };
        if told.is_some() {
            (self.tell)(None);
        }
        result
    }
}

impl Keyboard {
    pub fn take(window: &Handle, waiting: &Waiting) -> Result<Self, Error> {
        let turn = waiting.until(|| match KEYBOARD.try_lock() {
            Ok(turn) => Ok(turn),
            Err(TryLockError::Poisoned(turn)) => Ok(turn.into_inner()),
            Err(TryLockError::WouldBlock) => Err(Busy::Agent),
        })?;
        // They may be typing in the same app.
        waiting.until(
            || match front::app() == Some(window.pid) && !person_paused() {
                true => Err(Busy::Person),
                false => Ok(()),
            },
        )?;
        let keyboard = Self {
            window: window.clone(),
            before: None,
            _turn: turn,
        };
        keyboard.aim()?;
        Ok(keyboard)
    }

    pub fn is_for(&self, window: &Handle) -> bool {
        self.window.id == window.id
    }

    /// Makes it the app's main window. That raises it, though not to the front.
    fn aim(&self) -> Result<(), Error> {
        let window = &self.window.element;
        // A Chrome that was never in front has a main window, but drops keys until it's set.
        let hears = Element::app(self.window.pid)
            .get("AXFocusedUIElement")
            .is_ok();
        if window.flag("AXMain") && hears {
            return Ok(());
        }
        let start = Instant::now();
        loop {
            let _ = window.set_flag("AXMain", true);
            if window.flag("AXMain") {
                return Ok(());
            }
            if start.elapsed() >= MAIN_LIMIT {
                return Err(Error::NotFocused);
            }
            thread::sleep(POLL);
        }
    }

    fn aimed(&self) -> Result<(), Error> {
        match self.window.element.flag("AXMain") {
            true => Ok(()),
            false => Err(Error::FocusLost),
        }
    }

    fn go_front(&mut self, waiting: &Waiting) -> Result<(), Error> {
        let pid = self.window.pid;
        let now = front::app();
        if now == Some(pid) {
            return Ok(());
        }
        waiting.until(|| match person_paused() {
            true => Ok(()),
            false => Err(Busy::Person),
        })?;
        self.before = front::app();
        if !front::bring(pid) {
            return Err(Error::NotFocused);
        }
        self.aim()
    }

    /// `read` gives the text of where it goes, to see that it's there in the end.
    pub fn write(
        &self,
        text: &str,
        read: &dyn Fn() -> Option<String>,
        going: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let text = text.replace("\r\n", "\n");
        let in_page = self.in_chromium_page();
        let chars: Vec<char> = text.chars().collect();
        for run in chars.chunks(RUN) {
            going()?;
            self.aimed()?;
            for &char in run {
                match char {
                    '\n' | '\r' => self.stroke(RETURN, CGEventFlags::empty(), &[])?,
                    '\t' => self.stroke(TAB, CGEventFlags::empty(), &[])?,
                    char => {
                        let mut units = [0; 2];
                        let units = &*char.encode_utf16(&mut units);
                        for part in units.chunks(if in_page { 1 } else { 2 }) {
                            self.stroke(0, CGEventFlags::empty(), part)?;
                        }
                    }
                }
            }
        }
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

    /// `in_text` tells whether a text has the focus.
    pub fn press(
        &mut self,
        chords: &[Chord],
        in_text: &dyn Fn() -> bool,
        waiting: &Waiting,
    ) -> Result<(), Error> {
        for chord in chords {
            (waiting.going)()?;
            let (key, flags) = shortcut(*chord);
            // On a Mac they only scroll, but these go to the ends of the line.
            let (key, mut flags) = match key {
                Key::Home if at_most_shift(flags) && in_text() => (Key::Left, flags | COMMAND),
                Key::End if at_most_shift(flags) && in_text() => (Key::Right, flags | COMMAND),
                key => (key, flags),
            };
            let (code, shifted) = code(key, flags.contains(COMMAND))
                .ok_or_else(|| Error::UnknownKey(format!("{key:?}")))?;
            if shifted {
                flags |= CGEventFlags::MaskShift;
            }
            if flags.contains(COMMAND) && !moves_caret(key) {
                self.go_front(waiting)?;
            }
            self.aimed()?;
            self.stroke(code, flags, &[])?;
            thread::sleep(BETWEEN);
        }
        Ok(())
    }

    /// Whether the keys go to a page in an app built on Chromium. Once that has been in front, it
    /// loses emoji in the background: it takes a key with two UTF-16 units for an input method's.
    /// It puts halves together.
    fn in_chromium_page(&self) -> bool {
        if !is_chromium(&self.window) {
            return false;
        }
        // Electron doesn't tell what has the focus, but is all page.
        (Element::app(self.window.pid).get("AXFocusedUIElement").ok())
            .and_then(|focused| focused.element())
            .is_none_or(|focused| is_web(&focused))
    }

    /// `units` are the UTF-16 of what it types, if that isn't up to the key.
    fn stroke(&self, code: u16, flags: CGEventFlags, units: &[u16]) -> Result<(), Error> {
        for down in [true, false] {
            let event = key_event(code, down, flags)
                .ok_or_else(|| Error::Os("the key couldn't be made".into()))?;
            if !units.is_empty() {
                unsafe {
                    CGEvent::keyboard_set_unicode_string(
                        Some(&event),
                        units.len() as u64,
                        units.as_ptr(),
                    );
                }
            }
            CGEvent::post_to_pid(self.window.pid, Some(&event));
            thread::sleep(if units.is_empty() { HOLD } else { STROKE });
        }
        Ok(())
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // Not if the person has moved on to something else themselves.
        if let Some(before) = self.before
            && Element::app(self.window.pid).flag("AXFrontmost")
        {
            front::bring(before);
        }
    }
}

fn plain(text: &str) -> String {
    text.split_whitespace().collect()
}

/// From a source of its own, or the keys the person holds would count too.
fn key_event(code: u16, down: bool, flags: CGEventFlags) -> Option<CFRetained<CGEvent>> {
    let source = CGEventSource::new(CGEventSourceStateID::Private);
    let event = CGEvent::new_keyboard_event(source.as_deref(), code, down)?;
    // Arrows and the like come with some that say so.
    let own = CGEvent::flags(Some(&event))
        & (CGEventFlags::MaskNumericPad | CGEventFlags::MaskSecondaryFn);
    CGEvent::set_flags(Some(&event), own | flags);
    Some(event)
}

fn person_paused() -> bool {
    let state = CGEventSourceStateID::HIDSystemState;
    // A held key would mix with the agent's, and a drag would end up elsewhere.
    let modifiers = CGEventFlags::MaskCommand
        | CGEventFlags::MaskControl
        | CGEventFlags::MaskAlternate
        | CGEventFlags::MaskShift;
    let held = CGEventSource::flags_state(state).intersects(modifiers)
        || [CGMouseButton::Left, CGMouseButton::Right]
            .into_iter()
            .any(|button| CGEventSource::button_state(state, button));
    let any = CGEventType(u32::MAX);
    let since = CGEventSource::seconds_since_last_event_type(state, any);
    !held && since >= PAUSE.as_secs_f64()
}

fn at_most_shift(flags: CGEventFlags) -> bool {
    (flags - CGEventFlags::MaskShift).is_empty()
}

/// With ⌘ too, these aren't for a menu, and work in the background.
fn moves_caret(key: Key) -> bool {
    matches!(
        key,
        Key::Up | Key::Down | Key::Left | Key::Right | Key::Backspace | Key::Delete
    )
}

/// What a shortcut is on a Mac. Agents write them like on other systems, where ctrl is what ⌘ is
/// here, but for moving by words and to the ends.
fn shortcut(chord: Chord) -> (Key, CGEventFlags) {
    let (command, option) = (COMMAND, CGEventFlags::MaskAlternate);
    let (key, flags) = match (chord.ctrl, chord.key) {
        (true, Key::Home) => (Key::Up, command),
        (true, Key::End) => (Key::Down, command),
        (true, key @ (Key::Left | Key::Right | Key::Up | Key::Down)) => (key, option),
        (true, key @ (Key::Backspace | Key::Delete)) => (key, option),
        (true, key @ Key::Tab) => (key, CGEventFlags::MaskControl),
        (true, key) => (key, command),
        (false, key) => (key, CGEventFlags::empty()),
    };
    let held = [
        (chord.cmd, command),
        (chord.alt, option),
        (chord.shift, CGEventFlags::MaskShift),
    ];
    (
        key,
        (held.into_iter()).fold(flags, |all, (on, flag)| if on { all | flag } else { all }),
    )
}

/// The key, and whether it takes shift on the person's layout.
fn code(key: Key, command: bool) -> Option<(u16, bool)> {
    const FUNCTION: [u16; 20] = [
        122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
    ];
    let code = match key {
        Key::Char(char) => return key_of(char, command),
        Key::Function(number) => *FUNCTION.get(usize::from(number) - 1)?,
        Key::Enter => RETURN,
        Key::Tab => TAB,
        Key::Escape => 53,
        Key::Space => 49,
        Key::Backspace => 51,
        Key::Delete => 117,
        Key::Insert => 114,
        Key::Home => 115,
        Key::End => 119,
        Key::PageUp => 116,
        Key::PageDown => 121,
        Key::Up => 126,
        Key::Down => 125,
        Key::Left => 123,
        Key::Right => 124,
    };
    Some((code, false))
}

/// The key that types a character, and whether with shift. Shortcuts go by what it types with ⌘,
/// which is a Latin letter on every layout. AppKit asks the main thread, which has to take events.
fn key_of(char: char, command: bool) -> Option<(u16, bool)> {
    const TYPING: u16 = 50;
    let tries: &[(NSEventModifierFlags, bool)] = match command {
        true => &[(NSEventModifierFlags::Command, false)],
        false => &[],
    };
    let plain = [
        (NSEventModifierFlags::empty(), false),
        (NSEventModifierFlags::Shift, true),
    ];
    let wanted = char.to_string();
    (tries.iter().copied().chain(plain)).find_map(|(held, shifted)| {
        let code = (0..=TYPING).find(|&code| {
            let event = key_event(code, true, CGEventFlags::empty());
            event
                .and_then(|event| NSEvent::eventWithCGEvent(&event))
                .and_then(|event| event.charactersByApplyingModifiers(held))
                .is_some_and(|typed| typed.to_string() == wanted)
        })?;
        Some((code, shifted))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Keys;

    #[test]
    fn shortcuts_are_those_of_a_mac() {
        let read = |text| shortcut(Keys::parse(text).unwrap().0[0]);
        let command = COMMAND;
        assert_eq!(read("ctrl+s"), (Key::Char('s'), command));
        assert_eq!(read("cmd+s"), (Key::Char('s'), command));
        assert_eq!(
            read("ctrl+shift+z"),
            (Key::Char('z'), command | CGEventFlags::MaskShift)
        );
        assert_eq!(read("ctrl+end"), (Key::Down, command));
        assert_eq!(read("ctrl+left"), (Key::Left, CGEventFlags::MaskAlternate));
        assert_eq!(read("cmd+left"), (Key::Left, command));
        assert_eq!(read("down"), (Key::Down, CGEventFlags::empty()));
    }
}
