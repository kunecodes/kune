use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use computer_use::{Agent, CursorStyle, Error};
use protocol::{Command, ThreadId};
use tokio::{
    sync::{OwnedMutexGuard, mpsc},
    task::spawn_blocking,
};

use crate::{ComputerUse, commands, shared::Shared};

pub(crate) const OFF: &str = "Computer use is turned off in Kune's settings.";
pub(crate) const NO_KEYS: &str = "Typing and pressing keys are turned off in Kune's settings, so \
    nothing was done. Use `set_text` and `click` instead, or tell the user what needs keys.";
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

// What the threads' agents do in this device's apps: each thread's cursor, and whether the user
// lets it. Outside `Core`'s lock, so stopping an agent never waits.
#[derive(Clone, Default)]
pub(crate) struct Computer(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    // `None` while it's turned off.
    settings: Option<ComputerUse>,
    threads: HashMap<ThreadId, Desk>,
    // Tells `stop_on_escape`.
    escaped: Option<mpsc::UnboundedSender<ThreadId>>,
}

#[derive(Default)]
struct Desk {
    agent: Option<Arc<Agent>>,
    permission: Permission,
    // Stopped until the thread's next turn.
    halted: bool,
    calls: Arc<tokio::sync::Mutex<()>>,
}

// Whether the user lets the thread use their apps, all of them at once.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Permission {
    #[default]
    Unasked,
    // For as long as the host runs.
    Allowed,
    // Not asked about again in the same turn.
    Declined,
}

impl Computer {
    pub fn is_on(&self) -> bool {
        self.lock().settings.is_some()
    }

    // `None` turns it off, which also stops whatever agents are doing.
    pub fn set(&self, settings: Option<ComputerUse>) {
        if let Some(settings) = &settings {
            computer_use::block(settings.blocked.clone());
        }
        let look = settings.as_ref().map(|settings| settings.look);
        let mut state = self.lock();
        state.settings = settings;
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
            state.settings.as_ref().ok_or(OFF)?;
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
                let look = self.lock().settings.as_ref().ok_or(OFF)?.look;
                let color = color(thread_id);
                let agent = Agent::start(CursorStyle { color, look }).map_err(told)?;
                let state = Arc::downgrade(&self.0);
                agent.stop_on_escape(move || {
                    if let Some(state) = Weak::upgrade(&state) {
                        Self(state).escape(thread_id);
                    }
                });
                Arc::new(agent)
            }
        };
        let mut state = self.lock();
        let look = state.settings.as_ref().ok_or(OFF)?.look;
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
            if desk.permission == Permission::Declined {
                desk.permission = Permission::Unasked;
            }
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

    // The user pressed escape twice, in whatever app. The agent stops before its turn does.
    pub(crate) fn escape(&self, thread_id: ThreadId) {
        self.halt(thread_id);
        if let Some(escaped) = &self.lock().escaped {
            let _ = escaped.send(thread_id);
        }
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

// Ends the turns of agents the user stopped with escape, for as long as the host runs.
pub(crate) async fn stop_on_escape(shared: Shared) {
    let (escaped, mut stopped) = mpsc::unbounded_channel();
    shared.computer.lock().escaped = Some(escaped);
    while let Some(thread_id) = stopped.recv().await {
        let interrupt = Command::Interrupt {
            thread_id,
            take_back: false,
        };
        if let Err(error) = commands::handle(&shared, interrupt).await {
            tracing::debug!(%thread_id, %error, "no turn to end after escape");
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

    pub fn permission(&self) -> Permission {
        let state = self.0.computer.lock();
        if (state.settings.as_ref()).is_some_and(|settings| !settings.ask) {
            return Permission::Allowed;
        }
        let desk = state.threads.get(&self.0.thread_id);
        desk.map_or(Permission::Unasked, |desk| desk.permission)
    }

    pub fn may_type(&self) -> bool {
        let state = self.0.computer.lock();
        (state.settings.as_ref()).is_some_and(|settings| settings.typing)
    }

    pub fn answer(&self, permission: Permission) {
        (self.0.computer).with(self.0.thread_id, |desk| desk.permission = permission);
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
