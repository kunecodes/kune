//! Types in a small window of its own and in Notepad, on a real desktop, and takes the keyboard to do so:
//! `cargo test -p computer_use --test keyboard -- --ignored`.
#![cfg(windows)]

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

use computer_use::{Action, Agent, CursorStyle, Error, Keys, Look, Report, Stop, Target};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TITLE: &str = "Kune typing test";

struct Fixture {
    app: Child,
    file: PathBuf,
}

impl Fixture {
    /// Keeps what's in its field in a file.
    fn open(control: &str) -> Self {
        let name = format!("kune-typing-{control}-{}.txt", std::process::id());
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, "").unwrap();
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $e = New-Object Text.UTF8Encoding $false; \
             $f = New-Object Windows.Forms.Form; $f.Text = '{TITLE}'; \
             $t = New-Object Windows.Forms.{control}; $t.Multiline = $true; $t.Dock = 'Fill'; \
             $t.AccessibleName = 'Notes'; $t.AcceptsTab = $true; $f.Controls.Add($t); \
             $t.Add_TextChanged({{ [IO.File]::WriteAllText('{}', $t.Text, $e) }}); \
             [void]$f.ShowDialog()",
            file.display()
        );
        let app = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        Self { app, file }
    }

    fn text(&self) -> String {
        std::fs::read_to_string(&self.file)
            .unwrap()
            .replace("\r\n", "\n")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = std::fs::remove_file(&self.file);
    }
}

fn focused(agent: &Agent) -> Option<u32> {
    let windows = agent.windows().unwrap();
    windows.iter().find(|w| w.focused).map(|w| w.id)
}

fn done(report: Report) {
    assert!(report.stopped.is_none(), "{report:?}");
}

#[test]
#[ignore]
fn types_and_gives_the_focus_back() {
    for control in ["RichTextBox", "TextBox"] {
        types_in(control);
    }
}

fn types_in(control: &str) {
    let fixture = Fixture::open(control);
    let agent = Agent::start(CursorStyle {
        color: [0x7f, 0xb8, 0xf0],
        look: Look::DARK,
    })
    .unwrap();
    let start = Instant::now();
    let window = loop {
        let windows = agent.windows().unwrap();
        if let Some(window) = windows.iter().find(|w| w.title == TITLE) {
            break window.id;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no window");
        thread::sleep(Duration::from_millis(100));
    };
    let outline = agent.read(window).unwrap();
    let field = (outline.lines().find(|line| line.contains("Notes")))
        .and_then(|line| line.split_once('[')?.1.split([' ', ']']).next())
        .unwrap_or_else(|| panic!("no field in {outline}"));
    let field = || Target::Element(field.to_owned().into());
    let press = |into, keys| Action::Press {
        into,
        keys: Keys::parse(keys).unwrap(),
    };

    let before = focused(&agent);
    let text = "Kun\u{e9} types \u{1f600} \"quotes\" & {braces}\n\tand lines.\n".repeat(20);
    let typed = Action::Type {
        into: field(),
        text: text.clone(),
    };
    done(agent.act(vec![typed]).unwrap());
    assert_eq!(fixture.text(), text);
    assert_eq!(focused(&agent), before, "the focus is back");

    let first = Action::Type {
        into: Target::Window(window),
        text: "First ".into(),
    };
    done(
        agent
            .act(vec![press(Target::Window(window), "ctrl+home"), first])
            .unwrap(),
    );
    assert_eq!(fixture.text(), format!("First {text}"));
    done(
        agent
            .act(vec![press(field(), "ctrl+home ctrl+shift+end delete")])
            .unwrap(),
    );
    assert_eq!(fixture.text(), "");

    let long = Action::Type {
        into: field(),
        text: "a".repeat(5_000),
    };
    let report = thread::scope(|scope| {
        let typing = scope.spawn(|| agent.act(vec![long]).unwrap());
        while fixture.text().is_empty() {
            assert!(!typing.is_finished());
            thread::sleep(Duration::from_millis(10));
        }
        agent.stop();
        typing.join().unwrap()
    });
    assert!(matches!(
        report.stopped,
        Some(Stop::Failed(Error::Cancelled))
    ));
    assert!(fixture.text().len() < 5_000);
    agent.resume();
    assert_eq!(focused(&agent), before, "back after a stop too");
}

/// A tab of Notepad with a file of its own. The person may have others open, so nothing is done
/// unless the window's title says that this one is in front.
struct Notepad {
    agent: Agent,
    file: PathBuf,
    name: String,
}

impl Notepad {
    fn open() -> Self {
        let name = format!("kune-typing-notepad-{}", std::process::id());
        let file = std::env::temp_dir().join(format!("{name}.txt"));
        std::fs::write(&file, "").unwrap();
        // Through the shell, or Notepad would hold on to the test's output.
        let open = format!("Start-Process notepad.exe '{}'", file.display());
        Command::new("powershell")
            .args(["-NoProfile", "-Command", &open])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .unwrap();
        let agent = Agent::start(CursorStyle {
            color: [0x7f, 0xb8, 0xf0],
            look: Look::DARK,
        })
        .unwrap();
        let notepad = Self { agent, file, name };
        let start = Instant::now();
        while notepad.window().is_none() {
            assert!(start.elapsed() < Duration::from_secs(15), "no tab");
            thread::sleep(Duration::from_millis(100));
        }
        notepad
    }

    fn window(&self) -> Option<u32> {
        let windows = self.agent.windows().ok()?;
        let ours = windows.iter().find(|w| w.title.contains(&self.name))?;
        Some(ours.id)
    }

    fn act(&self, action: impl FnOnce(Target) -> Action) -> Report {
        let window = self.window().expect("its tab is in front");
        self.agent
            .act(vec![action(Target::Window(window))])
            .unwrap()
    }

    fn press(&self, keys: &str) -> Report {
        let keys = Keys::parse(keys).unwrap();
        self.act(|into| Action::Press { into, keys })
    }
}

impl Drop for Notepad {
    fn drop(&mut self) {
        // Saved first, as Notepad would ask otherwise.
        for keys in ["ctrl+s", "ctrl+w"] {
            if self.window().is_some() {
                self.press(keys);
                thread::sleep(Duration::from_millis(300));
            }
        }
        let _ = std::fs::remove_file(&self.file);
    }
}

#[test]
#[ignore]
fn types_in_notepad() {
    let notepad = Notepad::open();
    let text =
        "The snow comes down, and the caf\u{e9} is warm \u{1f600}.\nThen it's quiet.\n".repeat(5);
    let start = Instant::now();
    let typed = notepad.act(|into| Action::Type {
        into,
        text: text.clone(),
    });
    eprintln!(
        "{} characters in {:?}",
        text.chars().count(),
        start.elapsed()
    );
    done(notepad.press(&["enter"; 10].join(" ")));
    done(notepad.press("ctrl+s"));
    thread::sleep(Duration::from_millis(500));
    let saved = std::fs::read_to_string(&notepad.file).unwrap();
    assert_eq!(
        saved.replace("\r\n", "\n").replace('\r', "\n"),
        text + &"\n".repeat(10)
    );
    done(typed);
}
