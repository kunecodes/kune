use std::{path::PathBuf, sync::LazyLock};

use gpui::{AnyElement, App, ParentElement, SharedString, Styled, div};
use settings::{Settings, SyncedSettings, TerminalCursor, TerminalShell};
use ui::{Select, SelectOption};

use crate::categories::{
    CONTROL_WIDTH, Item, choose_file, display_path, font_size_row, setting_row, switch_row,
};

const FONT_SIZES: [f32; 10] = [10., 11., 12., 13., 14., 15., 16., 18., 20., 24.];

pub(crate) fn items() -> Vec<Item> {
    vec![
        Item::new(
            "Shell",
            &[
                "terminal",
                "powershell",
                "pwsh",
                "cmd",
                "command prompt",
                "bash",
                "zsh",
                "fish",
                "git bash",
                "wsl",
                "linux",
                "program",
                "path",
            ],
            shell_row,
        )
        .section("General"),
        Item::new(
            "Terminal font size",
            &["text", "size", "zoom", "bigger", "smaller", "px"],
            size_row,
        )
        .section("General"),
        Item::new(
            "Cursor shape",
            &["terminal", "caret", "block", "bar", "beam", "underline"],
            cursor_row,
        )
        .section("General"),
        Item::new(
            "Blinking cursor",
            &["terminal", "caret", "blink", "flash", "steady"],
            blink_row,
        )
        .section("General"),
    ]
}

#[derive(Clone, PartialEq)]
enum Choice {
    Shell(TerminalShell),
    Other,
}

// A device setting: the host on this device runs it.
fn shell_row(cx: &App) -> AnyElement {
    let current = cx.device_settings().terminal_shell.clone();
    let mut options = vec![SelectOption::new(
        Choice::Shell(TerminalShell::Automatic),
        "Automatic",
    )];
    options.extend(
        (SHELLS.iter())
            .map(|(name, shell)| SelectOption::new(Choice::Shell(shell.clone()), name.clone())),
    );
    let known = current == TerminalShell::Automatic || SHELLS.iter().any(|(_, s)| *s == current);
    if !known {
        options.push(SelectOption::new(
            Choice::Shell(current.clone()),
            name(&current),
        ));
    }
    options.push(SelectOption::new(Choice::Other, "Choose a program…"));

    let description: SharedString = match &current {
        TerminalShell::Automatic => automatic(),
        TerminalShell::Program { path } if path.symlink_metadata().is_err() => {
            format!("{} wasn't found", display_path(path)).into()
        }
        TerminalShell::Program { path } => display_path(path),
        TerminalShell::Wsl { .. } => "Linux on this device".into(),
    };
    setting_row(
        "Shell",
        format!("For new terminals. {description}"),
        current != TerminalShell::default(),
        |cx| set_shell(TerminalShell::default(), cx),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-terminal-shell", options)
                .value(Some(Choice::Shell(current)))
                .full_width(true)
                .on_change(|choice: &Choice, _, cx| match choice {
                    Choice::Shell(shell) => set_shell(shell.clone(), cx),
                    Choice::Other => choose_file(cx, |path, cx| {
                        set_shell(TerminalShell::Program { path }, cx)
                    }),
                }),
        ),
    )
}

fn set_shell(shell: TerminalShell, cx: &mut App) {
    cx.update_device_settings(|settings| settings.terminal_shell = shell);
    cx.refresh_windows();
}

fn name(shell: &TerminalShell) -> SharedString {
    match shell {
        TerminalShell::Automatic => "Automatic".into(),
        TerminalShell::Program { path } => {
            let name = path.file_name().unwrap_or(path.as_os_str());
            name.to_string_lossy().into_owned().into()
        }
        TerminalShell::Wsl { distribution } => format!("{distribution} (WSL)").into(),
    }
}

fn size_row(cx: &App) -> AnyElement {
    font_size_row(
        "Terminal font size",
        "The size of text in terminals",
        &FONT_SIZES,
        |settings| settings.terminal_font_size,
        |settings, size| settings.terminal_font_size = size,
        cx,
    )
}

