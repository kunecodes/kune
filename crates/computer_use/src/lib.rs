mod error;
mod keys;
#[cfg(any(windows, test))]
mod motion;
#[cfg(not(windows))]
#[path = "unsupported.rs"]
mod os;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod os;
#[cfg(any(windows, test))]
mod outline;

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

use os::{Cursor, Worker};

pub const SUPPORTED: bool = cfg!(windows);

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
    /// The app's program, unless there's no telling.
    pub path: Option<PathBuf>,
    pub title: String,
    pub focused: bool,
    pub minimized: bool,
}

#[derive(Clone, Debug)]
pub struct Screenshot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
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
    /// Selects items, and opens and closes menus.
    Click {
        element: String,
    },
    /// Replaces all of a field's text.
    SetText {
        element: String,
        text: String,
    },
    /// By one page.
    Scroll {
        element: String,
        direction: Direction,
    },
    /// At the caret. Like `Press`, it brings the app to the front for a moment, as only the
    /// focused window gets keys. Line breaks press enter.
    Type {
        into: Target,
        text: String,
    },
    Press {
        into: Target,
        keys: Keys,
    },
}

/// What gets the keys.
#[derive(Clone, Debug)]
pub enum Target {
    Element(String),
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
}

#[derive(Debug)]
pub enum Stop {
    Failed(Error),
    /// The last one was sent, but the app is still busy with it, as with a button that opened a
    /// dialog. Doing it again could do it twice.
    Busy,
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
    #[cfg_attr(not(windows), allow(unused_assignments, unused_mut, unused_variables))]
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
                    job(&mut worker);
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

    /// The window's elements as an indented outline. Elements keep their refs while they're there.
    pub fn read(&self, window: u32) -> Result<String, Error> {
        self.run(move |worker| worker.read(window))
    }

    pub fn screenshot(&self, window: u32) -> Result<Screenshot, Error> {
        self.run(move |worker| worker.screenshot(window))
    }

    /// Which windows the actions would send keys to.
    pub fn typed_in(&self, actions: &[Action]) -> Result<Vec<Window>, Error> {
        let targets: Vec<Target> = (actions.iter())
            .filter_map(|action| match action {
                Action::Type { into, .. } | Action::Press { into, .. } => Some(into.clone()),
                _ => None,
            })
            .collect();
        match targets.is_empty() {
            true => Ok(Vec::new()),
            false => self.run(move |worker| worker.targeted(&targets)),
        }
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
