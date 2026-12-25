use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use computer_use::{Agent, CursorStyle, Error, Look, Title};
use protocol::ThreadId;
use tokio::{sync::OwnedMutexGuard, task::spawn_blocking};

pub(crate) const OFF: &str = "Computer use is turned off in Kune's settings.";
const HALTED: &str = "The user stopped you.";

// Clear of each other on light and dark apps.
const COLORS: [[u8; 3]; 8] = [
    [0x7f, 0xb8, 0xf0],
    [0xf2, 0x9e, 0x6d],
    [0x8f, 0xd1, 0x8a],
    [0xc7, 0x9b, 0xf2],
    [0xf0, 0x8f, 0xb1],
    [0x5f, 0xcf, 0xc4],
    [0xe8, 0xc4, 0x5c],
    [0x9a, 0xa5, 0xf5],
];

// What the threads' agents do in this device's apps: each thread's cursor, and the apps the user
// let it use. Outside `Core`'s lock, so stopping an agent never waits.
#[derive(Clone, Default)]
pub(crate) struct Computer(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    // `None` while it's turned off.
    look: Option<Look>,
    threads: HashMap<ThreadId, Desk>,
}

#[derive(Default)]
struct Desk {
    agent: Option<Arc<Agent>>,
    // By program. The thread's for as long as the host runs.
    allowed: HashSet<(PathBuf, Use)>,
    // Not asked about again in the same turn.
    declined: HashSet<(PathBuf, Use)>,
    // Stopped until the thread's next turn.
    halted: bool,
    calls: Arc<tokio::sync::Mutex<()>>,
}

// What the user is asked to allow, each on its own.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Use {
    // Its windows, and clicking, writing and scrolling in them in the background.
    App,
    // Typing and shortcuts, which take the user's focus for a moment.
    Keys,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Permission {
    Allowed,
    Declined,
    Unasked,
}

impl Computer {
    pub fn is_on(&self) -> bool {
        self.lock().look.is_some()
    }

    // `None` turns it off, which also stops whatever agents are doing.
    pub fn set(&self, look: Option<Look>) {
        let mut state = self.lock();
        state.look = look;
        for desk in state.threads.values_mut() {
            match look {
                Some(look) => {
                    if let Some(agent) = &desk.agent {
                        agent.set_look(look);
                    }
                }
                None => desk.end(),
            }
        }
    }

    // One call of a thread at a time: the next waits until these hands are gone.
    pub async fn hands(&self, thread_id: ThreadId) -> Result<Hands, String> {
        let calls = {
            let mut state = self.lock();
            state.look.ok_or(OFF)?;
            state.threads.entry(thread_id).or_default().calls.clone()
        };
        let calls = calls.lock_owned().await;
        let computer = self.clone();
        spawn_blocking(move || computer.start(thread_id, calls))
            .await
            .map_err(|_| "Computer use has stopped.")?
    }

    fn start(self, thread_id: ThreadId, calls: OwnedMutexGuard<()>) -> Result<Hands, String> {
        let started = {
            let state = self.lock();
            let desk = state.threads.get(&thread_id);
            desk.and_then(|desk| desk.agent.clone())
        };
        let agent = match started {
            Some(agent) => agent,
            None => {
                let look = self.lock().look.ok_or(OFF)?;
                let color = color(thread_id);
                Arc::new(Agent::start(CursorStyle { color, look }).map_err(told)?)
            }
        };
        let mut state = self.lock();
        let look = state.look.ok_or(OFF)?;
        let desk = state.threads.entry(thread_id).or_default();
        if desk.halted {
            return Err(HALTED.into());
        }
        agent.set_look(look);
        // Under the lock, so it can't undo a stop.
        agent.resume();
        desk.agent = Some(agent.clone());
        drop(state);
        Ok(Hands(Arc::new(Held {
            computer: self,
            thread_id,
            agent,
            _calls: calls,
        })))
    }

    pub fn begin_turn(&self, thread_id: ThreadId) {
        self.with(thread_id, |desk| {
            desk.halted = false;
            desk.declined.clear();
        });
    }

    pub fn end_turn(&self, thread_id: ThreadId) {
        self.with(thread_id, |desk| {
            desk.halted = false;
            if let Some(agent) = &desk.agent {
                agent.hide();
            }
        });
    }

    // At once, even halfway through a list of actions.
    pub fn halt(&self, thread_id: ThreadId) {
        self.with(thread_id, |desk| {
            desk.halted = true;
            if let Some(agent) = &desk.agent {
                agent.stop();
            }
        });
    }

    // The next session's agent hasn't read any window yet, so it starts over.
    pub fn end_session(&self, thread_id: ThreadId) {
        self.with(thread_id, |desk| {
            desk.halted = true;
            desk.end();
        });
    }

    pub fn forget(&self, thread_id: ThreadId) {
        if let Some(mut desk) = self.lock().threads.remove(&thread_id) {
            desk.end();
        }
    }

    fn with(&self, thread_id: ThreadId, change: impl FnOnce(&mut Desk)) {
        change(self.lock().threads.entry(thread_id).or_default());
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Desk {
    fn end(&mut self) {
        if let Some(agent) = self.agent.take() {
            agent.stop();
        }
    }
}

// One tool call's use of its thread's agent.
pub(crate) struct Hands(Arc<Held>);

struct Held {
    computer: Computer,
    thread_id: ThreadId,
    agent: Arc<Agent>,
    _calls: OwnedMutexGuard<()>,
}

impl Hands {
    // Dropping the future stops the job, and the thread's next call waits until it has.
    pub async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&Agent) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, String> {
        let held = self.0.clone();
        let mut abandoned = Abandoned(Some(self.0.agent.clone()));
        let result = spawn_blocking(move || job(&held.agent)).await;
        abandoned.0 = None;
        result
            .map_err(|_| "Computer use has stopped.")?
            .map_err(told)
    }

    pub fn permission(&self, app: &Path, use_: Use) -> Permission {
        let app = &(app.to_owned(), use_);
        let state = self.0.computer.lock();
        match state.threads.get(&self.0.thread_id) {
            Some(desk) if desk.allowed.contains(app) => Permission::Allowed,
            Some(desk) if desk.declined.contains(app) => Permission::Declined,
            _ => Permission::Unasked,
        }
    }

    pub fn answer(&self, app: PathBuf, use_: Use, allowed: bool) {
        self.0.computer.with(self.0.thread_id, |desk| {
            if !allowed {
                desk.declined.insert((app, use_));
                return;
            }
            // Typing in an app without seeing it would be no use.
            desk.allowed.insert((app.clone(), Use::App));
            desk.allowed.insert((app, use_));
        });
    }

    // Says so beside the cursor until it's dropped.
    pub fn waiting(&self) -> Waiting {
        self.0.agent.set_title(Some(Title {
            text: "Needs your OK".into(),
            waiting: true,
        }));
        Waiting(self.0.agent.clone())
    }
}

pub(crate) struct Waiting(Arc<Agent>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.set_title(None);
    }
}

struct Abandoned(Option<Arc<Agent>>);

impl Drop for Abandoned {
    fn drop(&mut self) {
        if let Some(agent) = &self.0 {
            agent.stop();
        }
    }
}

pub(crate) fn told(error: Error) -> String {
    let text = error.to_string();
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => text,
    }
}

fn color(thread_id: ThreadId) -> [u8; 3] {
    let mut hasher = DefaultHasher::new();
    thread_id.hash(&mut hasher);
    COLORS[(hasher.finish() % COLORS.len() as u64) as usize]
}
