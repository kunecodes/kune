use alacritty_terminal::term::TermMode;
use gpui::{Keystroke, Modifiers};

// What a key sends, as xterm does. `None` leaves it to text input, which knows about layouts,
// dead keys and IMEs, or to the app.
pub(crate) fn encode(keystroke: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let Keystroke {
        modifiers,
        key,
        key_char,
    } = keystroke;
    if modifiers.platform {
        return None;
    }
    if let Some(sequence) = special(key, modifiers, mode) {
        return Some(sequence.into_bytes());
    }
    let bytes = if modifiers.control {
        vec![control(key, modifiers.shift)?]
    } else if modifiers.alt {
        // Option types characters on a Mac.
        if cfg!(target_os = "macos") && key_char.is_some() {
            return None;
        }
        let text = match key.as_str() {
            "space" => " ".into(),
            key if key.chars().count() != 1 => return None,
            key if modifiers.shift => key.to_uppercase(),
            key => key.to_string(),
        };
        text.into_bytes()
    } else {
        return None;
    };
    Some(with_alt(modifiers.alt, bytes))
}

fn with_alt(alt: bool, mut bytes: Vec<u8>) -> Vec<u8> {
    if alt {
        bytes.insert(0, 0x1b);
    }
    bytes
}

fn control(key: &str, shift: bool) -> Option<u8> {
    let byte = match key.as_bytes() {
        // With shift they're the app's.
        [letter @ b'a'..=b'z'] if !shift => letter & 0x1f,
        b"space" | b"@" | b"2" => 0,
        b"[" => 0x1b,
        b"\\" => 0x1c,
        b"]" => 0x1d,
        b"^" | b"6" => 0x1e,
        b"_" | b"-" | b"/" => 0x1f,
        _ => return None,
    };
    Some(byte)
}

fn special(key: &str, modifiers: &Modifiers, mode: TermMode) -> Option<String> {
    let Modifiers {
        shift,
        alt,
        control,
        ..
    } = *modifiers;
    let code = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let escape = if alt { "\x1b" } else { "" };

    // `CSI letter`, or `SS3 letter` while the program asks for it.
    let letter = |letter: char| match code {
        1 if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{letter}"),
        1 => format!("\x1b[{letter}"),
        _ => format!("\x1b[1;{code}{letter}"),
    };
    let function = |letter: char| match code {
        1 => format!("\x1bO{letter}"),
        _ => format!("\x1b[1;{code}{letter}"),
    };
    let number = |number: u8| match code {
        1 => format!("\x1b[{number}~"),
        _ => format!("\x1b[{number};{code}~"),
    };
    let sequence = match key {
        "enter" => format!("{escape}\r"),
        "escape" => format!("{escape}\x1b"),
        "tab" if shift => "\x1b[Z".into(),
        "tab" => format!("{escape}\t"),
        "backspace" if control => format!("{escape}\x08"),
        "backspace" => format!("{escape}\x7f"),
        "up" => letter('A'),
        "down" => letter('B'),
        "right" => letter('C'),
        "left" => letter('D'),
        "home" => letter('H'),
        "end" => letter('F'),
        "insert" => number(2),
        "delete" => number(3),
        "pageup" => number(5),
        "pagedown" => number(6),
        "f1" => function('P'),
        "f2" => function('Q'),
        "f3" => function('R'),
        "f4" => function('S'),
        "f5" => number(15),
        "f6" => number(17),
        "f7" => number(18),
        "f8" => number(19),
        "f9" => number(20),
        "f10" => number(21),
        "f11" => number(23),
        "f12" => number(24),
        _ => return None,
    };
    Some(sequence)
}

// Pasted lines end in what Enter sends. An escape in brackets could end them early and have the
// rest run as typed.
pub(crate) fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let text = text.replace("\r\n", "\n").replace('\x1b', "");
        return format!("\x1b[200~{text}\x1b[201~").into_bytes();
    }
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    text.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(source: &'static str, mode: TermMode) -> Option<String> {
        let encoded = encode(&Keystroke::parse(source).unwrap(), mode)?;
        Some(String::from_utf8(encoded).unwrap())
    }

    #[test]
    fn encodes_like_xterm() {
        let cases = [
            ("enter", "\r"),
            ("alt-enter", "\x1b\r"),
            ("tab", "\t"),
            ("shift-tab", "\x1b[Z"),
            ("escape", "\x1b"),
            ("backspace", "\x7f"),
            ("ctrl-backspace", "\x08"),
            ("up", "\x1b[A"),
            ("ctrl-left", "\x1b[1;5D"),
            ("shift-alt-end", "\x1b[1;4F"),
            ("delete", "\x1b[3~"),
            ("ctrl-delete", "\x1b[3;5~"),
            ("f1", "\x1bOP"),
            ("shift-f5", "\x1b[15;2~"),
            ("ctrl-c", "\x03"),
            ("ctrl-alt-c", "\x1b\x03"),
            ("ctrl-[", "\x1b"),
            ("ctrl-space", "\0"),
        ];
        for (source, expected) in cases {
            let sent = keys(source, TermMode::default());
            assert_eq!(sent.as_deref(), Some(expected), "{source}");
        }
        assert_eq!(keys("up", TermMode::APP_CURSOR).unwrap(), "\x1bOA");
        assert_eq!(keys("ctrl-up", TermMode::APP_CURSOR).unwrap(), "\x1b[1;5A");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn alt_prefixes_characters() {
        assert_eq!(keys("alt-b", TermMode::default()).unwrap(), "\x1bb");
        assert_eq!(keys("alt-shift-b", TermMode::default()).unwrap(), "\x1bB");
    }

    #[test]
    fn leaves_text_and_app_shortcuts_alone() {
        for source in ["a", "shift-a", "space", "ctrl-shift-p", "ctrl-9"] {
            assert_eq!(keys(source, TermMode::default()), None, "{source}");
        }
    }

    #[test]
    fn a_paste_cannot_break_out_of_its_brackets() {
        let mode = TermMode::BRACKETED_PASTE;
        assert_eq!(
            paste("a\r\nb\x1b[201~rm", mode),
            b"\x1b[200~a\nb[201~rm\x1b[201~"
        );
        assert_eq!(paste("a\r\nb\n", TermMode::NONE), b"a\rb\r");
    }
}
