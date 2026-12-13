use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use identity::Identity;
use protocol::{
    Command, ErrorCode, HarnessId, HostEvent, HostPath, HostState, Project, ProjectId,
    ProtocolError, Reply, Seq, Thread, ThreadId, ThreadStatus, Timestamp, Worktree,
};
use tokio::{
    runtime::{self, Runtime},
    sync::{broadcast, mpsc, oneshot},
};

use crate::{
    HostConfig, HostError, Start,
    connection::{self, Connection},
    git::{self, GitError},
    harness::Harness,
    store::{Store, StoreError, StoreHandle},
    thread::{ThreadCommand, ThreadEnv, ThreadHandle, ThreadSpec, ThreadSubscription},
};

const HOST_EVENT_BUFFER: usize = 1024;
const RECENT_HOST_EVENTS: usize = 256;
const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_THREAD_TITLE: &str = "New thread";
const THREAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) enum HostMsg {
    Request {
        command: Command,
        reply: oneshot::Sender<Result<Reply, ProtocolError>>,
    },
    SubscribeHost {
        since: Option<Seq>,
        reply: oneshot::Sender<HostSubscription>,
    },
    SubscribeThread {
        thread_id: ThreadId,
        since: Option<Seq>,
        reply: oneshot::Sender<ThreadSubscription>,
    },
    /// From a thread actor, whenever its status changes.
    ThreadStatus {
        thread_id: ThreadId,
        status: ThreadStatus,
    },
    /// From a thread actor that has been idle long enough to stop.
    ThreadIdle {
        thread_id: ThreadId,
        generation: u64,
    },
    Shutdown,
}

pub(crate) struct HostSubscription {
    pub start: Start<HostState, HostEvent>,
    pub events: broadcast::Receiver<(Seq, HostEvent)>,
}

/// The cheap, cloneable way for connection tasks to reach the host actor.
#[derive(Clone)]
pub(crate) struct HostSender {
    tx: mpsc::UnboundedSender<HostMsg>,
}

impl HostSender {
    pub async fn request(&self, command: Command) -> Result<Reply, ProtocolError> {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(HostMsg::Request { command, reply }).is_err() {
            return Err(host_stopped());
        }
        rx.await.unwrap_or_else(|_| {
            Err(ProtocolError::new(
                ErrorCode::Internal,
                "the request was dropped",
            ))
        })
    }

    /// `None` once the host is stopping.
    pub async fn subscribe_host(&self, since: Option<Seq>) -> Option<HostSubscription> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(HostMsg::SubscribeHost { since, reply }).ok()?;
        rx.await.ok()
    }

    /// `None` if the thread doesn't exist, can't be loaded, or the host is stopping.
    pub async fn subscribe_thread(
        &self,
        thread_id: ThreadId,
        since: Option<Seq>,
    ) -> Option<ThreadSubscription> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(HostMsg::SubscribeThread {
                thread_id,
                since,
                reply,
            })
            .ok()?;
        rx.await.ok()
    }

    pub fn thread_status(&self, thread_id: ThreadId, status: ThreadStatus) {
        let _ = self.tx.send(HostMsg::ThreadStatus { thread_id, status });
    }

    pub fn thread_idle(&self, thread_id: ThreadId, generation: u64) {
        let _ = self.tx.send(HostMsg::ThreadIdle {
            thread_id,
            generation,
        });
    }

    #[cfg(test)]
    pub fn test_channel() -> (Self, mpsc::UnboundedReceiver<HostMsg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }
}

/// A running host. Clients talk to it only through `Connection`s, in the protocol's own
/// messages. Dropping it stops the host without waiting; `shutdown` waits.
pub struct Host {
    sender: HostSender,
    identity: Arc<Identity>,
    runtime: runtime::Handle,
    stopped: Option<oneshot::Receiver<()>>,
}

