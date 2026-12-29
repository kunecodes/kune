use std::{
    fs,
    io::Write,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use computer_use::{
    Action, Agent, CursorStyle, Direction, Error, Keys, KnownApp, Look, Open, Place, Report, Spot,
    Stop, Tap, Target, Title,
};
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWindow, NSWorkspace};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRunLoop, CFString, CFType, CGPoint};
use objc2_core_graphics::{
    CGDisplayBounds, CGEvent, CGEventSource, CGEventSourceStateID, CGMainDisplayID,
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowLayer, kCGWindowNumber,
    kCGWindowOwnerPID,
};

/// Of the fixture's canvas, whose top left is this far into the window. Its title bar is above.
const CANVAS: (u32, u32) = (300, 125);
const ESCAPE: u16 = 53;

type Check = (&'static str, fn());

const CHECKS: &[Check] = &[
    ("elements", elements),
    ("spots", spots),
    ("typing", typing),
    ("shortcuts", shortcuts),
    ("cursor", cursor),
    ("other_page", other_page),
    ("changed_window", changed_window),
    ("minimized", minimized),
    ("blocked", blocked),
    ("stopping", stopping),
    ("escape", escape),
    ("calculator", calculator),
    ("chrome", chrome),
    ("only_seen", only_seen),
    ("electron", electron),
];

pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.iter().any(|arg| arg == "--ignored") {
        println!("needs a desktop: run it with --ignored");
        return;
    }
    let wanted: Vec<_> = args
        .into_iter()
        .filter(|arg| !arg.starts_with('-'))
        .collect();
    thread::spawn(move || {
        let mut failed = 0;
        for (name, check) in CHECKS {
            if !wanted.is_empty() && !wanted.iter().any(|part| name.contains(part.as_str())) {
                continue;
            }
            let passed = catch_unwind(AssertUnwindSafe(check)).is_ok();
            println!("{name} ... {}", if passed { "ok" } else { "FAILED" });
            failed += i32::from(!passed);
        }
        std::process::exit(failed.min(1));
    });
    CFRunLoop::run();
}

/// What the person would notice.
#[derive(Debug, PartialEq)]
struct Desk {
    mouse: (i32, i32),
    front: Option<String>,
    /// Their windows, topmost first, without those of the tests.
    order: Vec<u32>,
}

impl Desk {
    fn now(own: &[u32]) -> Self {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
        let mouse = CGEvent::location(CGEvent::new(source.as_deref()).as_deref());
        let front = NSWorkspace::sharedWorkspace().frontmostApplication();
        Self {
            mouse: (mouse.x as i32, mouse.y as i32),
            front: front
                .and_then(|app| app.localizedName())
                .map(|name| name.to_string()),
            // Helpers without a Dock icon, like window managers', move theirs around by themselves.
            order: (windows().into_iter())
                .filter(|(id, pid, layer)| *layer == 0 && !own.contains(id) && is_app(*pid))
                .map(|(id, ..)| id)
                .collect(),
        }
    }
}

fn is_app(pid: i32) -> bool {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .is_some_and(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
}

/// The ID, process and layer of what's on the screen, topmost first.
fn windows() -> Vec<(u32, i32, i64)> {
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0).unwrap();
    let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    (list.iter())
        .map(|window| {
            let number = |key: &CFString| {
                let value = window.get(key).unwrap();
                value.downcast_ref::<CFNumber>().unwrap().as_i64().unwrap()
            };
            unsafe {
                (
                    number(kCGWindowNumber) as u32,
                    number(kCGWindowOwnerPID) as i32,
                    number(kCGWindowLayer),
                )
            }
        })
        .collect()
}

struct Fixture {
    app: Child,
    log: PathBuf,
    agent: Agent,
    window: u32,
    desk: Desk,
}

