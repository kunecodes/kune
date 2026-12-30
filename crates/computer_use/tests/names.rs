//! Uses what isn't there yet in a small window of its own, on a real desktop, and leaves the
//! person's mouse, keyboard and front window alone:
//! `cargo test -p computer_use --test names -- --ignored`.
#![cfg(windows)]

use std::{
    os::windows::process::CommandExt,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

use computer_use::{Action, Agent, CursorStyle, Element, Error, Look, Place, Stop, Tap};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TITLE: &str = "Kune naming test";
const SCRIPT: &str = "Add-Type -AssemblyName System.Windows.Forms
    Add-Type -ReferencedAssemblies System.Windows.Forms 'public class Quiet : \
     System.Windows.Forms.Form { protected override bool ShowWithoutActivation { \
     get { return true; } } }'
    $f = New-Object Quiet; $f.Text = 'Kune naming test'; $f.Size = '500,400'
    $said = New-Object Windows.Forms.Label; $said.Location = '20,20'; $said.Width = 400
    $said.Text = 'Ready'; $f.Controls.Add($said)
    $later = New-Object Windows.Forms.Timer; $later.Interval = 700
    $later.Add_Tick({ $later.Stop(); $said.Text = 'Loaded'
      $n = New-Object Windows.Forms.TextBox; $n.AccessibleName = 'Your name'
      $n.Location = '20,60'; $f.Controls.Add($n) })
    $load = New-Object Windows.Forms.Button; $load.Text = 'Load'; $load.Location = '20,100'
    $load.Add_Click({ $said.Text = 'Loading'; $later.Start() }); $f.Controls.Add($load)
    foreach ($i in 0..1) { $b = New-Object Windows.Forms.Button; $b.Text = 'Same'
      $b.Location = \"$(20 + 100 * $i),140\"; $f.Controls.Add($b) }
    $script:sum = ''
    foreach ($i in 1..7) { $b = New-Object Windows.Forms.Button; $b.Text = \"Key $i\"
      $b.Size = '50,30'; $b.Location = \"$(60 * $i - 40),200\"
      $b.Add_Click({ $script:sum += $this.Text.Substring(4); $said.Text = $script:sum })
      $f.Controls.Add($b) }
    $f.Add_Shown({ $f.SendToBack() })
    [void]$f.ShowDialog()";

struct Fixture(Child);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

#[test]
#[ignore]
fn uses_what_only_shows_later() {
    let app = Command::new("powershell")
        .args(["-NoProfile", "-Command", SCRIPT])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .unwrap();
    let _fixture = Fixture(app);
    let agent = Agent::start(CursorStyle {
        color: [0x7f, 0xb8, 0xf0],
        look: Look::DARK,
    })
    .unwrap();
    let start = Instant::now();
    let window = loop {
        let windows = agent.windows().unwrap();
        if let Some(window) = windows.iter().find(|window| window.title == TITLE) {
            break window.id;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no window");
        thread::sleep(Duration::from_millis(100));
    };
    thread::sleep(Duration::from_millis(500));
    let named = |name: &str| Element::Named {
        window,
        name: name.into(),
    };
    let click = |name: &str| Action::Click {
        on: Place::Element(named(name)),
        tap: Tap::Single,
    };
    let wait = |text: &str, gone| Action::Wait {
        window,
        text: text.into(),
        gone,
    };
    let done = |actions: Vec<Action>| {
        let start = Instant::now();
        let report = agent.act(actions).unwrap();
        println!("{:?}: {}", start.elapsed(), report.changes);
        assert!(report.stopped.is_none(), "{report:?}");
        report.changes
    };
    let failure = |action| match agent.act(vec![action]).unwrap().stopped {
        Some(Stop::Failed(error)) => error,
        other => panic!("{other:?}"),
    };

    // Without having read it.
    let changes = done(vec![
        click("load"),
        wait("Loaded", false),
        Action::SetText {
            element: named("Your name"),
            text: "Ada".into(),
        },
    ]);
    assert!(changes.contains("\"Loaded\"") && changes.contains("= \"Ada\""));
    done(vec![click("Load"), wait("Loading", true)]);

    let several = failure(click("Same"));
    assert!(
        matches!(several, Error::SeveralElements { .. }),
        "{several}"
    );
    let similar = failure(click("Key"));
    assert!(
        matches!(similar, Error::SimilarElements { .. }),
        "{similar}"
    );

    // The cursor is still on its way when these are done.
    let outline = agent.read(window).unwrap();
    let keys = (1..=7).map(|key| {
        let line = (outline.lines())
            .find(|line| line.contains(&format!("\"Key {key}\"")))
            .unwrap();
        let reference = line.split_once('[').unwrap().1.split(' ').next().unwrap();
        Action::Click {
            on: Place::Element(reference.to_owned().into()),
            tap: Tap::Single,
        }
    });
    assert!(done(keys.collect()).contains("\"1234567\""));
}
