#[cfg(any(windows, target_os = "macos"))]
mod cursor;
mod error;
mod keys;
#[cfg(any(windows, target_os = "macos", test))]
mod motion;
#[cfg(any(windows, target_os = "macos", test))]
mod names;
#[cfg(target_os = "macos")]
#[path = "macos/mod.rs"]
mod os;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "unsupported.rs"]
mod os;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod os;
#[cfg(any(windows, target_os = "macos", test))]
mod outline;
#[cfg(any(windows, target_os = "macos"))]
mod paint;
#[cfg(any(windows, target_os = "macos", test))]
mod sketch;
#[cfg(any(windows, target_os = "macos", test))]
mod taps;
#[cfg(any(windows, target_os = "macos"))]
mod title;
#[cfg(any(windows, target_os = "macos", test))]
mod view;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

pub use error::Error;
pub use keys::Keys;

#[cfg(any(windows, target_os = "macos"))]
use cursor::Cursor;
#[cfg(not(any(windows, target_os = "macos")))]
use os::Cursor;
use os::Worker;

pub const SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));

/// What the person has to allow in the system's settings before agents can use apps. Only macOS
/// asks for any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// To read windows and use them.
    Accessibility,
    /// To take pictures of them.
    ScreenRecording,
}

impl Access {
    pub const ALL: [Self; 2] = [Self::Accessibility, Self::ScreenRecording];

    /// As this version of the system calls it in its settings.
    pub fn name(self) -> &'static str {
        os::access_name(self)
    }

    pub fn is_missing(self) -> bool {
        !os::has(self)
    }

    /// Opens the page of the system's settings where it's allowed.
    pub fn open_settings(self) {
        os::open_settings(self);
    }
}

/// An app on this computer, and what its windows are known by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnownApp {
    pub name: String,
    /// The system's IDs for it. Several versions can share a name.
    pub ids: Vec<String>,
    pub programs: Vec<PathBuf>,
}

/// Those that are installed or have a window open, by name, without the blocked ones. Takes about
/// half a second.
pub fn apps() -> Result<Vec<KnownApp>, Error> {
    os::known_apps()
}

/// The apps no agent may see, open or use from now on, in place of those before.
pub fn block(apps: Vec<KnownApp>) {
    os::block(apps);
}

#[derive(Clone, Debug)]
pub struct CursorStyle {
    /// The agent's own, to tell it from others.
    pub color: [u8; 3],
    pub look: Look,
}

/// What a cursor says beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Title {
    pub text: String,
    /// Whether the agent can't go on until the person does something.
    pub waiting: bool,
}

/// The colors all agents' cursors share, from Kune's theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub pointer: [u8; 3],
    pub edge: [u8; 3],
    pub card: [u8; 3],
    pub border: [u8; 3],
    pub text: [u8; 3],
    pub muted: [u8; 3],
}

