use crate::Error;

/// Shortcuts to press one after the other, like `ctrl+k ctrl+c` or `down down enter`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys(pub(crate) Vec<Chord>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Only on a Mac.
    pub cmd: bool,
    pub key: Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Char(char),
    /// F1 and on.
    Function(u8),
    Enter,
    Tab,
    Escape,
    Space,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
}

const MAC: bool = cfg!(target_os = "macos");

impl Keys {
    pub fn parse(text: &str) -> Result<Self, Error> {
        let chords = (text.split_whitespace().map(chord)).collect::<Result<Vec<_>, _>>()?;
        match chords.is_empty() {
            true => Err(Error::UnknownKey(text.into())),
            false => Ok(Self(chords)),
        }
    }
}

fn chord(text: &str) -> Result<Chord, Error> {
    let unknown = || Error::UnknownKey(text.into());
    // The plus of `ctrl++` is a key itself.
    let (modifiers, key) = match text.strip_suffix("++") {
        Some(modifiers) => (modifiers, "+"),
        None if text == "+" => ("", text),
        None => text.rsplit_once('+').unwrap_or(("", text)),
    };
    let mut chord = Chord {
        ctrl: false,
        alt: false,
        shift: false,
        cmd: false,
        key: Key::Enter,
    };
    for modifier in modifiers.split('+').filter(|part| !part.is_empty()) {
        match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => chord.ctrl = true,
            "alt" => chord.alt = true,
            "shift" => chord.shift = true,
            "cmd" | "command" | "meta" | "super" if MAC => chord.cmd = true,
            "option" | "opt" if MAC => chord.alt = true,
            "win" | "windows" | "super" | "meta" | "cmd" => {
                return Err(Error::SystemKeys(text.into()));
            }
            _ => return Err(unknown()),
        }
    }
    chord.key = key_named(key).ok_or_else(|| match key.to_ascii_lowercase().as_str() {
        "win" | "windows" | "super" | "meta" | "cmd" => Error::SystemKeys(text.into()),
        _ => unknown(),
    })?;
    match chord.reaches_out() {
        true => Err(Error::SystemKeys(text.into())),
        false => Ok(chord),
    }
}

impl Chord {
    /// These go to the system or to launchers, so an agent let into one app could get to others.
    fn reaches_out(self) -> bool {
        match self.key {
            Key::Tab => self.alt || self.cmd,
            Key::Space => self.alt || self.cmd || MAC && self.ctrl,
            Key::Escape => self.alt || self.ctrl || self.cmd,
            Key::Delete => self.ctrl && self.alt,
            _ => false,
        }
    }
}

fn key_named(name: &str) -> Option<Key> {
    let mut chars = name.chars();
    if let (Some(only), None) = (chars.next(), chars.next()) {
        return Some(Key::Char(only.to_lowercase().next().unwrap_or(only)));
    }
    let name = name.to_ascii_lowercase();
    if let Some(number) = name.strip_prefix('f').and_then(|rest| rest.parse().ok()) {
        return (1..=24).contains(&number).then_some(Key::Function(number));
    }
    Some(match name.as_str() {
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "esc" | "escape" => Key::Escape,
        "space" => Key::Space,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "insert" | "ins" => Key::Insert,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "plus" => Key::Char('+'),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressed(ctrl: bool, alt: bool, shift: bool, key: Key) -> Chord {
        Chord {
            ctrl,
            alt,
            shift,
            cmd: false,
            key,
        }
    }

    #[test]
    fn shortcuts_are_read() {
        let keys = |text| Keys::parse(text).unwrap().0;
        assert_eq!(
            keys("Ctrl+Shift+S"),
            [pressed(true, false, true, Key::Char('s'))]
        );
        assert_eq!(
            keys("ctrl+k down F5"),
            [
                pressed(true, false, false, Key::Char('k')),
                pressed(false, false, false, Key::Down),
                pressed(false, false, false, Key::Function(5)),
            ]
        );
        for plus in ["ctrl++", "ctrl+plus"] {
            assert_eq!(keys(plus), [pressed(true, false, false, Key::Char('+'))]);
        }
        assert_eq!(keys("+"), [pressed(false, false, false, Key::Char('+'))]);
        assert_eq!(
            keys("alt+f4"),
            [pressed(false, true, false, Key::Function(4))]
        );
        for bad in ["", "ctrl+", "ctrl+nope", "hyper+a", "f25"] {
            assert!(
                matches!(Keys::parse(bad), Err(Error::UnknownKey(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_mac_has_a_key_of_its_own() {
        let read = Keys::parse("cmd+s");
        assert_eq!(read.is_ok(), MAC);
        assert!(read.is_err() || read.unwrap().0[0].cmd);
        assert_eq!(Keys::parse("option+left").is_ok(), MAC);
    }

    #[test]
    fn keys_that_leave_the_app_are_refused() {
        for keys in [
            "win",
            "win+r",
            "cmd+space",
            "cmd+tab",
            "cmd+alt+esc",
            "alt+tab",
            "alt+shift+tab",
            "ctrl+esc",
            "ctrl+shift+escape",
            "alt+space",
            "ctrl+alt+del",
            "a win+r",
        ] {
            assert!(
                matches!(Keys::parse(keys), Err(Error::SystemKeys(_))),
                "{keys}"
            );
        }
    }
}