impl Fixture {
    fn open() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("Kune test {} {number}", std::process::id());
        let log = std::env::temp_dir().join(format!("{name}.txt"));
        fs::write(&log, "").unwrap();
        let app = Command::new(program())
            .arg(&log)
            .arg(&name)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let agent = agent();
        let mut fixture = Self {
            app,
            log,
            agent,
            window: 0,
            desk: Desk::now(&[]),
        };
        fixture.heard("ready");
        fixture.window = until(|| {
            let windows = fixture.agent.windows().unwrap();
            Some(windows.iter().find(|window| window.title == name)?.id)
        });
        fixture.desk = Desk::now(&[fixture.window]);
        fixture
    }

    fn tell(&mut self, command: &str) {
        writeln!(self.app.stdin.as_mut().unwrap(), "{command}").unwrap();
        self.heard(&format!("did {command}"));
        // Minimizing and resizing are animated.
        thread::sleep(Duration::from_millis(600));
    }

    fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap()
    }

    fn heard(&self, line: &str) {
        let start = Instant::now();
        while !self.log().lines().any(|heard| heard == line) {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "didn't hear {line:?} but:\n{}",
                self.log()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The ref of the first line with a text.
    fn find(&self, text: &str) -> String {
        reference(&self.agent.read(self.window).unwrap(), text)
    }

    /// A spot on the canvas, in the latest picture.
    fn spot(&self, (x, y): (u32, u32)) -> Spot {
        let shot = self.agent.screenshot(self.window).unwrap();
        self.spot_in(&shot, (x, y))
    }

    fn spot_in(&self, shot: &computer_use::Screenshot, (x, y): (u32, u32)) -> Spot {
        // 600 points wide, with the canvas at the bottom.
        let scale = f64::from(shot.width) / 600.;
        let top = f64::from(shot.height) - 250. * scale;
        Spot {
            window: self.window,
            x: (f64::from(x) * scale) as u32,
            y: (top + f64::from(y) * scale) as u32,
        }
    }

    fn act(&self, actions: Vec<Action>) -> Report {
        self.agent.act(actions).unwrap()
    }

    fn done(&self, actions: Vec<Action>) -> Report {
        let report = self.act(actions);
        assert!(report.stopped.is_none(), "{:?}", report.stopped);
        report
    }

    fn unnoticed(&self) {
        assert_eq!(Desk::now(&[self.window]), self.desk);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = self.app.wait();
        let _ = fs::remove_file(&self.log);
    }
}

fn program() -> &'static PathBuf {
    static PROGRAM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PROGRAM.get_or_init(|| {
        let program = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fixture");
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/macos/fixture.swift");
        let built = Command::new("swiftc")
            .args(["-O", source, "-o"])
            .arg(&program)
            .status();
        assert!(built.expect("the tests need Xcode's tools").success());
        program
    })
}

fn agent() -> Agent {
    Agent::start(CursorStyle {
        color: [0x7f, 0xb8, 0xf0],
        look: Look::DARK,
    })
    .unwrap()
}

fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(got) = check() {
            return got;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "took too long");
        thread::sleep(Duration::from_millis(20));
    }
}

fn reference(outline: &str, text: &str) -> String {
    let line = (outline.lines().find(|line| line.contains(text)))
        .unwrap_or_else(|| panic!("no {text:?} in\n{outline}"));
    let from = line.rfind("[e").expect("it has a ref") + 1;
    line[from..].split([' ', ']']).next().unwrap().into()
}

fn click(on: Place) -> Action {
    Action::Click {
        on,
        tap: Tap::Single,
    }
}

fn on_main<T: Send + 'static>(job: impl FnOnce(MainThreadMarker) -> T + Send + 'static) -> T {
    let (tell, told) = mpsc::channel();
    DispatchQueue::main().exec_async(move || {
        let _ = tell.send(job(MainThreadMarker::new().unwrap()));
    });
    told.recv().unwrap()
}