impl Look {
    pub const DARK: Self = Self {
        pointer: [0xe6, 0xee, 0xee],
        edge: [0x13, 0x13, 0x15],
        card: [0x1e, 0x1e, 0x21],
        border: [0x2e, 0x2e, 0x32],
        text: [0xed, 0xed, 0xee],
        muted: [0x8e, 0x8e, 0x94],
    };
    pub const LIGHT: Self = Self {
        pointer: [0x1b, 0x1b, 0x1f],
        edge: [0xfc, 0xfc, 0xfd],
        card: [0xff, 0xff, 0xff],
        border: [0xde, 0xde, 0xe2],
        text: [0x1b, 0x1b, 0x1f],
        muted: [0x62, 0x62, 0x6a],
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub focused: bool,
    pub minimized: bool,
}

#[derive(Clone, Debug)]
pub struct Screenshot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Whether it may be old: other windows cover it, and its app doesn't draw then.
    pub stale: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub enum Action {
    /// A single click on an element selects items, and opens and closes menus.
    Click {
        on: Place,
        tap: Tap,
    },
    /// Holds the left button from a spot through others in the same window, and lets go at the last.
    Drag {
        from: Spot,
        through: Vec<(u32, u32)>,
    },
    /// Replaces all of a field's text.
    SetText {
        element: Element,
        text: String,
    },
    /// By one page.
    Scroll {
        at: Place,
        direction: Direction,
    },
    /// At the caret. Like `Press`, it brings the app to the front for a moment, as only the
    /// focused window gets keys. On a Mac only shortcuts do. Line breaks press enter.
    Type {
        into: Target,
        text: String,
    },
    Press {
        into: Target,
        keys: Keys,
    },
    /// Until a window shows a text, or doesn't anymore.
    Wait {
        window: u32,
        text: String,
        gone: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Element {
    Ref(String),
    /// By what it's called, for one the agent hasn't seen yet, as an earlier action opens it.
    Named {
        window: u32,
        name: String,
    },
}

impl From<String> for Element {
    fn from(reference: String) -> Self {
        Self::Ref(reference)
    }
}

#[derive(Clone, Debug)]
pub enum Place {
    Element(Element),
    Spot(Spot),
}

/// In the pixels of the agent's latest picture of a window, for apps that show no elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub window: u32,
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    Single,
    Double,
    Right,
}

/// What gets the keys.
#[derive(Clone, Debug)]
pub enum Target<E = Element> {
    Element(E),
    /// Whatever in it has the focus.
    Window(u32),
}

/// How a list of actions went.
#[derive(Debug)]
pub struct Report {
    pub done: usize,
    /// Why the rest weren't.
    pub stopped: Option<Stop>,
    /// The apps it acted in.
    pub apps: Vec<String>,
    /// What's different since the agent last read the windows it acted in, for it to read.
    pub changes: String,
    /// Opened meanwhile, by any app.
    pub new_windows: Vec<Window>,
    /// Of the last window it used by position, or that it knows only from pictures.
    pub picture: Option<Picture>,
}

#[derive(Debug)]
pub struct Picture {
    pub window: u32,
    pub shot: Screenshot,
    /// Whether it looks any different than before.
    pub changed: bool,
}

#[derive(Debug)]
pub enum Stop {
    Failed(Error),
    /// The last one was sent, but the app is still busy with it, as with a button that opened a
    /// dialog. Doing it again could do it twice.
    Busy,
}

/// What to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Open {
    /// By its name, or part of it.
    App(String),
    /// A minimized one.
    Window(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub app: String,
    pub how: How,
    /// Topmost first.
    pub windows: Vec<Window>,
    /// What its window shows, as `Agent::read` gives it, if it has one and shows any elements.
    pub outline: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    AlreadyOpen,
    /// All its windows were minimized, and one isn't anymore.
    Restored,
    Started,
}

type Job = Box<dyn FnOnce(&mut Worker) + Send>;

/// One agent's hands: its cursor, and the elements it has seen. Calls block, and take turns.
pub struct Agent {
    jobs: mpsc::Sender<Job>,
    cursor: Cursor,
    stopped: Arc<AtomicBool>,
}

impl Agent {
    // Without a `Worker` for the system, nothing after making one can run.
    #[cfg_attr(
        not(any(windows, target_os = "macos")),
        allow(unused_assignments, unused_mut, unused_variables)
    )]
    pub fn start(cursor: CursorStyle) -> Result<Self, Error> {
        let (jobs, queue) = mpsc::channel::<Job>();
        let (ready, started) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        thread::Builder::new()
            .name("computer-use".into())
            .spawn(move || {
                let mut worker = match Worker::new(cursor, flag) {
                    Ok(worker) => worker,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let _ = ready.send(Ok(worker.cursor()));
                while let Ok(job) = queue.recv() {
                    os::pooled(|| job(&mut worker));
                }
            })
            .map_err(|error| Error::Os(error.to_string()))?;
        let cursor = started.recv().map_err(|_| Error::Stopped)??;
        Ok(Self {
            jobs,
            cursor,
            stopped,
        })
    }

    /// Ends what it's doing, even halfway through a list of actions, and hides its cursor. Every
    /// call fails until `resume`.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.cursor.hide();
    }

    /// Stops it when the person presses escape twice, in any app, while its cursor shows. `then`
    /// runs right after, and may not wait for anything.
    pub fn stop_on_escape(&self, then: impl Fn() + Send + 'static) {
        let stopped = self.stopped.clone();
        self.cursor.on_escape(Box::new(move || {
            stopped.store(true, Ordering::SeqCst);
            then();
        }));
    }

    pub fn resume(&self) {
        self.stopped.store(false, Ordering::SeqCst);
    }

    /// Until the agent uses an app again. It comes back where it was.
    pub fn hide(&self) {
        self.cursor.hide();
    }

    pub fn set_look(&self, look: Look) {
        self.cursor.set_look(look);
    }

    /// Topmost first.
    pub fn windows(&self) -> Result<Vec<Window>, Error> {
        self.run(|worker| worker.windows())
    }

    /// Behind the person's windows. Starts an installed app if it has no window yet, and waits for
    /// one.
    pub fn open(&self, what: Open) -> Result<Opened, Error> {
        self.run(move |worker| {
            let mut opened = worker.open(what)?;
            if let [window] = &opened.windows[..] {
                opened.outline = worker.read(window.id).ok();
            }
            Ok(opened)
        })
    }

    /// The window's elements as an indented outline. Elements keep their refs while they're there.
    pub fn read(&self, window: u32) -> Result<String, Error> {
        self.run(move |worker| worker.read(window))
    }

    pub fn screenshot(&self, window: u32) -> Result<Screenshot, Error> {
        self.run(move |worker| worker.screenshot(window))
    }

    /// In order, stopping at the first that fails.
    pub fn act(&self, actions: Vec<Action>) -> Result<Report, Error> {
        self.run(move |worker| worker.act(actions))
    }

    /// Shows a title beside the cursor, or takes it away. The cursor stays while it has one. An
    /// agent that hasn't moved its cursor yet shows it once it does.
    pub fn set_title(&self, title: Option<Title>) {
        self.cursor.set_title(title);
    }

    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Worker) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let (answer, answered) = mpsc::channel();
        self.jobs
            .send(Box::new(move |worker| {
                let result = worker.going().and_then(|()| job(worker));
                // It may have moved its cursor just after being stopped.
                if worker.going().is_err() {
                    worker.cursor().hide();
                }
                let _ = answer.send(result);
            }))
            .map_err(|_| Error::Stopped)?;
        answered.recv().map_err(|_| Error::Stopped)?
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        self.stop();
    }
}