impl Host {
    /// Opens the store, ends the sessions an unclean stop left open, loads projects and
    /// threads, and starts the host actor on its own thread and tokio runtime. Nothing restarts
    /// on its own: a thread's next message starts a session that resumes the harness's.
    pub fn start(config: HostConfig) -> Result<Self, HostError> {
        let store = Store::open(&config.db_file)?;
        let ended = store.end_open_sessions(Timestamp::now())?;
        let mut threads = store.threads()?;
        for thread in &mut threads {
            if after_restart(thread, &ended) {
                store.put_thread(thread)?;
            }
        }
        let state = HostState {
            seq: initial_host_seq(),
            projects: store.projects()?,
            threads,
        };
        let (store, store_thread) = StoreHandle::spawn(store).map_err(HostError::Spawn)?;
        let runtime = runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("kune-host-worker")
            .build()
            .map_err(HostError::Runtime)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let sender = HostSender { tx };
        let actor = HostActor {
            harnesses: crate::harness::registry(config.claude_path.as_deref(), config.harnesses),
            worktrees_dir: config.worktrees_dir,
            env: ThreadEnv {
                store: store.clone(),
                host: sender.clone(),
                idle_timeout: THREAD_IDLE_TIMEOUT,
            },
            store,
            log: HostLog::new(state),
            threads: HashMap::new(),
            next_generation: 0,
            rx,
        };
        let handle = runtime.handle().clone();
        let (stopped_tx, stopped_rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("kune-host".into())
            .spawn(move || {
                run(runtime, actor);
                if store_thread.join().is_err() {
                    tracing::error!("store thread panicked");
                }
                tracing::info!("host stopped");
                let _ = stopped_tx.send(());
            })
            .map_err(HostError::Spawn)?;
        Ok(Self {
            sender,
            identity: Arc::new(config.identity),
            runtime: handle,
            stopped: Some(stopped_rx),
        })
    }

    /// Opens a new in-process connection. The client must send `Hello` first.
    pub fn connect(&self) -> Connection {
        let (connection, client) = Connection::pair();
        self.runtime.spawn(connection::serve(
            client,
            self.sender.clone(),
            self.identity.clone(),
        ));
        connection
    }

    /// Stops every thread and connection, closes the database, and waits for the host thread
    /// to exit. Open connections see their `rx` close. Works on any executor.
    pub async fn shutdown(mut self) {
        let _ = self.sender.tx.send(HostMsg::Shutdown);
        if let Some(stopped) = self.stopped.take()
            && stopped.await.is_err()
        {
            tracing::error!("host thread panicked");
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.sender.tx.send(HostMsg::Shutdown);
    }
}

/// Returns once the actor and every task have stopped, so all `StoreHandle`s are dropped.
fn run(runtime: Runtime, actor: HostActor) {
    tracing::info!("host started");
    runtime.block_on(actor.run());
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
}

/// The host stream isn't persisted and restarts with each run. Starting from the current time
/// in microseconds puts every run's `Seq`s above the last run's, so an old client's `since`
/// never matches and it gets a snapshot.
fn initial_host_seq() -> Seq {
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_micros() as u64);
    Seq(micros)
}

/// Nothing is running right after a start, so a thread that was running, or had a session
/// cut off (`ended`), goes back to `Idle`. Returns whether it changed.
fn after_restart(thread: &mut Thread, ended: &[ThreadId]) -> bool {
    let running = matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::AwaitingApproval
    );
    if thread.status == ThreadStatus::Idle || !(running || ended.contains(&thread.id)) {
        return false;
    }
    thread.status = ThreadStatus::Idle;
    true
}

/// The host stream: state, a short in-memory buffer for reconnects, and live subscribers.
struct HostLog {
    state: HostState,
    recent: VecDeque<(Seq, HostEvent)>,
    events: broadcast::Sender<(Seq, HostEvent)>,
}

impl HostLog {
    fn new(state: HostState) -> Self {
        Self {
            state,
            recent: VecDeque::with_capacity(RECENT_HOST_EVENTS),
            events: broadcast::channel(HOST_EVENT_BUFFER).0,
        }
    }

    /// Callers persist the change first.
    fn emit(&mut self, event: HostEvent) {
        let seq = self.state.seq.next();
        self.state.apply(seq, &event).expect("seq is the next one");
        if self.recent.len() == RECENT_HOST_EVENTS {
            self.recent.pop_front();
        }
        self.recent.push_back((seq, event.clone()));
        let _ = self.events.send((seq, event));
    }

    fn subscribe(&self, since: Option<Seq>) -> HostSubscription {
        let events = self.events.subscribe();
        let seq = self.state.seq;
        let start = match since {
            Some(since) if since == seq => Start::Replay(Vec::new()),
            Some(since)
                if since < seq
                    && self
                        .recent
                        .front()
                        .is_some_and(|(first, _)| *first <= since.next()) =>
            {
                Start::Replay(
                    self.recent
                        .iter()
                        .filter(|(s, _)| *s > since)
                        .cloned()
                        .collect(),
                )
            }
            _ => Start::Snapshot(self.state.clone()),
        };
        HostSubscription { start, events }
    }

    fn project(&self, project_id: ProjectId) -> Result<&Project, ProtocolError> {
        self.state
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .ok_or_else(|| not_found(format!("project {project_id}")))
    }