fn elements() {
    let fixture = Fixture::open();
    let outline = fixture.agent.read(fixture.window).unwrap();
    let (press, agree) = (
        reference(&outline, "\"Press\""),
        reference(&outline, "\"Agree\""),
    );
    let name = reference(&outline, "\"Name\"");
    let report = fixture.done(vec![
        click(Place::Element(press.clone().into())),
        click(Place::Element(agree.into())),
        Action::SetText {
            element: name.clone().into(),
            text: "Ada".into(),
        },
    ]);
    fixture.heard("pressed");
    fixture.heard("toggled 1");
    assert!(report.changes.contains("\"Ada\""), "{}", report.changes);
    // Refs are for good.
    assert_eq!(fixture.find("\"Press\""), press);
    assert_eq!(fixture.find("\"Name\""), name);
    fixture.unnoticed();
}

fn spots() {
    let fixture = Fixture::open();
    let at = fixture.spot(CANVAS);
    let end = fixture.spot((400, 60));
    let tap = |tap| Action::Click {
        on: Place::Spot(at),
        tap,
    };
    let report = fixture.done(vec![tap(Tap::Single)]);
    assert!(report.picture.is_some());
    fixture.heard("down 300 125 count 0");
    fixture.done(vec![tap(Tap::Double)]);
    fixture.heard("down 300 125 count 2");
    fixture.done(vec![tap(Tap::Right)]);
    fixture.heard("right 300 125");
    fixture.done(vec![Action::Drag {
        from: at,
        through: vec![(end.x, at.y), (end.x, end.y)],
    }]);
    // Through the corner, give or take a point.
    until(|| fixture.log().contains("drag 400 12").then_some(()));
    fixture.heard("up 400 60");
    fixture.done(vec![Action::Scroll {
        at: Place::Spot(at),
        direction: Direction::Down,
    }]);
    until(|| fixture.log().contains("wheel -").then_some(()));
    fixture.unnoticed();
}

fn typing() {
    let fixture = Fixture::open();
    let name = fixture.find("\"Name\"");
    let press = |keys| Action::Press {
        into: Target::Element(name.clone().into()),
        keys: Keys::parse(keys).unwrap(),
    };
    let write = |text: &str| Action::Type {
        into: Target::Element(name.clone().into()),
        text: text.into(),
    };
    fixture.done(vec![write("Hello wörld 你好 👋")]);
    let text = fixture.agent.read(fixture.window).unwrap();
    assert!(text.contains("Hello wörld 你好 👋"), "{text}");
    let report = fixture.done(vec![press("home"), write(">"), press("end"), write("<")]);
    let text = &report.changes;
    assert!(text.contains(">Hello wörld 你好 👋<"), "{text}");
    fixture.unnoticed();
}

fn shortcuts() {
    let fixture = Fixture::open();
    let name = fixture.find("\"Name\"");
    let press = |keys| Action::Press {
        into: Target::Element(name.clone().into()),
        keys: Keys::parse(keys).unwrap(),
    };
    fixture.done(vec![
        Action::SetText {
            element: name.clone().into(),
            text: "old".into(),
        },
        press("ctrl+a"),
        Action::Type {
            into: Target::Element(name.clone().into()),
            text: "new".into(),
        },
        press("cmd+s"),
    ]);
    fixture.heard("saved new");
    fixture.unnoticed();
}

