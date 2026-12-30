use std::{
    collections::{HashMap, HashSet},
    panic,
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use protocol::{
    EndReason, HarnessId, HarnessInfo, HarnessStatus, Hidden, HostEvent, HostState, NewSession,
    RunConfig, Thread, ThreadId, ThreadStatus, Timestamp,
};
use tokio::sync::broadcast;

use crate::{
    HostConfig, HostError, Store, StoreError,
    computer::Computer,
    handoff::{Agent, Inherited},
    harness::{AutoCompact, ENDED_BY_WINDOWS, Harness},
    providers::ActiveSignIn,
    secrets::Secrets,
    terminals::{Shell, Terminals},
    thread::{OwnerSpec, ThreadHandle},
    warm::{self, LaunchSpec},
    worktrees::{WorktreeConfig, WorktreeLock},
};

const EVENT_CAPACITY: usize = 256;
// How many threads back one continued from another, and so on, is told of.
const MAX_INHERITED: usize = 8;

// What a thread's next message runs on.
pub(crate) struct Setup {
    pub harness_id: HarnessId,
    pub harness: Option<Arc<dyn Harness>>,
    // Fitted to the harness.
    pub config: RunConfig,
    pub auto_compact: AutoCompact,
    // Whether its agent has the tools to use this device's apps.
    pub computer_use: bool,
}

impl Setup {
    pub fn agent(&self) -> Agent {
        Agent {
            harness: self.harness_id.clone(),
            model: self.config.model.clone(),
        }
    }
}

pub(crate) struct Core {
    pub store: Store,
    pub state: HostState,
    events: broadcast::Sender<HostEvent>,
    harnesses: HashMap<HarnessId, Arc<dyn Harness>>,
    statuses: HashMap<HarnessId, HarnessStatus>,
    pub sign_ins: HashMap<HarnessId, ActiveSignIn>,
    next_sign_in: u64,
    // When each harness was last asked for its usage, answered or not.
    pub usage_checks: HashMap<HarnessId, Timestamp>,
    owners: HashMap<ThreadId, ThreadHandle>,
    pub warm: warm::Pool,
    pub terminals: Terminals,
    pub computer: Computer,
    // What terminals run; `None` is this device's usual one.
    pub shell: Option<Shell>,
    pub attachments_dir: PathBuf,
    pub secrets: Secrets,
    pub worktrees: WorktreeConfig,
    pub worktree_lock: WorktreeLock,
    pub harnesses_off: HashSet<HarnessId>,
    pub auto_compact: HashMap<HarnessId, AutoCompact>,
    pub compact_idle: bool,
    pub idle_timeout: Duration,
    stop_grace: Duration,
    // `None` if it couldn't bind a port; sessions then go without Kune's tools.
    mcp: Option<mcp::Server>,
}

impl Core {
    pub fn load(
        store: Store,
        harnesses: Vec<Arc<dyn Harness>>,
        attachments_dir: PathBuf,
        secrets: Secrets,
        worktrees: WorktreeConfig,
        stop_grace: Duration,
        mcp: Option<mcp::Server>,
    ) -> Result<Self, StoreError> {
        let mut threads = store.threads()?;
        set_idle(&store, &mut threads)?;
        let state = HostState {
            projects: store.projects()?,
            threads,
            harnesses: Vec::new(),
        };
        let harnesses = harnesses
            .into_iter()
            .map(|harness| (harness.info().id, harness))
            .collect();
        Ok(Self {
            store,
            state,
            events: broadcast::channel(EVENT_CAPACITY).0,
            harnesses,
            statuses: HashMap::new(),
            sign_ins: HashMap::new(),
            next_sign_in: 0,
            usage_checks: HashMap::new(),
            owners: HashMap::new(),
            harnesses_off: HashSet::new(),
            auto_compact: HashMap::new(),
            compact_idle: false,
            idle_timeout: HostConfig::IDLE_TIMEOUT,
            warm: warm::Pool::default(),
            terminals: Terminals::default(),
            computer: Computer::default(),
            shell: None,
            attachments_dir,
            secrets,
            worktrees,
            worktree_lock: WorktreeLock::default(),
            stop_grace,
            mcp,
        })
    }

    /// The receiver gets exactly the events after the snapshot: both happen under the lock
    /// `emit` runs under.
    pub fn subscribe(&self) -> (HostState, broadcast::Receiver<HostEvent>) {
        (self.snapshot(), self.events.subscribe())
    }

    pub fn snapshot(&self) -> HostState {
        HostState {
            harnesses: self.harness_infos(),
            ..self.state.clone()
        }
    }

    pub fn thread(&self, thread_id: ThreadId) -> Option<&Thread> {
        self.state.threads.iter().find(|t| t.id == thread_id)
    }

    pub fn setup(&self, thread_id: ThreadId) -> Option<Setup> {
        let thread = self.thread(thread_id)?;
        let harness = self.harness(&thread.harness);
        Some(Setup {
            config: match &harness {
                Some(harness) => harness.info().fit(&thread.config),
                None => thread.config.clone(),
            },
            harness,
            harness_id: thread.harness.clone(),
            auto_compact: self.auto_compact(&thread.harness),
            computer_use: self.computer.is_on(),
        })
    }

    // What a thread made with `ForkThread` continues, as far as it's still there.
    pub fn inherited(&self, thread_id: ThreadId) -> Result<Option<Inherited>, StoreError> {
        let mut chain = Vec::new();
        let mut next = self.thread(thread_id);
        while let Some(thread) = next
            && let Some(from) = thread.forked_from
            && let Some(source) = self.thread(from.thread_id)
            && chain.len() < MAX_INHERITED
        {
            chain.push((thread, from.turn_id, source));
            next = Some(source);
        }
        let mut inherited: Option<Inherited> = None;
        for (thread, turn, source) in chain.into_iter().rev() {
            let folder = |thread: &Thread| thread.worktree.as_ref().map(|tree| tree.path.clone());
            inherited = Some(Inherited::new(
                inherited.map_or_else(Vec::new, |earlier| earlier.parts),
                self.store.thread_state(source.id)?,
                turn,
                source.harness.clone(),
                folder(thread) == folder(source),
            ));
        }
        Ok(inherited)
    }

    /// Call once the change is in the store, so no client sees what a crash would lose.
    pub fn emit(&mut self, event: HostEvent) {
        self.state.apply(&event);
        if matches!(
            event,
            HostEvent::ProjectRemoved { .. } | HostEvent::ThreadRemoved { .. }
        ) {
            // Dropping a removed thread's handle stops its owner.
            let threads = &self.state.threads;
            self.owners
                .retain(|id, _| threads.iter().any(|thread| thread.id == *id));
        }
        match &event {
            HostEvent::ProjectRemoved { project_id } => self.warm.discard_project(*project_id),
            HostEvent::ThreadRemoved { thread_id } => self.warm.discard(*thread_id),
            _ => {}
        }
        let _ = self.events.send(event);
    }

    pub fn harness_infos(&self) -> Vec<HarnessInfo> {
        let mut infos: Vec<HarnessInfo> = (self.harnesses.keys())
            .filter_map(|id| self.harness_info(id))
            .collect();
        infos.sort_by(|a, b| a.id.cmp(&b.id));
        infos
    }

    // The harness's own info, with the status the host keeps for it.
    pub fn harness_info(&self, id: &HarnessId) -> Option<HarnessInfo> {
        let mut info = self.harnesses.get(id)?.info();
        let path = info.status.path.take();
        info.status = self.statuses.get(id).cloned().unwrap_or_default();
        info.status.path = path;
        Some(info)
    }

    pub fn status(&self, id: &HarnessId) -> HarnessStatus {
        self.statuses.get(id).cloned().unwrap_or_default()
    }

    // Sends `HarnessUpdated` whether or not `change` changed anything: the harness's own
    // info (its version, where it is) may have.
    pub fn update_status(&mut self, id: &HarnessId, change: impl FnOnce(&mut HarnessStatus)) {
        if !self.harnesses.contains_key(id) {
            return;
        }
        change(self.statuses.entry(id.clone()).or_default());
        if let Some(info) = self.harness_info(id) {
            self.emit(HostEvent::HarnessUpdated(info));
        }
    }

    pub fn next_sign_in(&mut self) -> u64 {
        self.next_sign_in += 1;
        self.next_sign_in
    }

    pub fn harness(&self, id: &HarnessId) -> Option<Arc<dyn Harness>> {
        self.harnesses.get(id).cloned()
    }

    pub fn harnesses(&self) -> Vec<(HarnessId, Arc<dyn Harness>)> {
        (self.harnesses.iter())
            .map(|(id, harness)| (id.clone(), harness.clone()))
            .collect()
    }

    pub fn started_owner(&self, thread_id: ThreadId) -> Option<ThreadHandle> {
        self.owners.get(&thread_id).cloned()
    }

    pub fn auto_compact(&self, harness: &HarnessId) -> AutoCompact {
        self.auto_compact.get(harness).copied().unwrap_or_default()
    }

    // Not a thread an agent started: that agent is likely done with it.
    pub fn compacts_idle(&self, thread_id: ThreadId) -> bool {
        self.compact_idle
            && (self.state.threads.iter())
                .any(|t| t.id == thread_id && !t.archived && t.parent.is_none())
    }

    // A session for a thread that doesn't exist yet, as `CreateThread` and its first message
    // would start it.
    pub fn new_session(
        &self,
        thread_id: ThreadId,
        new: NewSession,
        suggest: bool,
    ) -> Result<LaunchSpec, HostError> {
        let project = (self.state.projects.iter())
            .find(|project| project.id == new.project_id)
            .ok_or_else(|| HostError::NotFound(format!("no project {}", new.project_id)))?;
        let harness = self.harness(&new.harness).ok_or_else(|| {
            HostError::InvalidState(format!("harness {} is not available", new.harness))
        })?;
        Ok(LaunchSpec {
            auto_compact: self.auto_compact(&new.harness),
            computer_use: self.computer.is_on(),
            thread_id,
            project_id: new.project_id,
            harness_id: new.harness,
            config: harness.info().fit(&new.config),
            harness,
            cwd: project.root.as_path().to_owned(),
            attachments_dir: self.attachments_dir.clone(),
            resume: None,
            fork: false,
            mcp: self.mcp.clone(),
            suggest,
        })
    }

    // Must be called inside the host runtime.
    pub fn owner(
        &mut self,
        thread_id: ThreadId,
        shared: Shared,
    ) -> Result<ThreadHandle, HostError> {
        if let Some(owner) = self.owners.get(&thread_id) {
            return Ok(owner.clone());
        }
        let not_found = || HostError::NotFound(format!("thread {thread_id}"));
        let thread = (self.state.threads.iter())
            .find(|thread| thread.id == thread_id)
            .ok_or_else(not_found)?;
        let cwd = match &thread.worktree {
            Some(worktree) => worktree.path.as_path().to_owned(),
            None => (self.state.projects.iter())
                .find(|project| project.id == thread.project_id)
                .ok_or_else(not_found)?
                .root
                .as_path()
                .to_owned(),
        };
        let spec = OwnerSpec {
            thread_id,
            project_id: thread.project_id,
            cwd,
            status: thread.status,
            attachments_dir: self.attachments_dir.clone(),
            secrets: self.secrets.clone(),
            stop_grace: self.stop_grace,
            idle_timeout: self.idle_timeout,
            state: self.store.thread_state(thread_id)?,
            mcp: self.mcp.clone(),
        };
        let owner = ThreadHandle::spawn(spec, shared);
        self.owners.insert(thread_id, owner.clone());
        Ok(owner)
    }

    pub fn set_thread_status(
        &mut self,
        thread_id: ThreadId,
        status: ThreadStatus,
    ) -> Result<(), StoreError> {
        let Some(thread) = self.state.threads.iter().find(|t| t.id == thread_id) else {
            return Ok(());
        };
        let mut thread = thread.clone();
        let worked = matches!(
            thread.status,
            ThreadStatus::Running | ThreadStatus::AwaitingApproval
        );
        let done = worked && matches!(status, ThreadStatus::Idle | ThreadStatus::Errored);
        // One an agent started reports to that agent.
        if done && thread.parent.is_none() {
            thread.unread = true;
        }
        if (done || status == ThreadStatus::AwaitingApproval)
            && thread.hidden == Some(Hidden::UntilReply)
        {
            thread.hidden = None;
        }
        thread.status = status;
        thread.updated_at = Timestamp::now();
        self.store.put_thread(&thread)?;
        self.emit(HostEvent::ThreadUpdated(thread));
        Ok(())
    }
}

// No session outlives the host or a hidden project, so a thread still marked running or awaiting
// approval is idle now.
pub(crate) fn set_idle(store: &Store, threads: &mut [Thread]) -> Result<(), StoreError> {
    for thread in threads {
        let idle = match thread.status {
            ThreadStatus::Running | ThreadStatus::AwaitingApproval => true,
            ThreadStatus::Errored => ended_by_windows(store, thread.id),
            _ => false,
        };
        if idle {
            thread.status = ThreadStatus::Idle;
            store.put_thread(thread)?;
        }
    }
    Ok(())
}

// Up to 0.1.0-preview.1, a Windows shutdown was stored as a crash.
fn ended_by_windows(store: &Store, thread_id: ThreadId) -> bool {
    let Ok(state) = store.thread_state(thread_id) else {
        return false;
    };
    let reason = state.sessions.last().and_then(|s| s.end_reason.as_ref());
    matches!(reason, Some(EndReason::Crashed { code, .. }) if *code == Some(ENDED_BY_WINDOWS))
}

#[derive(Clone)]
pub(crate) struct Shared {
    core: Arc<Mutex<Core>>,
    pub computer: Computer,
    // Outside the lock: threads read it while the runtime goes down.
    closing: Arc<AtomicBool>,
}

impl Shared {
    pub fn new(core: Core) -> Self {
        Self {
            computer: core.computer.clone(),
            core: Arc::new(Mutex::new(core)),
            closing: Arc::default(),
        }
    }

    // Before the runtime goes, and the sessions' tasks with it, in any order.
    pub fn close(&self) {
        self.closing.store(true, Ordering::Release);
        self.computer.set(None);
    }

    pub fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    pub async fn with<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Core) -> R + Send + 'static,
    ) -> Result<R, HostError> {
        let core = self.core.clone();
        let task = tokio::task::spawn_blocking(move || {
            f(&mut core.lock().unwrap_or_else(PoisonError::into_inner))
        });
        match task.await {
            Ok(result) => Ok(result),
            Err(error) if error.is_panic() => panic::resume_unwind(error.into_panic()),
            Err(_) => Err(HostError::Stopped),
        }
    }

    pub async fn owner(&self, thread_id: ThreadId) -> Result<ThreadHandle, HostError> {
        let shared = self.clone();
        self.with(move |core| core.owner(thread_id, shared)).await?
    }

    pub fn close_terminals(&self) {
        let core = self.core.lock().unwrap_or_else(PoisonError::into_inner);
        let terminals = core.terminals.clone();
        drop(core);
        terminals.close_all();
    }

    /// Skipped if a task that outlived the runtime still holds the lock.
    pub fn close_store(&self) {
        let Ok(mut core) = self.core.try_lock() else {
            tracing::warn!("store busy at shutdown, leaving it open");
            return;
        };
        if let Err(error) = core.store.checkpoint() {
            tracing::error!(%error, "failed to checkpoint the store");
        }
        // The core outlives the host's thread, and an open file couldn't be replaced on Windows.
        match Store::open_in_memory() {
            Ok(empty) => core.store = empty,
            Err(error) => tracing::error!(%error, "failed to close the store"),
        }
    }
}