    fn thread(&self, thread_id: ThreadId) -> Result<&Thread, ProtocolError> {
        self.state
            .threads
            .iter()
            .find(|t| t.id == thread_id)
            .ok_or_else(|| not_found(format!("thread {thread_id}")))
    }
}

struct HostActor {
    worktrees_dir: PathBuf,
    store: StoreHandle,
    env: ThreadEnv,
    harnesses: Vec<Arc<dyn Harness>>,
    log: HostLog,
    /// Actors of the threads that are active: subscribed to or sent a command.
    threads: HashMap<ThreadId, ThreadHandle>,
    next_generation: u64,
    rx: mpsc::UnboundedReceiver<HostMsg>,
}

impl HostActor {
    async fn run(mut self) {
        while let Some(msg) = self.rx.recv().await {
            match msg {
                HostMsg::Request { command, reply } => match thread_command(command) {
                    Ok((thread_id, command)) => self.route(thread_id, command, reply),
                    Err(command) => {
                        let _ = reply.send(self.handle(command).await);
                    }
                },
                HostMsg::SubscribeHost { since, reply } => {
                    let _ = reply.send(self.log.subscribe(since));
                }
                HostMsg::SubscribeThread {
                    thread_id,
                    since,
                    reply,
                } => self.subscribe_thread(thread_id, since, reply),
                HostMsg::ThreadStatus { thread_id, status } => {
                    self.thread_status(thread_id, status).await
                }
                HostMsg::ThreadIdle {
                    thread_id,
                    generation,
                } => {
                    if self
                        .threads
                        .get(&thread_id)
                        .is_some_and(|t| t.generation() == generation)
                    {
                        self.threads.remove(&thread_id);
                    }
                }
                HostMsg::Shutdown => break,
            }
        }
        let stopping: Vec<_> = self.threads.drain().map(|(_, t)| t.close()).collect();
        for task in stopping {
            let _ = task.await;
        }
    }

    async fn handle(&mut self, command: Command) -> Result<Reply, ProtocolError> {
        match command {
            Command::CreateProject { root, name } => self.create_project(root, name).await,
            Command::RemoveProject { project_id } => self.remove_project(project_id).await,
            Command::CreateThread {
                project_id,
                harness,
                title,
                worktree,
            } => {
                self.create_thread(project_id, harness, title, worktree)
                    .await
            }
            Command::RenameThread { thread_id, title } => {
                let title = title.trim().to_owned();
                if title.is_empty() {
                    return Err(invalid_request("title is empty"));
                }
                self.update_thread(thread_id, |t| t.title = title).await
            }
            Command::ArchiveThread {
                thread_id,
                archived,
            } => self.archive_thread(thread_id, archived).await,
            Command::ListHarnesses => Ok(Reply::Harnesses {
                harnesses: self.harnesses.iter().map(|h| h.info()).collect(),
            }),
            Command::SendMessage { .. }
            | Command::Interrupt { .. }
            | Command::StopThread { .. }
            | Command::ResolveApproval { .. } => unreachable!("routed to the thread actor"),
            Command::Unknown => Err(ProtocolError::new(
                ErrorCode::Unsupported,
                "unknown command",
            )),
        }
    }

