mod boxes;
mod emulator;
mod grid;
mod keys;
mod links;
mod mouse;
mod palette;
mod view;

use gpui::{Action, App, KeyBinding, NoAction, actions};
use keymap::Command;

pub use view::{TerminalView, TerminalViewEvent};

actions!(terminal, [Clear, Close, Copy, Paste]);

const CONTEXT: &str = "Terminal";

// Keys the shell needs more than the app, which has some of them as shortcuts.
const SHELL_KEYS: &[&str] = &[
    "ctrl-a",
    "ctrl-b",
    "ctrl-c",
    "ctrl-d",
    "ctrl-e",
    "ctrl-f",
    "ctrl-g",
    "ctrl-h",
    "ctrl-i",
    "ctrl-j",
    "ctrl-k",
    "ctrl-l",
    "ctrl-m",
    "ctrl-n",
    "ctrl-o",
    "ctrl-p",
    "ctrl-q",
    "ctrl-r",
    "ctrl-s",
    "ctrl-t",
    "ctrl-u",
    "ctrl-v",
    "ctrl-w",
    "ctrl-x",
    "ctrl-y",
    "ctrl-z",
    "ctrl-[",
    "ctrl-]",
    "ctrl-\\",
    "tab",
    "shift-tab",
    "escape",
    "enter",
];

// Call after `keymap::init`.
pub fn init(cx: &mut App) {
    cx.bind_keys(
        SHELL_KEYS
            .iter()
            .map(|keys| KeyBinding::new(keys, NoAction {}, Some(CONTEXT))),
    );
    let mac = cfg!(target_os = "macos");
    let keys = |on_mac: &'static str, elsewhere: &'static str| if mac { on_mac } else { elsewhere };
    keymap::register(
        cx,
        [
            command("Copy", Copy)
                .description("Copies what's selected in the terminal")
                .default_keys(keys("cmd-c", "ctrl-shift-c")),
            command("Paste", Paste)
                .description("Pastes into the terminal")
                .default_keys(keys("cmd-v", "ctrl-shift-v")),
            command("Clear", Clear)
                .description("Clears the terminal and its scrollback")
                .default_keys(keys("cmd-k", "ctrl-shift-k")),
            command("Close", Close)
                .description("Closes the terminal's tab, as its shell takes the usual shortcut")
                .default_keys(keys("cmd-w", "ctrl-shift-w")),
        ],
    );
}

fn command(label: &'static str, action: impl Action) -> Command {
    Command::new(label, action)
        .context(CONTEXT)
        .group("Terminal")
        .in_palette(false)
}