fn cursor() {
    let fixture = Fixture::open();
    let other = agent();
    fixture.agent.set_title(Some(Title {
        text: "Needs your OK".into(),
        waiting: true,
    }));
    let at = fixture.spot(CANVAS);
    fixture.done(vec![click(Place::Spot(at))]);
    let shot = fixture.agent.screenshot(fixture.window).unwrap();

    // The pointer and its title are up there, over everything, and out of the picture.
    let own = std::process::id() as i32;
    let cursors = || -> Vec<u32> {
        // Only the system's own questions get over them.
        let over = windows()
            .into_iter()
            .take_while(|(_, pid, _)| !is_app(*pid));
        (over.filter(|(_, pid, _)| *pid == own))
            .map(|(id, ..)| id)
            .collect()
    };
    until(|| (cursors().len() == 1).then_some(()));
    let picture = image::load_from_memory(&shot.png).unwrap().to_rgba8();
    let spot = fixture.spot_in(&shot, CANVAS);
    let (middle, corner) = (
        *picture.get_pixel(spot.x + 6, spot.y + 8),
        *picture.get_pixel(spot.x + 150, spot.y - 80),
    );
    assert_eq!(middle, corner);

    // A click there would go to what's below.
    let bounds = on_main(move |main| {
        let mut hit = Vec::new();
        for id in cursors_of(own) {
            let (x, y) = middle_of(id);
            let height = CGDisplayBounds(CGMainDisplayID()).size.height;
            let point = CGPoint::new(x, height - y);
            hit.push((
                id,
                NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(point, 0, main),
            ));
        }
        hit
    });
    assert!(!bounds.is_empty());
    assert!(
        bounds.iter().all(|(id, hit)| *id as isize != *hit),
        "{bounds:?}"
    );

    // Each agent has its own.
    other.set_title(Some(Title {
        text: "Another".into(),
        waiting: false,
    }));
    other.read(fixture.window).unwrap();
    let button = reference(&other.read(fixture.window).unwrap(), "\"Press\"");
    other
        .act(vec![click(Place::Element(button.into()))])
        .unwrap();
    until(|| (cursors().len() == 2).then_some(()));
    fixture.agent.stop();
    until(|| (cursors().len() == 1).then_some(()));
    fixture.unnoticed();
}

fn cursors_of(pid: i32) -> Vec<u32> {
    (windows().into_iter())
        .filter(|(_, owner, layer)| *owner == pid && *layer > 24)
        .map(|(id, ..)| id)
        .collect()
}

fn middle_of(id: u32) -> (f64, f64) {
    use objc2_core_graphics::kCGWindowBounds;
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id).unwrap();
    let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    let bounds = list
        .get(0)
        .unwrap()
        .get(unsafe { kCGWindowBounds })
        .unwrap();
    let bounds = bounds.downcast_ref::<CFDictionary>().unwrap();
    let bounds = unsafe { bounds.cast_unchecked::<CFString, CFType>() };
    let side = |key| {
        let value = bounds.get(&CFString::from_static_str(key)).unwrap();
        value.downcast_ref::<CFNumber>().unwrap().as_f64().unwrap()
    };
    (
        side("X") + side("Width") / 2.,
        side("Y") + side("Height") / 2.,
    )
}

fn other_page() {
    let mut fixture = Fixture::open();
    let at = fixture.spot(CANVAS);
    fixture.tell("page");
    let report = fixture.act(vec![click(Place::Spot(at))]);
    assert!(
        matches!(report.stopped, Some(Stop::Failed(Error::OtherPage))),
        "{:?}",
        report.stopped
    );
    assert!(report.picture.is_some());
    assert!(!fixture.log().contains("down"), "{}", fixture.log());
    // It has seen this one now.
    fixture.done(vec![click(Place::Spot(at))]);
    fixture.heard("down 300 125 count 0");
}

fn changed_window() {
    let mut fixture = Fixture::open();
    let at = fixture.spot(CANVAS);
    fixture.tell("grow");
    let report = fixture.act(vec![click(Place::Spot(at))]);
    assert!(
        matches!(report.stopped, Some(Stop::Failed(Error::Resized))),
        "{:?}",
        report.stopped
    );
    assert!(!fixture.log().contains("down"), "{}", fixture.log());
}

fn minimized() {
    let mut fixture = Fixture::open();
    fixture.tell("minimize");
    let window = fixture.window;
    let read = fixture.agent.read(window);
    assert!(matches!(read, Err(Error::Minimized)), "{read:?}");
    fixture.agent.open(Open::Window(window)).unwrap();
    fixture.agent.read(window).unwrap();
    fixture.unnoticed();
}