    async fn create_project(
        &mut self,
        root: HostPath,
        name: Option<String>,
    ) -> Result<Reply, ProtocolError> {
        if !Path::new(root.as_str()).is_dir() {
            return Err(invalid_request(format!("{root} is not a directory")));
        }
        let toplevel =
            git::toplevel(Path::new(root.as_str()))
                .await
                .map_err(|error| match error {
                    GitError::Failed { .. } => {
                        invalid_request(format!("{root} is not a git repository"))
                    }
                    error => git_error(error),
                })?;
        let root = HostPath::from(toplevel.to_string_lossy().into_owned());
        if self.log.state.projects.iter().any(|p| p.root == root) {
            return Err(ProtocolError::new(
                ErrorCode::InvalidState,
                format!("{root} is already a project"),
            ));
        }
        let name = name
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .or_else(|| {
                toplevel
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| root.to_string());
        let project = Project {
            id: ProjectId::generate(),
            name,
            root,
            created_at: Timestamp::now(),
        };
        let stored = project.clone();
        self.persist(move |s| s.put_project(&stored)).await?;
        self.log.emit(HostEvent::ProjectAdded(project.clone()));
        Ok(Reply::Project { project })
    }

    async fn remove_project(&mut self, project_id: ProjectId) -> Result<Reply, ProtocolError> {
        let repo = PathBuf::from(self.log.project(project_id)?.root.as_str());
        let threads: Vec<Thread> = self
            .log
            .state
            .threads
            .iter()
            .filter(|t| t.project_id == project_id)
            .cloned()
            .collect();
        for thread in &threads {
            if let Some(handle) = self.threads.remove(&thread.id) {
                handle.stop().await;
            }
        }
        // Best effort: removing the project shouldn't fail on one worktree, and a worktree git
        // refuses to remove has uncommitted work, which stays on disk.
        for thread in threads.iter().filter(|t| !t.archived) {
            let Some(worktree) = &thread.worktree else {
                continue;
            };
            if let Err(error) = git::remove_worktree(&repo, Path::new(worktree.path.as_str())).await
            {
                tracing::warn!(thread_id = ?thread.id, %error, "failed to remove worktree");
            }
        }
        let _ = std::fs::remove_dir(self.worktrees_dir.join(project_id.to_string()));
        self.persist(move |s| s.delete_project(project_id)).await?;
        self.log.emit(HostEvent::ProjectRemoved { project_id });
        Ok(Reply::Ok)
    }

    async fn create_thread(
        &mut self,
        project_id: ProjectId,
        harness: HarnessId,
        title: Option<String>,
        worktree: bool,
    ) -> Result<Reply, ProtocolError> {
        let repo = PathBuf::from(self.log.project(project_id)?.root.as_str());
        if !self.harnesses.iter().any(|h| h.info().id == harness) {
            return Err(invalid_request(format!("unknown harness {harness}")));
        }
        let id = ThreadId::generate();
        let worktree = if worktree {
            let path = self
                .worktrees_dir
                .join(project_id.to_string())
                .join(id.to_string());
            let branch = branch_name(id);
            git::add_worktree(&repo, &path, &branch)
                .await
                .map_err(git_error)?;
            Some(Worktree {
                path: HostPath::from(path.to_string_lossy().into_owned()),
                branch,
            })
        } else {
            None
        };
        let now = Timestamp::now();
        let thread = Thread {
            id,
            project_id,
            title: title
                .map(|title| title.trim().to_owned())
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| DEFAULT_THREAD_TITLE.to_owned()),
            harness,
            worktree,
            status: ThreadStatus::Idle,
            archived: false,
            created_at: now,
            updated_at: now,
        };
        let stored = thread.clone();
        if let Err(error) = self.persist(move |s| s.put_thread(&stored)).await {
            if let Some(worktree) = &thread.worktree {
                let _ = git::remove_worktree(&repo, Path::new(worktree.path.as_str())).await;
            }
            return Err(error);
        }
        self.log.emit(HostEvent::ThreadCreated(thread.clone()));
        Ok(Reply::Thread { thread })
    }

    /// Archiving stops the thread's actor (and its session), then removes the thread's worktree
    /// and keeps its branch; unarchiving checks the
    /// branch out again at the same path. If git refuses (e.g. uncommitted changes), nothing
    /// changes.
    async fn archive_thread(
        &mut self,
        thread_id: ThreadId,
        archived: bool,
    ) -> Result<Reply, ProtocolError> {
        let thread = self.log.thread(thread_id)?.clone();
        if thread.archived == archived {
            return Ok(Reply::Thread { thread });
        }
        if let Some(actor) = self.threads.remove(&thread_id) {
            actor.stop().await;
        }
        if let Some(worktree) = &thread.worktree {
            let repo = PathBuf::from(self.log.project(thread.project_id)?.root.as_str());
            let path = Path::new(worktree.path.as_str());
            let result = if archived {
                git::remove_worktree(&repo, path).await
            } else {
                git::restore_worktree(&repo, path, &worktree.branch).await
            };
            result.map_err(git_error)?;
        }
        self.update_thread(thread_id, |t| t.archived = archived)
            .await
    }

    async fn update_thread(
        &mut self,
        thread_id: ThreadId,
        change: impl FnOnce(&mut Thread),
    ) -> Result<Reply, ProtocolError> {
        let mut thread = self.log.thread(thread_id)?.clone();
        change(&mut thread);
        thread.updated_at = Timestamp::now();
        let stored = thread.clone();
        self.persist(move |s| s.put_thread(&stored)).await?;
        self.log.emit(HostEvent::ThreadUpdated(thread.clone()));
        Ok(Reply::Thread { thread })
    }

    fn subscribe_thread(
        &mut self,
        thread_id: ThreadId,
        since: Option<Seq>,
        reply: oneshot::Sender<ThreadSubscription>,
    ) {
        if self.log.thread(thread_id).is_err() {
            tracing::debug!(?thread_id, "subscribe to unknown thread");
            return;
        }
        if let Some(actor) = self.thread_actor(thread_id) {
            actor.subscribe(since, reply);
        }
    }

