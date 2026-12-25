mod error;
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

use std::{sync::mpsc, thread};

pub use error::Error;

use os::Worker;

#[derive(Clone, Debug)]
pub struct CursorStyle {
    pub label: String,
    pub color: [u8; 3],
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
    Click { element: String },
    /// Replaces all of a field's text.
    SetText { element: String, text: String },
    /// By one page.
    Scroll {
        element: String,
        direction: Direction,
    },
}

/// How a list of actions went.
#[derive(Debug)]
pub struct Report {
    pub done: usize,
    /// Why the rest weren't.
    pub stopped: Option<Stop>,
    /// What's different since the agent last read the windows it acted in, for it to read.
    pub changes: String,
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
}

impl Agent {
    pub fn start(cursor: CursorStyle) -> Result<Self, Error> {
        let (jobs, queue) = mpsc::channel::<Job>();
        let (ready, started) = mpsc::channel();
        thread::Builder::new()
            .name("computer-use".into())
            .spawn(move || {
                let mut worker = match Worker::new(cursor) {
                    Ok(worker) => worker,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                while let Ok(job) = queue.recv() {
                    job(&mut worker);
                }
            })
            .map_err(|error| Error::Os(error.to_string()))?;
        started.recv().map_err(|_| Error::Stopped)??;
        Ok(Self { jobs })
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

    /// In order, stopping at the first that fails.
    pub fn act(&self, actions: Vec<Action>) -> Result<Report, Error> {
        self.run(move |worker| worker.act(actions))
    }

    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Worker) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let (answer, answered) = mpsc::channel();
        self.jobs
            .send(Box::new(move |worker| {
                let _ = answer.send(job(worker));
            }))
            .map_err(|_| Error::Stopped)?;
        answered.recv().map_err(|_| Error::Stopped)?
    }
}
