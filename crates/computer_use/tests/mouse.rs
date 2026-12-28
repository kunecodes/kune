//! Clicks by position in a small window of its own, on a real desktop, which leaves the person's
//! mouse, keyboard and front window alone: `cargo test -p computer_use --test mouse -- --ignored`.
#![cfg(windows)]

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

use computer_use::{Action, Agent, CursorStyle, Direction, Error, Look, Place, Spot, Stop, Tap};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TITLE: &str = "Kune clicking test";

/// Its left half writes what it hears in a file, its right half starts a drag and drop.
struct Fixture {
    app: Child,
    file: PathBuf,
}

impl Fixture {
    fn open() -> Self {
        let file = std::env::temp_dir().join(format!("kune-clicking-{}.txt", std::process::id()));
        std::fs::write(&file, "").unwrap();
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms, System.Drawing
            function Say($t) {{ [IO.File]::AppendAllText('{0}', $t + \"`n\") }}
            Add-Type -ReferencedAssemblies System.Windows.Forms 'public class Quiet : \
             System.Windows.Forms.Form {{ protected override bool ShowWithoutActivation {{ \
             get {{ return true; }} }} }}'
            $f = New-Object Quiet; $f.Text = '{TITLE}'; $f.Size = '600,400'
            $a = New-Object Windows.Forms.Panel; $a.Size = '300,400'; $f.Controls.Add($a)
            $c = New-Object Windows.Forms.Button; $c.Text = 'Press'; $c.Location = '20,250'
            $a.Controls.Add($c); $c.Add_Click({{ Say 'pressed' }})
            $b = New-Object Windows.Forms.Panel; $b.Size = '300,400'; $b.Left = 300
            $b.BackColor = 'Orange'; $f.Controls.Add($b)
            $a.Add_MouseDown({{ Say \"down $($_.Button) $($_.X) $($_.Y)\"
              if ($_.Clicks -eq 2) {{ Say 'double'; $a.BackColor = 'Red' }} }})
            $a.Add_MouseUp({{ Say \"up $($_.X) $($_.Y)\" }})
            $a.Add_MouseWheel({{ Say \"wheel $($_.Delta)\" }})
            $b.Add_MouseDown({{ $script:held = $true }})
            $b.Add_MouseUp({{ $script:held = $false }})
            $b.Add_MouseMove({{ if ($script:held) {{ $script:held = $false
              $r = $b.DoDragDrop((New-Object Windows.Forms.DataObject 'kune-test', 'x'), 'Copy')
              Say \"dropped $r\" }} }})
            $b.Add_QueryContinueDrag({{ if ($_.Action -ne 'Continue') {{ Say \"$($_.Action)\" }} }})
            $s = New-Object Windows.Forms.Timer; $s.Interval = 50; $s.Add_Tick({{
              if (Test-Path '{0}.page') {{ $p = [IO.File]::ReadAllText('{0}.page').Split(' ')
                Remove-Item '{0}.page'; $f.Text = $p[0]
                $f.BackColor = $a.BackColor = $b.BackColor = $p[1] }} }}); $s.Start()
            $f.Add_Shown({{ $f.SendToBack() }})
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

    /// Shows another page, as when the person switches tabs.
    fn turn(&self, title: &str, color: &str) {
        let page = PathBuf::from(format!("{}.page", self.file.display()));
        let draft = page.with_extension("draft");
        std::fs::write(&draft, format!("{title} {color}")).unwrap();
        std::fs::rename(draft, &page).unwrap();
        while page.exists() {
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(150));
    }

    /// What it heard since the last time.
    fn heard(&self) -> Vec<String> {
        thread::sleep(Duration::from_millis(100));
        let text = std::fs::read_to_string(&self.file).unwrap();
        std::fs::write(&self.file, "").unwrap();
        text.lines().map(String::from).collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = std::fs::remove_file(&self.file);
    }
}

#[test]
#[ignore]
fn uses_a_window_by_position() {
    let fixture = Fixture::open();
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
    let focused = || {
        let windows = agent.windows().unwrap();
        windows.iter().any(|w| w.id == window && w.focused)
    };
    let at = |x, y| Spot { window, x, y };
    let tap = |x, y, tap| Action::Click {
        on: Place::Spot(at(x, y)),
        tap,
    };
    let failure = |action| match agent.act(vec![action]).unwrap().stopped {
        Some(Stop::Failed(error)) => error,
        other => panic!("{other:?}"),
    };

    assert!(matches!(
        failure(tap(100, 100, Tap::Single)),
        Error::NoPicture
    ));
    agent.screenshot(window).unwrap();
    // Some shells put it in front while it opens.
    let at_first = focused();
    fixture.heard();

    let report = agent.act(vec![tap(100, 100, Tap::Single)]).unwrap();
    assert!(report.stopped.is_none(), "{report:?}");
    assert!(!report.picture.unwrap().changed);
    let heard = fixture.heard();
    let place = |line: &str| -> Vec<i32> {
        line.split(' ')
            .filter_map(|part| part.parse().ok())
            .collect()
    };
    assert!(heard[0].starts_with("down Left"), "{heard:?}");
    let first = place(&heard[0]);

    agent
        .act(vec![
            tap(120, 130, Tap::Right),
            Action::Drag {
                from: at(100, 100),
                through: vec![(120, 220), (200, 250)],
            },
            Action::Scroll {
                at: Place::Spot(at(100, 100)),
                direction: Direction::Down,
            },
        ])
        .unwrap();
    let heard = fixture.heard();
    assert!(heard[0].starts_with("down Right"), "{heard:?}");
    assert_eq!(place(&heard[0]), [first[0] + 20, first[1] + 30]);
    assert_eq!(place(&heard[2]), first);
    assert_eq!(place(&heard[3]), [first[0] + 100, first[1] + 150]);
    assert!(heard[4..].iter().all(|line| line == "wheel -120") && heard.len() > 4);

    let report = agent.act(vec![tap(100, 100, Tap::Double)]).unwrap();
    assert!(report.picture.unwrap().changed, "it turned red");
    assert!(fixture.heard().contains(&"double".into()));

    agent.act(vec![tap(50, 293, Tap::Single)]).unwrap();
    assert_eq!(fixture.heard(), ["pressed"]);

    let error = failure(Action::Drag {
        from: at(400, 100),
        through: vec![(500, 200)],
    });
    assert!(matches!(error, Error::DragAndDrop), "{error}");
    assert_eq!(fixture.heard(), ["Cancel", "dropped None"]);

    assert!(matches!(
        failure(tap(5_000, 100, Tap::Single)),
        Error::Outside
    ));
    assert!(matches!(failure(tap(200, 10, Tap::Single)), Error::Frame));

    let click = || agent.act(vec![tap(100, 100, Tap::Single)]).unwrap();
    let refused = || {
        let report = click();
        assert!(matches!(
            report.stopped,
            Some(Stop::Failed(Error::OtherPage))
        ));
        assert!(report.picture.is_some(), "it can go on from this one");
        assert!(fixture.heard().is_empty());
    };
    let clicked = || {
        assert!(click().stopped.is_none());
        assert!(fixture.heard()[0].starts_with("down"));
    };
    fixture.turn("Feed", "Black");
    refused();
    clicked();
    // One that never looks the same, like a game, is refused only once.
    fixture.turn("Feed", "White");
    refused();
    fixture.turn("Feed", "Gray");
    clicked();
    fixture.turn("Feed", "Black");
    clicked();
    fixture.turn("Mail", "White");
    refused();
    assert!(!focused() || at_first, "the front window stayed");
}