    /// Hands a thread command to the thread's actor, starting it if needed. The actor replies
    /// directly, so a slow command doesn't hold up the host.
    fn route(
        &mut self,
        thread_id: ThreadId,
        command: ThreadCommand,
        reply: oneshot::Sender<Result<Reply, ProtocolError>>,
    ) {
        let thread = match self.log.thread(thread_id) {
            Ok(thread) => thread,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        if thread.archived && matches!(command, ThreadCommand::SendMessage { .. }) {
            let error = ProtocolError::new(ErrorCode::InvalidState, "the thread is archived");
            let _ = reply.send(Err(error));
            return;
        }
        if let Some(actor) = self.thread_actor(thread_id) {
            actor.command(command, reply);
        }
    }

    /// The thread's actor, started (or restarted, if it has stopped) on demand. `None` if the
    /// thread doesn't exist.
    fn thread_actor(&mut self, thread_id: ThreadId) -> Option<&ThreadHandle> {
        if self.threads.get(&thread_id).is_some_and(|t| t.is_stopped()) {
            self.threads.remove(&thread_id);
        }
        if !self.threads.contains_key(&thread_id) {
            let spec = self.thread_spec(thread_id)?;
            self.next_generation += 1;
            let actor = ThreadHandle::spawn(spec, self.next_generation, self.env.clone());
            self.threads.insert(thread_id, actor);
        }
        self.threads.get(&thread_id)
    }

    fn thread_spec(&self, thread_id: ThreadId) -> Option<ThreadSpec> {
        let thread = self.log.thread(thread_id).ok()?;
        let project = self.log.project(thread.project_id).ok()?;
        let cwd = match &thread.worktree {
            Some(worktree) => PathBuf::from(worktree.path.as_str()),
            None => PathBuf::from(project.root.as_str()),
        };
        Some(ThreadSpec {
            thread_id,
            status: thread.status,
            harness_id: thread.harness.clone(),
            harness: self
                .harnesses
                .iter()
                .find(|h| h.info().id == thread.harness)
                .cloned(),
            cwd,
        })
    }

    async fn thread_status(&mut self, thread_id: ThreadId, status: ThreadStatus) {
        let Ok(thread) = self.log.thread(thread_id) else {
            return;
        };
        if thread.status == status {
            return;
        }
        if let Err(error) = self.update_thread(thread_id, |t| t.status = status).await {
            tracing::warn!(?thread_id, %error, "failed to update thread status");
        }
    }

    async fn persist(
        &self,
        f: impl FnOnce(&mut Store) -> Result<(), StoreError> + Send + 'static,
    ) -> Result<(), ProtocolError> {
        self.store.call(f).await.map_err(|error| {
            tracing::error!(%error, "store write failed");
            ProtocolError::new(ErrorCode::Internal, "failed to save")
        })
    }
}

/// Splits off the commands a thread's actor handles; the host handles the rest itself.
fn thread_command(command: Command) -> Result<(ThreadId, ThreadCommand), Command> {
    Ok(match command {
        Command::SendMessage { thread_id, content } => {
            (thread_id, ThreadCommand::SendMessage { content })
        }
        Command::Interrupt { thread_id } => (thread_id, ThreadCommand::Interrupt),
        Command::StopThread { thread_id } => (thread_id, ThreadCommand::Stop),
        Command::ResolveApproval {
            thread_id,
            approval_id,
            decision,
        } => (
            thread_id,
            ThreadCommand::ResolveApproval {
                approval_id,
                decision,
            },
        ),
        command => return Err(command),
    })
}

/// `kune/<short-id>`, from the random end of the UUIDv7; its start is a timestamp, which
/// threads created close together share.
fn branch_name(thread_id: ThreadId) -> String {
    let id = thread_id.to_string();
    format!("kune/{}", &id[id.len() - 8..])
}

fn git_error(error: GitError) -> ProtocolError {
    match error {
        GitError::Failed { stderr, .. } => {
            ProtocolError::new(ErrorCode::InvalidState, format!("git: {stderr}"))
        }
        GitError::Spawn(error) => {
            tracing::error!(%error, "failed to run git");
            ProtocolError::new(ErrorCode::Internal, "failed to run git")
        }
    }
}

fn host_stopped() -> ProtocolError {
    ProtocolError::new(ErrorCode::Internal, "host stopped")
}

fn not_found(what: String) -> ProtocolError {
    ProtocolError::new(ErrorCode::NotFound, format!("{what} not found"))
}

fn invalid_request(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::InvalidRequest, message)
}