fn blocked() {
    let fixture = Fixture::open();
    let window = fixture.window;
    let program = fs::canonicalize(program()).unwrap();
    computer_use::block(vec![KnownApp {
        name: "fixture".into(),
        ids: Vec::new(),
        programs: vec![program],
    }]);
    let seen = fixture.agent.windows().unwrap();
    let read = fixture.agent.read(window);
    let shot = fixture.agent.screenshot(window);
    computer_use::block(Vec::new());
    assert!(!seen.iter().any(|window| window.id == fixture.window));
    assert!(matches!(read, Err(Error::NoWindow(_))), "{read:?}");
    assert!(matches!(shot, Err(Error::NoWindow(_))));
    fixture.agent.read(window).unwrap();

    let apps = computer_use::apps().unwrap();
    for name in ["Calculator", "TextEdit", "Finder"] {
        assert!(apps.iter().any(|app| app.name == name), "{name}");
    }
    // Kune itself can't be used, whether it runs or not.
    assert!(!apps.iter().any(|app| app.name.starts_with("Kune")));
}

fn stopping() {
    let fixture = Fixture::open();
    let press = fixture.find("\"Press\"");
    let (report, took) = thread::scope(|scope| {
        let acting = scope.spawn(|| fixture.act(vec![click(Place::Element(press.into())); 500]));
        thread::sleep(Duration::from_millis(1500));
        let start = Instant::now();
        fixture.agent.stop();
        (acting.join().unwrap(), start.elapsed())
    });
    assert!(took < Duration::from_millis(500), "{took:?}");
    assert!((1..500).contains(&report.done), "{}", report.done);
    assert!(matches!(
        report.stopped,
        Some(Stop::Failed(Error::Cancelled))
    ));
    let read = fixture.agent.read(fixture.window);
    assert!(matches!(read, Err(Error::Cancelled)), "{read:?}");
    fixture.agent.resume();
    fixture.agent.read(fixture.window).unwrap();
    fixture.unnoticed();
}

