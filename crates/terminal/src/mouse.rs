use alacritty_terminal::term::TermMode;
use gpui::{Modifiers, MouseButton};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Press(MouseButton),
    Release(MouseButton),
    // With the button held, if any.
    Move(Option<MouseButton>),
    WheelUp,
    WheelDown,
}

// What the program in the terminal is sent for the mouse at a cell on screen, if it asked.
pub(crate) fn report(
    action: Action,
    (column, line): (usize, usize),
    modifiers: Modifiers,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let wanted = match action {
        Action::Move(Some(_)) => TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        Action::Move(None) => TermMode::MOUSE_MOTION,
        _ => TermMode::MOUSE_MODE,
    };
    if !mode.intersects(wanted) {
        return None;
    }
    let button = |button| match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::Navigate(_) => None,
    };
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let code = match action {
        Action::Press(pressed) => button(pressed)?,
        Action::Release(released) if sgr => button(released)?,
        Action::Release(_) => 3,
        Action::Move(Some(held)) => 32 + button(held)?,
        Action::Move(None) => 32 + 3,
        Action::WheelUp => 64,
        Action::WheelDown => 65,
    };
    let held = 4 * u8::from(modifiers.shift)
        + 8 * u8::from(modifiers.alt)
        + 16 * u8::from(modifiers.control);
    let code: u8 = code + held;
    if sgr {
        let end = match action {
            Action::Release(_) => 'm',
            _ => 'M',
        };
        let report = format!("\x1b[<{code};{};{}{end}", column + 1, line + 1);
        return Some(report.into_bytes());
    }
    // The old form has a byte for each.
    let position = |at: usize| u8::try_from(at + 1 + 32).ok();
    let (column, line) = (position(column)?, position(line)?);
    Some(vec![0x1b, b'[', b'M', 32 + code, column, line])
}