fn cursor_row(cx: &App) -> AnyElement {
    let options = vec![
        SelectOption::new(TerminalCursor::Block, "Block"),
        SelectOption::new(TerminalCursor::Bar, "Bar"),
        SelectOption::new(TerminalCursor::Underline, "Underline"),
    ];
    let current = cx.settings().terminal_cursor;
    let default = SyncedSettings::default().terminal_cursor;
    setting_row(
        "Cursor shape",
        "Programs like vim can switch to their own",
        current != default,
        move |cx| cx.update_settings(|settings| settings.terminal_cursor = default),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-terminal-cursor", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|cursor: &TerminalCursor, _, cx| {
                    let cursor = *cursor;
                    cx.update_settings(|settings| settings.terminal_cursor = cursor);
                }),
        ),
    )
}

fn blink_row(cx: &App) -> AnyElement {
    switch_row(
        "Blinking cursor",
        "It stays on while you type",
        |settings| settings.terminal_cursor_blink,
        |settings, on| settings.terminal_cursor_blink = on,
        cx,
    )
}

// Looked up once: a row is drawn again on every frame it animates.
static SHELLS: LazyLock<Vec<(SharedString, TerminalShell)>> = LazyLock::new(shells);

fn program(name: &'static str, path: PathBuf) -> (SharedString, TerminalShell) {
    (name.into(), TerminalShell::Program { path })
}

// Follows what the host picks (`usual_shell` in `crates/host/src/terminals.rs`).
#[cfg(windows)]
fn automatic() -> SharedString {
    let powershell = |name: &str| name.contains("PowerShell");
    match SHELLS.iter().find(|(name, _)| powershell(name)) {
        Some((name, _)) => format!("Automatic is {name} here").into(),
        None => "Automatic is the Command Prompt here".into(),
    }
}

#[cfg(not(windows))]
fn automatic() -> SharedString {
    "Automatic is your login shell".into()
}

#[cfg(windows)]
fn shells() -> Vec<(SharedString, TerminalShell)> {
    let on_path = [
        ("PowerShell", "pwsh"),
        ("Windows PowerShell", "powershell"),
        ("Command Prompt", "cmd"),
        ("Nushell", "nu"),
    ];
    let mut shells: Vec<_> = (on_path.into_iter())
        .filter_map(|(name, command)| Some(program(name, which::which(command).ok()?)))
        .collect();
    shells.extend(git_bash().map(|path| program("Git Bash", path)));
    shells.extend(distributions().into_iter().map(|distribution| {
        let shell = TerminalShell::Wsl { distribution };
        (name(&shell), shell)
    }));
    shells
}

#[cfg(windows)]
fn git_bash() -> Option<PathBuf> {
    // `Git\cmd\git.exe`, which is what's on `PATH`.
    let beside = which::which("git")
        .ok()
        .and_then(|git| Some(git.parent()?.parent()?.to_owned()));
    let installed = [("ProgramFiles", "Git"), ("LocalAppData", r"Programs\Git")]
        .into_iter()
        .filter_map(|(folder, git)| Some(PathBuf::from(std::env::var_os(folder)?).join(git)));
    (beside.into_iter().chain(installed))
        .map(|git| git.join(r"bin\bash.exe"))
        .find(|bash| bash.is_file())
}

// From the registry, as asking `wsl` takes a while and can start it.
#[cfg(windows)]
fn distributions() -> Vec<String> {
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    let Ok(key) = windows_registry::CURRENT_USER.open(KEY) else {
        return Vec::new();
    };
    let Ok(ids) = key.keys() else {
        return Vec::new();
    };
    let mut names: Vec<String> = ids
        .filter_map(|id| key.open(id).ok()?.get_string("DistributionName").ok())
        // Docker's own, with nothing in them for the user.
        .filter(|name| !name.starts_with("docker-desktop"))
        .collect();
    names.sort();
    names
}

#[cfg(not(windows))]
fn shells() -> Vec<(SharedString, TerminalShell)> {
    // Not only from `PATH`, which an app opened from the Finder has little of. Homebrew's come
    // first: macOS has an old bash of its own.
    let folders = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];
    ["zsh", "bash", "fish", "nu", "pwsh"]
        .into_iter()
        .filter_map(|name| {
            let mut paths = folders
                .iter()
                .map(|folder| PathBuf::from(folder).join(name));
            Some(program(name, paths.find(|path| path.is_file())?))
        })
        .collect()
}