/// Its own keys count as an agent's, so it has another program press them. They go to whatever
/// is in front as well, which has to be the fixture's window.
fn escape() {
    let fixture = Fixture::open();
    let at = fixture.spot(CANVAS);
    fixture.done(vec![click(Place::Spot(at))]);
    let told = Arc::new(AtomicBool::new(false));
    let tell = told.clone();
    (fixture.agent).stop_on_escape(move || tell.store(true, Ordering::SeqCst));
    let pid = fixture.app.id();
    let script = format!(
        "import AppKit
        let app = AXUIElementCreateApplication({pid})
        let before = NSWorkspace.shared.frontmostApplication!
        AXUIElementSetAttributeValue(app, \"AXFrontmost\" as CFString, kCFBooleanTrue)
        usleep(300000)
        var front: CFTypeRef?
        AXUIElementCopyAttributeValue(app, \"AXFrontmost\" as CFString, &front)
        guard front as? Bool == true else {{ exit(3) }}
        for _ in 0..<2 {{ for down in [true, false] {{
          CGEvent(keyboardEventSource: nil, virtualKey: {ESCAPE}, keyDown: down)!
            .post(tap: .cghidEventTap); usleep(50000) }} }}
        let last = AXUIElementCreateApplication(before.processIdentifier)
        AXUIElementSetAttributeValue(last, \"AXFrontmost\" as CFString, kCFBooleanTrue)
        usleep(200000)"
    );
    let pressed = Command::new("swift")
        .args(["-e", &script])
        .status()
        .unwrap();
    assert!(
        pressed.success(),
        "the test's window couldn't be brought to the front"
    );
    until(|| told.load(Ordering::SeqCst).then_some(()));
    let read = fixture.agent.read(fixture.window);
    assert!(matches!(read, Err(Error::Cancelled)), "{read:?}");
    fixture.agent.resume();
    fixture.agent.read(fixture.window).unwrap();
}

/// Opens it if it isn't, and closes it again then.
fn calculator() {
    let agent = agent();
    let before = Desk::now(&[]);
    let opened = agent.open(Open::App("calculator".into())).unwrap();
    let window = opened.windows[0].id;
    let outline = agent.read(window).unwrap();
    let keys = ["7", "Multiply", "8", "Equals"];
    let keys = keys.map(|key| {
        click(Place::Element(
            reference(&outline, &format!("\"{key}\"")).into(),
        ))
    });
    agent.act(keys.into()).unwrap();
    let outline = agent.read(window).unwrap();
    assert!(outline.contains("= \"56\""), "{outline}");
    let mut after = Desk::now(&[window]);
    after.order.retain(|id| before.order.contains(id));
    let mut before = before;
    before.order.retain(|id| *id != window);
    assert_eq!(after, before);
    if opened.how == computer_use::How::Started {
        let _ = Command::new("pkill").args(["-x", "Calculator"]).status();
    }
}

/// In a profile of its own. Its page shows what it hears.
const PAGE: &str = "<title>Kune test page</title><button>Press</button><input placeholder=Name>\
    <input placeholder=Other>\
    <div id=pad style='height:3000px'></div><p id=log style='position:fixed;top:60px'>-</p>\
    <script>const say = text => log.textContent += ' ' + text;\
    pad.textContent = 'pad '.repeat(900);\
    document.addEventListener('mouseup', () => getSelection().toString().length > 20 && say('selected'));\
    for (const kind of ['click', 'dblclick', 'contextmenu'])\
      document.addEventListener(kind, event => say(kind + event.target.tagName));\
    document.addEventListener('scroll', () => say('scrolled'), { once: true })</script>";

fn chrome() {
    if let Some((folder, options)) = chrome_page("chrome", PAGE) {
        use_page(CHROME, folder, &options);
    }
}

/// Chrome's pages lose presses for a while, unless the agent has read them.
fn only_seen() {
    const BUTTON: &str = "<title>Kune test page</title>\
        <button style='position:fixed;inset:0;width:100%'\
          onclick=\"document.title='Kune test page, pressed'\">Press</button>";
    let Some((folder, options)) = chrome_page("seen", BUTTON) else {
        return;
    };
    let _close = open_page(CHROME, folder, &options);
    let agent = agent();
    let window = until(|| test_page(&agent, "Kune test page"));
    let shot = agent.screenshot(window).unwrap();
    let middle = Place::Spot(Spot {
        window,
        x: shot.width / 2,
        y: shot.height / 2,
    });
    let report = agent.act(vec![click(middle)]).unwrap();
    assert!(report.stopped.is_none(), "{:?}", report.stopped);
    until(|| test_page(&agent, "Kune test page, pressed"));
}

const CHROME: &str = "/Applications/Google Chrome.app";

fn chrome_page(name: &str, page: &str) -> Option<(PathBuf, Vec<String>)> {
    if !PathBuf::from(CHROME).exists() {
        println!("Chrome isn't installed");
        return None;
    }
    let folder = page_folder(name, page);
    let page = format!("file://{}", folder.join("page.html").display());
    let options = [
        "--no-first-run",
        "--no-default-browser-check",
        "--use-mock-keychain",
        "--window-size=900,700",
        &page,
    ];
    Some((folder, options.map(String::from).into()))
}

/// There's none to count on, so it's told where one is.
fn electron() {
    const MAIN: &str = "const { app, BrowserWindow } = require('electron');\
        app.whenReady().then(() => {\
          const window = new BrowserWindow({ width: 900, height: 700, show: false });\
          window.loadFile('page.html').then(() => window.showInactive());\
        });";
    let Ok(program) = std::env::var("KUNE_ELECTRON") else {
        println!("set KUNE_ELECTRON to an Electron.app to check it");
        return;
    };
    let folder = page_folder("electron", PAGE);
    fs::write(folder.join("main.js"), MAIN).unwrap();
    fs::write(folder.join("package.json"), r#"{"main":"main.js"}"#).unwrap();
    let app = folder.display().to_string();
    use_page(&program, folder, &[app]);
}

fn page_folder(name: &str, page: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("kune-{name}-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("page.html"), page).unwrap();
    folder
}

/// Opens the program on the page in the folder, which holds its profile too.
fn open_page(program: &str, folder: PathBuf, options: &[String]) -> Close {
    let profile = format!("--user-data-dir={}", folder.display());
    let opened = Command::new("open")
        .args(["-gn", "-a", program, "--args", &profile])
        .args(options)
        .status();
    assert!(opened.unwrap().success());
    Close(profile, folder)
}

fn test_page(agent: &Agent, title: &str) -> Option<u32> {
    let windows = agent.windows().unwrap();
    let page = windows
        .iter()
        .find(|window| window.title.starts_with(title));
    Some(page?.id)
}

fn use_page(program: &str, folder: PathBuf, options: &[String]) {
    let desk = Desk::now(&[]);
    let _close = open_page(program, folder, options);
    let agent = agent();
    let window = until(|| test_page(&agent, "Kune test page"));
    let outline = agent.read(window).unwrap();
    let element = |text| reference(&outline, text);
    let shot = agent.screenshot(window).unwrap();
    let pad = Place::Spot(Spot {
        window,
        x: shot.width / 2,
        y: shot.height * 3 / 4,
    });
    let tap = |tap| Action::Click {
        on: pad.clone(),
        tap,
    };
    let name = Target::Element(element("\"Name\"").into());
    // Keys first, as clicks would make up for a window that doesn't take them.
    for action in [
        Action::Type {
            into: name.clone(),
            text: "old".into(),
        },
        Action::Press {
            into: name.clone(),
            keys: Keys::parse("ctrl+a").unwrap(),
        },
        // Home has to go to the start of the line.
        Action::Type {
            into: name.clone(),
            text: "wörld 👋".into(),
        },
        Action::Press {
            into: name.clone(),
            keys: Keys::parse("home").unwrap(),
        },
        Action::Type {
            into: name,
            text: "Hello ".into(),
        },
        Action::SetText {
            element: element("\"Other\"").into(),
            text: "Set".into(),
        },
        click(Place::Element(element("\"Press\"").into())),
        tap(Tap::Single),
        tap(Tap::Double),
        Action::Drag {
            from: Spot {
                window,
                x: shot.width / 4,
                y: shot.height / 2,
            },
            through: vec![
                (shot.width / 2, shot.height / 2),
                (shot.width / 2, shot.height * 3 / 5),
            ],
        },
        tap(Tap::Right),
        Action::Press {
            into: Target::Window(window),
            keys: Keys::parse("escape").unwrap(),
        },
        Action::Scroll {
            at: pad.clone(),
            direction: Direction::Down,
        },
    ] {
        let told = format!("{action:?}");
        let mut report = agent.act(vec![action.clone()]).unwrap();
        // Chrome opens bubbles by itself, about updates for one.
        if let Some(Stop::Failed(Error::OtherPage)) = report.stopped {
            agent.screenshot(window).unwrap();
            report = agent.act(vec![action]).unwrap();
        }
        assert!(report.stopped.is_none(), "{told}: {:?}", report.stopped);
    }
    let outline = agent.read(window).unwrap();
    for heard in [
        "\"Hello wörld 👋\"",
        "\"Set\"",
        "clickBUTTON",
        "clickDIV",
        "dblclickDIV",
        "selected",
        "contextmenuDIV",
        "scrolled",
    ] {
        assert!(outline.contains(heard), "no {heard} in\n{outline}");
    }
    let mut now = Desk::now(&[]);
    now.order.retain(|id| desk.order.contains(id));
    assert_eq!(now, desk);
}

struct Close(String, PathBuf);

impl Drop for Close {
    fn drop(&mut self) {
        let _ = Command::new("pkill").args(["-f", "--", &self.0]).status();
        thread::sleep(Duration::from_secs(1));
        let _ = fs::remove_dir_all(&self.1);
    }
}
