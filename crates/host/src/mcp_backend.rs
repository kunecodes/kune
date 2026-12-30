use std::{collections::HashSet, path::PathBuf, sync::Arc, time::Duration};

use computer_use::{Action, Open, Opened, Report, Screenshot, Window};
use identity::Identity;
use mcp::{ApprovalAsk, Backend, Device, McpFuture, NewThread, Origin, SecretAsk, ShownImage};
use protocol::{
    ActionRequest, ApprovalDecision, Command, ContentBlock, EndReason, FileRoot, HarnessId,
    HostEvent, HostState, RunConfig, SecretRequest, Seq, SessionId, Thread, ThreadEvent, ThreadId,
    ThreadState, ThreadStatus, Timestamp,
};
use tokio::sync::broadcast::error::RecvError;

use crate::{
    HostError,
    commands::{self, Checkout, NewThread as CreateThread},
    computer::{self, Hands, Permission},
    files, images,
    shared::Shared,
    thread::{Ask, ThreadHandle},
};

// How many agent-started threads deep delegation goes: 1 lets the user's own threads start
// others, and those start nothing, so agents can't fan out without end.
const MAX_DEPTH: usize = 1;
// Under `mcp::TOOL_TIMEOUT`, so the question is withdrawn before the agent gives up on the call.
const APPROVAL_WAIT: Duration = Duration::from_secs(570);
const NO_ANSWER: &str = "The user didn't answer in time.";
const DECLINED: &str = "The user declined.";
const STOPPING: &str = "Kune's host is stopping.";
// Of a prompt or message, on the approval card.
const DETAIL_CHARS: usize = 600;
const TITLE_CHARS: usize = 60;

// The host as Kune's MCP tools see it.
#[derive(Clone)]
pub(crate) struct McpBackend {
    identity: Arc<Identity>,
    core: Shared,
}

impl McpBackend {
    pub fn new(identity: Arc<Identity>, core: Shared) -> Self {
        Self { identity, core }
    }

    async fn threads(&self) -> Result<Vec<Thread>, String> {
        (self.core.with(|core| core.state.threads.clone()).await).map_err(|_| STOPPING.into())
    }

    // The calling thread, if its agent may start or message other threads.
    async fn delegator(&self, origin: Origin) -> Result<(Thread, Vec<Thread>), String> {
        let threads = self.threads().await?;
        let caller = (threads.iter())
            .find(|thread| thread.id == origin.thread_id)
            .ok_or("This thread no longer exists.")?
            .clone();
        if depth(&threads, &caller) >= MAX_DEPTH {
            return Err(
                "Another agent started this thread, so it can't start or message threads itself."
                    .into(),
            );
        }
        Ok((caller, threads))
    }

    // On the caller's approval card, unless its access lets it go ahead (see `ThreadHandle::ask`).
    async fn approve(
        &self,
        origin: Origin,
        tool: &'static str,
        title: String,
        detail: Option<String>,
    ) -> Result<(), String> {
        let ask = Ask {
            session_id: origin.session_id,
            tool,
            title,
            detail,
            action: None,
            computer_use: false,
        };
        self.ask(origin, ask).await
    }

    async fn ask(&self, origin: Origin, ask: Ask) -> Result<(), String> {
        let owner = (self.core.owner(origin.thread_id).await).map_err(|e| e.to_string())?;
        match tokio::time::timeout(APPROVAL_WAIT, owner.ask(ask)).await {
            Err(_) => Err(NO_ANSWER.into()),
            Ok(Err(error)) => Err(error.to_string()),
            Ok(Ok(ApprovalDecision::Allow | ApprovalDecision::AllowForSession)) => Ok(()),
            Ok(Ok(_)) => Err(DECLINED.into()),
        }
    }

    async fn secret(&self, origin: Origin, secret: SecretAsk) -> Result<PathBuf, String> {
        let folder = self.folder(origin.thread_id).await?;
        let secrets = (self.core.with(|core| core.secrets.clone()).await).map_err(|_| STOPPING)?;
        if secrets.is_inside(&folder) {
            return Err(
                "Kune keeps secrets outside the project, but this project's folder contains Kune's own data folder."
                    .into(),
            );
        }
        let owner = (self.core.owner(origin.thread_id).await).map_err(|e| e.to_string())?;
        let ask = Ask {
            session_id: origin.session_id,
            tool: "request_secret",
            title: clip(&secret.label, TITLE_CHARS),
            detail: Some(clip(&secret.reason, DETAIL_CHARS)),
            action: None,
            computer_use: false,
        };
        let request = SecretRequest {
            placeholder: secret.placeholder.map(|text| clip(&text, TITLE_CHARS)),
        };
        match tokio::time::timeout(APPROVAL_WAIT, owner.ask_secret(ask, request)).await {
            Err(_) => Err(NO_ANSWER.into()),
            Ok(Err(error)) => Err(error.to_string()),
            Ok(Ok(path)) => path.ok_or_else(|| DECLINED.into()),
        }
    }

    async fn send(&self, thread_id: ThreadId, text: String) -> Result<(), HostError> {
        let command = Command::SendMessage {
            thread_id,
            content: vec![ContentBlock::Text { text }],
            message_id: None,
            steer: false,
            suggest: false,
        };
        commands::handle(&self.core, command).await.map(|_| ())
    }

    async fn start(&self, origin: Origin, new: NewThread) -> Result<Thread, String> {
        let (caller, _) = self.delegator(origin).await?;
        let harness = new.harness.clone();
        let harness_name = (self
            .core
            .with(move |core| core.harness_info(&harness))
            .await)
            .map_err(|_| STOPPING)?
            .map_or_else(|| new.harness.to_string(), |info| info.name);
        let title = (new.title.as_deref().map(str::trim))
            .filter(|title| !title.is_empty())
            .map_or_else(|| first_line(&new.prompt), str::to_owned);
        let mut detail = clip(new.prompt.trim(), DETAIL_CHARS);
        if let Some(model) = &new.model {
            detail.push_str(&format!("\n\nModel: {model}"));
        }
        if let Some(effort) = new.effort {
            let gap = if new.model.is_some() { "\n" } else { "\n\n" };
            detail.push_str(&format!("{gap}Effort: {}", effort.as_str()));
        }
        if new.worktree {
            detail.push_str("\n\nIn a new worktree");
        }
        let ask_title = format!("Start a {harness_name} thread: {title}");
        self.approve(origin, "start_thread", ask_title, Some(detail))
            .await?;
        // As careful as the thread that started it: the user chose that access for its work.
        let config = RunConfig {
            model: new.model,
            effort: new.effort,
            access: caller.config.access,
            ..RunConfig::default()
        };
        // What it's asked about is in the caller's folder, with its uncommitted changes.
        let checkout = match (new.worktree, caller.worktree) {
            (true, tree) => Checkout::New {
                options: None,
                from: tree.map(|tree| tree.path.as_path().to_owned()),
            },
            (false, Some(tree)) => Checkout::Shared(tree),
            (false, None) => Checkout::Project,
        };
        let create = CreateThread {
            thread_id: None,
            project_id: caller.project_id,
            harness: new.harness,
            title: Some(title),
            checkout,
            config,
            parent: Some(caller.id),
            forked_from: None,
        };
        let thread =
            (commands::create_thread(&self.core, create).await).map_err(|e| e.to_string())?;
        if let Err(error) = self.send(thread.id, new.prompt).await {
            return Err(format!(
                "Started thread {} but couldn't send it the prompt: {error}",
                thread.id
            ));
        }
        let threads = self.threads().await?;
        Ok((threads.into_iter())
            .find(|t| t.id == thread.id)
            .unwrap_or(thread))
    }

    async fn message(
        &self,
        origin: Origin,
        thread_id: ThreadId,
        text: String,
    ) -> Result<(), String> {
        let (caller, threads) = self.delegator(origin).await?;
        let target = (threads.iter())
            .find(|thread| thread.id == thread_id)
            .ok_or_else(|| format!("No thread {thread_id} on this device."))?;
        if target.id == caller.id {
            return Err("That's this thread.".into());
        }
        if working(target.status) {
            return Err(busy(target));
        }
        // A thread this one started was approved when it was.
        if target.parent != Some(caller.id) {
            let title = format!("Message {}", target.title);
            let detail = clip(text.trim(), DETAIL_CHARS);
            self.approve(origin, "send_message", title, Some(detail))
                .await?;
        }
        match self.send(thread_id, text).await {
            Err(HostError::InvalidState(_)) => Err(busy(target)),
            other => other.map_err(|e| e.to_string()),
        }
    }

    // The user approved the thread when it started, so stopping it doesn't ask.
    async fn interrupt(&self, origin: Origin, thread_id: ThreadId) -> Result<bool, String> {
        let target = self.thread_record(thread_id).await?;
        if target.parent != Some(origin.thread_id) {
            return Err(format!(
                "You didn't start {}: only threads you started can be stopped.",
                target.title
            ));
        }
        if !working(target.status) {
            return Ok(false);
        }
        match commands::handle(
            &self.core,
            Command::Interrupt {
                thread_id,
                take_back: false,
            },
        )
        .await
        {
            Ok(_) => Ok(true),
            // Its turn may have ended in the meantime.
            Err(HostError::InvalidState(_))
                if !working(self.thread_record(thread_id).await?.status) =>
            {
                Ok(false)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    // From the folder the thread runs in and nowhere else: a remote device may be looking.
    async fn show(&self, origin: Origin, path: String) -> Result<ShownImage, String> {
        let root = self.folder(origin.thread_id).await?;
        let attachments =
            (self.core.with(|core| core.attachments_dir.clone()).await).map_err(|_| STOPPING)?;
        tokio::task::spawn_blocking(move || images::show(&attachments, &root, &path))
            .await
            .map_err(|_| "Couldn't read the image.")?
    }

    // What to use apps with, once the user lets the thread. They're asked on its first call, whatever
    // that is, as titles already say what they're reading or writing.
    async fn hands(&self, origin: Origin, tool: &'static str) -> Result<Hands, String> {
        let declined =
            || format!("{DECLINED} Do without their apps, and don't ask again unless they say so.");
        let hands = self.core.computer.hands(origin.thread_id).await?;
        match hands.permission() {
            Permission::Allowed => return Ok(hands),
            Permission::Declined => return Err(declined()),
            Permission::Unasked => {}
        }
        let detail = match hands.may_type() {
            true => {
                "It can see your open windows, and click, write and use the keyboard in them, \
                 with a cursor of its own. To type, it brings the app to the front once you \
                 pause, and then you're back where you were."
            }
            false => {
                "It can see your open windows, and click and fill in fields in them, with a cursor \
                 of its own."
            }
        };
        let ask = Ask {
            session_id: origin.session_id,
            tool,
            title: "Let this thread use your apps?".into(),
            detail: Some(detail.into()),
            action: Some(ActionRequest {
                label: "Allow".into(),
                details: Vec::new(),
                warning: None,
            }),
            computer_use: true,
        };
        match self.ask(origin, ask).await {
            Ok(()) => {
                hands.answer(Permission::Allowed);
                Ok(hands)
            }
            Err(error) if error == DECLINED => {
                hands.answer(Permission::Declined);
                Err(declined())
            }
            Err(error) => Err(error),
        }
    }

    async fn window(
        &self,
        origin: Origin,
        tool: &'static str,
        id: u32,
    ) -> Result<(Hands, Window), String> {
        let hands = self.hands(origin, tool).await?;
        let window = (hands.run(|agent| agent.windows()).await?.into_iter())
            .find(|window| window.id == id)
            .ok_or_else(|| computer::told(computer_use::Error::NoWindow(id)))?;
        Ok((hands, window))
    }

    // Where the thread runs: its worktree or its project's folder.
    async fn folder(&self, thread_id: ThreadId) -> Result<PathBuf, String> {
        let thread = self.thread_record(thread_id).await?;
        let root = FileRoot {
            project_id: thread.project_id,
            thread_id: Some(thread.id),
        };
        (files::root(&self.core, root).await).map_err(|e| e.to_string())
    }

    async fn thread_record(&self, thread_id: ThreadId) -> Result<Thread, String> {
        (self.threads().await?.into_iter())
            .find(|thread| thread.id == thread_id)
            .ok_or_else(|| format!("No thread {thread_id} on this device."))
    }
}

// Waiting for the user is still mid-turn: the answer comes after.
fn working(status: ThreadStatus) -> bool {
    matches!(
        status,
        ThreadStatus::Running | ThreadStatus::AwaitingApproval
    )
}

fn busy(thread: &Thread) -> String {
    format!(
        "{} is still working: wait_thread for it first.",
        thread.title
    )
}

// How many agents started the chain that led to it.
fn depth(threads: &[Thread], thread: &Thread) -> usize {
    let mut depth = 0;
    let mut parent = thread.parent;
    while let Some(id) = parent {
        depth += 1;
        if depth > MAX_DEPTH {
            break;
        }
        parent = (threads.iter().find(|t| t.id == id)).and_then(|t| t.parent);
    }
    depth
}

fn first_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty());
    clip(line.unwrap_or_default(), TITLE_CHARS)
}

fn clip(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

enum Source {
    Owner(ThreadHandle),
    Stored(Box<ThreadState>),
}

impl Backend for McpBackend {
    fn device(&self) -> Device {
        Device {
            id: self.identity.id(),
            name: self.identity.name().to_owned(),
        }
    }

    fn state(&self) -> McpFuture<Option<HostState>> {
        let core = self.core.clone();
        Box::pin(async move { core.with(|core| core.snapshot()).await.ok() })
    }

    fn harnesses_off(&self) -> McpFuture<HashSet<HarnessId>> {
        let core = self.core.clone();
        Box::pin(
            async move { (core.with(|core| core.harnesses_off.clone()).await).unwrap_or_default() },
        )
    }

    // Reading doesn't start an owner: one that's running has the live state, otherwise the
    // stored events are all there is.
    fn thread(&self, thread_id: ThreadId) -> McpFuture<Option<ThreadState>> {
        let core = self.core.clone();
        Box::pin(async move {
            let source = core
                .with(move |core| {
                    if !core
                        .state
                        .threads
                        .iter()
                        .any(|thread| thread.id == thread_id)
                    {
                        return None;
                    }
                    if let Some(owner) = core.started_owner(thread_id) {
                        return Some(Source::Owner(owner));
                    }
                    match core.store.thread_state(thread_id) {
                        Ok(state) => Some(Source::Stored(Box::new(state))),
                        Err(error) => {
                            tracing::error!(%thread_id, %error, "couldn't read a thread for MCP");
                            None
                        }
                    }
                })
                .await
                .ok()??;
            match source {
                Source::Owner(owner) => owner.state().await.ok(),
                Source::Stored(state) => Some(end_stale_sessions(*state)),
            }
        })
    }

    fn start_thread(&self, origin: Origin, new: NewThread) -> McpFuture<Result<Thread, String>> {
        let this = self.clone();
        Box::pin(async move { this.start(origin, new).await })
    }

    fn send_message(
        &self,
        origin: Origin,
        thread_id: ThreadId,
        text: String,
    ) -> McpFuture<Result<(), String>> {
        let this = self.clone();
        Box::pin(async move { this.message(origin, thread_id, text).await })
    }

    fn stop_thread(&self, origin: Origin, thread_id: ThreadId) -> McpFuture<Result<bool, String>> {
        let this = self.clone();
        Box::pin(async move { this.interrupt(origin, thread_id).await })
    }

    fn show_image(&self, origin: Origin, path: String) -> McpFuture<Result<ShownImage, String>> {
        let this = self.clone();
        Box::pin(async move { this.show(origin, path).await })
    }

    fn request_secret(
        &self,
        origin: Origin,
        secret: SecretAsk,
    ) -> McpFuture<Result<PathBuf, String>> {
        let this = self.clone();
        Box::pin(async move { this.secret(origin, secret).await })
    }

    fn request_approval(&self, origin: Origin, ask: ApprovalAsk) -> McpFuture<Result<(), String>> {
        let this = self.clone();
        let ask = Ask {
            session_id: origin.session_id,
            tool: "request_approval",
            title: ask.title,
            detail: Some(ask.reason),
            action: Some(ask.action),
            computer_use: false,
        };
        Box::pin(async move { this.ask(origin, ask).await })
    }

    fn uses_computer(&self) -> bool {
        self.core.computer.is_on()
    }

    fn list_windows(&self, origin: Origin) -> McpFuture<Result<Vec<Window>, String>> {
        let this = self.clone();
        Box::pin(async move {
            let hands = this.hands(origin, "list_windows").await?;
            hands.run(|agent| agent.windows()).await
        })
    }

    fn open_app(&self, origin: Origin, what: Open) -> McpFuture<Result<Opened, String>> {
        let this = self.clone();
        Box::pin(async move {
            let hands = this.hands(origin, "open_app").await?;
            hands.run(move |agent| agent.open(what)).await
        })
    }

    fn read_window(
        &self,
        origin: Origin,
        window: u32,
    ) -> McpFuture<Result<(Window, String), String>> {
        let this = self.clone();
        Box::pin(async move {
            let (hands, window) = this.window(origin, "read_window", window).await?;
            let id = window.id;
            let outline = hands.run(move |agent| agent.read(id)).await?;
            Ok((window, outline))
        })
    }

    fn screenshot_window(
        &self,
        origin: Origin,
        window: u32,
    ) -> McpFuture<Result<(Window, Screenshot), String>> {
        let this = self.clone();
        Box::pin(async move {
            let (hands, window) = this.window(origin, "screenshot_window", window).await?;
            let id = window.id;
            let screenshot = hands.run(move |agent| agent.screenshot(id)).await?;
            Ok((window, screenshot))
        })
    }

    fn use_window(
        &self,
        origin: Origin,
        actions: Vec<Action>,
    ) -> McpFuture<Result<Report, String>> {
        let this = self.clone();
        Box::pin(async move {
            let hands = this.hands(origin, "use_window").await?;
            let types =
                |action: &Action| matches!(action, Action::Type { .. } | Action::Press { .. });
            if actions.iter().any(types) && !hands.may_type() {
                return Err(computer::NO_KEYS.into());
            }
            hands.run(move |agent| agent.act(actions)).await
        })
    }

    // On the host's events: done when the turn ends, not while it waits for the user.
    fn settle(&self, thread_id: ThreadId, timeout: Duration) -> McpFuture<()> {
        let core = self.core.clone();
        Box::pin(async move {
            let running = move |core: &mut crate::shared::Core| {
                (core.state.threads.iter()).any(|t| t.id == thread_id && working(t.status))
            };
            let Ok((state, mut events)) = core.with(|core| core.subscribe()).await else {
                return;
            };
            if !(state.threads.iter()).any(|t| t.id == thread_id && working(t.status)) {
                return;
            }
            let wait = async {
                loop {
                    match events.recv().await {
                        Ok(HostEvent::ThreadUpdated(thread)) if thread.id == thread_id => {
                            if !working(thread.status) {
                                return;
                            }
                        }
                        Ok(HostEvent::ThreadRemoved { thread_id: id }) if id == thread_id => {
                            return;
                        }
                        Ok(HostEvent::ProjectRemoved { .. }) | Err(RecvError::Lagged(_)) => {
                            if !core.with(running).await.unwrap_or(false) {
                                return;
                            }
                        }
                        Ok(_) => {}
                        Err(RecvError::Closed) => return,
                    }
                }
            };
            let _ = tokio::time::timeout(timeout, wait).await;
        })
    }
}

// Sessions still open in the log ended with the host that ran them; the owner records that when
// it starts, so a copy read before then says the same.
fn end_stale_sessions(mut state: ThreadState) -> ThreadState {
    let open: Vec<SessionId> = (state.sessions.iter())
        .filter(|session| session.ended_at.is_none())
        .map(|session| session.id)
        .collect();
    for session_id in open {
        let event = ThreadEvent::SessionEnded {
            session_id,
            reason: EndReason::Stopped,
            at: Timestamp::now(),
        };
        let _ = state.apply(Seq(state.seq.0 + 1), &event);
    }
    state
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use protocol::{
        HarnessId, Item, ItemKind, ItemStatus, Project, ProjectId, RunConfig, Session, Thread,
        ThreadStatus,
    };

    use super::*;
    use crate::{Store, WorktreeConfig, WorktreeLocation, shared::Core};

    fn worktrees(dir: &std::path::Path) -> WorktreeConfig {
        WorktreeConfig {
            location: WorktreeLocation::Folder(dir.join("worktrees")),
            options: protocol::WorktreeOptions::default(),
        }
    }

    #[tokio::test]
    async fn reading_a_thread_without_starting_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let project = Project {
            id: ProjectId::generate(),
            name: "kune".into(),
            root: dir.path().into(),
            created_at: Timestamp::now(),
            custom_icon: false,
            secrets: Vec::new(),
        };
        let thread = Thread {
            id: ThreadId::generate(),
            project_id: project.id,
            title: "Fix the relay".into(),
            harness: HarnessId::CODEX,
            worktree: None,
            status: ThreadStatus::Idle,
            archived: false,
            pinned_at: None,
            parent: None,
            unread: false,
            muted: false,
            forked_from: None,
            hidden: None,
            config: RunConfig::default(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        };
        store.put_project(&project).unwrap();
        store.put_thread(&thread).unwrap();
        let session = Session {
            id: SessionId::generate(),
            thread_id: thread.id,
            harness: HarnessId::CODEX,
            harness_session_id: None,
            model: None,
            picked_model: None,
            started_at: Timestamp::now(),
            ended_at: None,
            end_reason: None,
        };
        let item = Item::new(
            session.id,
            None,
            ItemStatus::InProgress,
            ItemKind::AssistantMessage {
                text: "On it".into(),
            },
        );
        store
            .append_thread_event(thread.id, Seq(1), &ThreadEvent::SessionStarted(session))
            .unwrap();
        store
            .append_thread_event(thread.id, Seq(2), &ThreadEvent::ItemStarted(item))
            .unwrap();
        let core = Core::load(
            store,
            Vec::new(),
            dir.path().to_owned(),
            crate::secrets::Secrets::new(
                dir.path().join("secrets"),
                dir.path().join("project-secrets"),
            ),
            worktrees(dir.path()),
            Duration::from_secs(1),
            None,
        )
        .unwrap();
        let shared = Shared::new(core);
        let identity = Arc::new(Identity::load_or_create_in(dir.path()).unwrap());
        let backend = McpBackend::new(identity, shared.clone());

        let state = backend.thread(thread.id).await.unwrap();
        assert_eq!(state.items[0].status, ItemStatus::Interrupted);
        assert!(state.sessions[0].ended_at.is_some());
        let started = shared.with(move |core| core.started_owner(thread.id).is_some());
        assert!(!started.await.unwrap());

        shared.owner(thread.id).await.unwrap();
        let state = backend.thread(thread.id).await.unwrap();
        assert_eq!(state.seq, Seq(3));
        assert_eq!(state.items[0].status, ItemStatus::Interrupted);

        assert!(backend.thread(ThreadId::generate()).await.is_none());
    }

    struct Delegation {
        _dir: tempfile::TempDir,
        _secrets: tempfile::TempDir,
        shared: Shared,
        backend: McpBackend,
        caller: Thread,
        origin: Origin,
    }

    // A thread of the user's with its turn held open, as an agent calling a tool would be.
    async fn delegation() -> Delegation {
        delegation_with(crate::FakeHarness::new().holding()).await
    }

    async fn delegation_with(harness: crate::FakeHarness) -> Delegation {
        let dir = tempfile::tempdir().unwrap();
        let secrets = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let project = Project {
            id: ProjectId::generate(),
            name: "kune".into(),
            root: dir.path().into(),
            created_at: Timestamp::now(),
            custom_icon: false,
            secrets: Vec::new(),
        };
        store.put_project(&project).unwrap();
        let harness: Arc<dyn crate::Harness> = Arc::new(harness);
        let core = Core::load(
            store,
            vec![harness],
            dir.path().to_owned(),
            crate::secrets::Secrets::new(
                secrets.path().join("secrets"),
                secrets.path().join("project-secrets"),
            ),
            worktrees(dir.path()),
            Duration::from_secs(1),
            None,
        )
        .unwrap();
        let shared = Shared::new(core);
        let identity = Arc::new(Identity::load_or_create_in(dir.path()).unwrap());
        let backend = McpBackend::new(identity, shared.clone());
        let create = CreateThread {
            thread_id: None,
            project_id: project.id,
            harness: fake(),
            title: Some("Ship it".into()),
            checkout: Checkout::Project,
            config: RunConfig::default(),
            parent: None,
            forked_from: None,
        };
        let caller = commands::create_thread(&shared, create).await.unwrap();
        backend.send(caller.id, "Go".into()).await.unwrap();
        let session_id = backend.thread(caller.id).await.unwrap().sessions[0].id;
        let origin = Origin {
            thread_id: caller.id,
            session_id,
        };
        Delegation {
            _dir: dir,
            _secrets: secrets,
            shared,
            backend,
            caller,
            origin,
        }
    }

    fn fake() -> HarnessId {
        HarnessId::new("fake")
    }

    fn new(prompt: &str) -> NewThread {
        NewThread {
            harness: fake(),
            model: None,
            effort: None,
            title: None,
            prompt: prompt.into(),
            worktree: false,
        }
    }

    async fn until<T>(mut check: impl AsyncFnMut() -> Option<T>) -> T {
        for _ in 0..500 {
            if let Some(found) = check().await {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out");
    }

    async fn pending(backend: &McpBackend, thread_id: ThreadId) -> protocol::Approval {
        until(async || {
            let state = backend.thread(thread_id).await?;
            state.pending_approvals.first().cloned()
        })
        .await
    }

    async fn answer(d: &Delegation, approval_id: protocol::ApprovalId, decision: ApprovalDecision) {
        let command = Command::ResolveApproval {
            thread_id: d.caller.id,
            approval_id,
            decision,
            answers: Vec::new(),
        };
        commands::handle(&d.shared, command).await.unwrap();
    }

    #[tokio::test]
    async fn a_session_that_vanishes_has_crashed_unless_the_host_is_closing() {
        for closing in [false, true] {
            let harness = crate::FakeHarness::new().holding();
            let sessions = harness.sessions();
            let d = delegation_with(harness).await;
            let id = d.caller.id;
            let owner = d.shared.owner(id).await.unwrap();
            if closing {
                d.shared.close();
            }
            sessions.vanish();
            until(async || match closing {
                true => owner.state().await.err().map(drop),
                false => owner.state().await.unwrap().sessions[0].ended_at.map(drop),
            })
            .await;
            let stored = (d.shared)
                .with(move |core| core.store.thread_state(id))
                .await
                .unwrap()
                .unwrap();
            let reason = &stored.sessions[0].end_reason;
            match closing {
                true => assert_eq!(*reason, None, "left for the next start to end"),
                false => assert!(matches!(reason, Some(EndReason::Crashed { .. }))),
            }
        }
    }

    fn start(d: &Delegation, prompt: &str) -> tokio::task::JoinHandle<Result<Thread, String>> {
        let (backend, origin, new) = (d.backend.clone(), d.origin, new(prompt));
        tokio::spawn(async move { backend.start(origin, new).await })
    }

    #[tokio::test]
    async fn starting_a_thread_asks_the_user() {
        let d = delegation().await;
        let task = start(&d, "Review the diff\nCarefully.");
        let approval = pending(&d.backend, d.caller.id).await;
        assert_eq!(approval.title, "Start a Fake thread: Review the diff");
        assert_eq!(
            approval.detail.as_deref(),
            Some("Review the diff\nCarefully.")
        );
        assert_eq!(
            d.backend.threads().await.unwrap().len(),
            1,
            "nothing before it's allowed"
        );
        answer(&d, approval.id, ApprovalDecision::Allow).await;
        let child = task.await.unwrap().unwrap();
        assert_eq!(child.parent, Some(d.caller.id));
        assert_eq!(child.title, "Review the diff");
        assert_eq!(child.status, ThreadStatus::Running);
        let state = d.backend.thread(d.caller.id).await.unwrap();
        assert!(state.pending_approvals.is_empty());

        let task = start(&d, "Another");
        let approval = pending(&d.backend, d.caller.id).await;
        answer(&d, approval.id, ApprovalDecision::Deny).await;
        assert_eq!(task.await.unwrap().unwrap_err(), "The user declined.");

        let task = start(&d, "Given up on");
        pending(&d.backend, d.caller.id).await;
        task.abort();
        until(async || {
            let state = d.backend.thread(d.caller.id).await?;
            state.pending_approvals.is_empty().then_some(())
        })
        .await;

        let task = start(&d, "For the session");
        let approval = pending(&d.backend, d.caller.id).await;
        answer(&d, approval.id, ApprovalDecision::AllowForSession).await;
        task.await.unwrap().unwrap();
        let again = d.backend.start(d.origin, new("Without asking")).await;
        assert_eq!(again.unwrap().title, "Without asking");
        assert_eq!(d.backend.threads().await.unwrap().len(), 4);
    }

    fn ask_secret(d: &Delegation) -> tokio::task::JoinHandle<Result<PathBuf, String>> {
        let (backend, origin) = (d.backend.clone(), d.origin);
        let secret = SecretAsk {
            label: "Token".into(),
            reason: "To sign in.".into(),
            placeholder: None,
        };
        tokio::spawn(async move { backend.secret(origin, secret).await })
    }

    #[tokio::test]
    async fn a_secret_nobody_answers_is_withdrawn() {
        let d = delegation().await;
        let task = ask_secret(&d);
        pending(&d.backend, d.caller.id).await;
        tokio::time::pause();
        tokio::time::advance(APPROVAL_WAIT).await;
        tokio::time::resume();
        assert_eq!(task.await.unwrap().unwrap_err(), NO_ANSWER);

        until(async || {
            let state = d.backend.thread(d.caller.id).await?;
            state.pending_approvals.is_empty().then_some(())
        })
        .await;
        let task = ask_secret(&d);
        pending(&d.backend, d.caller.id).await;
        task.abort();
        until(async || {
            let state = d.backend.thread(d.caller.id).await?;
            state.pending_approvals.is_empty().then_some(())
        })
        .await;
    }

    #[tokio::test]
    async fn an_agents_own_request_always_asks() {
        let d = delegation().await;
        let config = RunConfig {
            access: Some(protocol::Access::FullAccess),
            ..RunConfig::default()
        };
        let command = Command::SetThreadConfig {
            thread_id: d.caller.id,
            config,
        };
        commands::handle(&d.shared, command).await.unwrap();
        let action = protocol::ActionRequest {
            label: "Drop table".into(),
            details: Vec::new(),
            warning: Some("It can't be recovered.".into()),
        };
        for (decision, expected) in [
            (ApprovalDecision::AllowForSession, Ok(())),
            (ApprovalDecision::Allow, Ok(())),
            (ApprovalDecision::Deny, Err(DECLINED.to_owned())),
        ] {
            let ask = ApprovalAsk {
                title: "Drop the table?".into(),
                reason: "Nothing reads it.".into(),
                action: action.clone(),
            };
            let task = tokio::spawn(d.backend.request_approval(d.origin, ask));
            let approval = pending(&d.backend, d.caller.id).await;
            assert_eq!(approval.title, "Drop the table?");
            assert_eq!(approval.detail.as_deref(), Some("Nothing reads it."));
            assert_eq!(approval.action.as_ref(), Some(&action));
            answer(&d, approval.id, decision).await;
            assert_eq!(task.await.unwrap(), expected);
        }
    }

    #[tokio::test]
    async fn full_access_starts_without_asking() {
        let d = delegation().await;
        let config = RunConfig {
            access: Some(protocol::Access::FullAccess),
            ..RunConfig::default()
        };
        let command = Command::SetThreadConfig {
            thread_id: d.caller.id,
            config,
        };
        commands::handle(&d.shared, command).await.unwrap();
        let child = d.backend.start(d.origin, new("Review")).await.unwrap();
        assert_eq!(child.config.access, Some(protocol::Access::FullAccess));
    }

    #[tokio::test]
    async fn stopping_only_the_threads_it_started() {
        let d = delegation().await;
        let task = start(&d, "Review");
        let approval = pending(&d.backend, d.caller.id).await;
        answer(&d, approval.id, ApprovalDecision::Allow).await;
        let child = task.await.unwrap().unwrap();
        let create = CreateThread {
            thread_id: None,
            project_id: d.caller.project_id,
            harness: fake(),
            title: Some("The user's".into()),
            checkout: Checkout::Project,
            config: RunConfig::default(),
            parent: None,
            forked_from: None,
        };
        let users = commands::create_thread(&d.shared, create).await.unwrap();
        d.backend.send(users.id, "Go".into()).await.unwrap();

        for thread_id in [users.id, d.caller.id] {
            let refused = d.backend.interrupt(d.origin, thread_id).await.unwrap_err();
            assert!(refused.contains("only threads you started"), "{refused}");
            let thread = d.backend.thread_record(thread_id).await.unwrap();
            assert_eq!(thread.status, ThreadStatus::Running);
        }
        let unknown = d.backend.interrupt(d.origin, ThreadId::generate()).await;
        assert!(unknown.unwrap_err().starts_with("No thread"));

        assert_eq!(d.backend.interrupt(d.origin, child.id).await, Ok(true));
        Backend::settle(&d.backend, child.id, Duration::from_secs(5)).await;
        let stopped = d.backend.thread_record(child.id).await.unwrap();
        assert_eq!(stopped.status, ThreadStatus::Idle);
        let state = d.backend.thread(d.caller.id).await.unwrap();
        assert!(state.pending_approvals.is_empty(), "it doesn't ask");
        assert_eq!(d.backend.interrupt(d.origin, child.id).await, Ok(false));

        (d.backend
            .message(d.origin, child.id, "Try again".into())
            .await)
            .unwrap();
    }

    #[tokio::test]
    async fn images_come_from_the_threads_folder_without_asking() {
        let d = delegation().await;
        let folder = d._dir.path();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"/>"#;
        std::fs::write(folder.join("plot.svg"), svg).unwrap();
        let shown = d.backend.show(d.origin, "plot.svg".into()).await.unwrap();
        assert_eq!((shown.width, shown.height), (30, 20));
        assert_eq!(shown.attachment.name, "plot.svg");
        let state = d.backend.thread(d.caller.id).await.unwrap();
        assert!(state.pending_approvals.is_empty());

        let tree = folder.join("worktree");
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(tree.join("tree.svg"), svg).unwrap();
        let (id, path) = (d.caller.id, tree.as_path().into());
        let moved = d.shared.with(move |core| {
            let thread = (core.state.threads.iter_mut()).find(|thread| thread.id == id);
            thread.unwrap().worktree = Some(protocol::Worktree {
                path,
                branch: "tree".into(),
            });
        });
        moved.await.unwrap();
        d.backend.show(d.origin, "tree.svg".into()).await.unwrap();
        let outside = d.backend.show(d.origin, "../plot.svg".into()).await;
        assert!(outside.unwrap_err().contains("is outside"));
    }

    #[tokio::test]
    async fn delegated_threads_go_one_deep_and_are_waited_for() {
        let d = delegation().await;
        let task = start(&d, "Review");
        let approval = pending(&d.backend, d.caller.id).await;
        answer(&d, approval.id, ApprovalDecision::Allow).await;
        let child = task.await.unwrap().unwrap();

        let session_id = d.backend.thread(child.id).await.unwrap().sessions[0].id;
        let grandchild = Origin {
            thread_id: child.id,
            session_id,
        };
        let refused = d
            .backend
            .start(grandchild, new("Deeper"))
            .await
            .unwrap_err();
        assert!(refused.contains("can't start or message"), "{refused}");
        let refused = (d
            .backend
            .message(grandchild, d.caller.id, "Hi".into())
            .await)
            .unwrap_err();
        assert!(refused.contains("can't start or message"), "{refused}");

        let busy = (d.backend.message(d.origin, child.id, "More".into()).await).unwrap_err();
        assert_eq!(busy, "Review is still working: wait_thread for it first.");
        let waited = tokio::time::Instant::now();
        Backend::settle(&d.backend, child.id, Duration::from_millis(100)).await;
        assert!(
            waited.elapsed() >= Duration::from_millis(100),
            "it holds its turn"
        );

        let interrupt = Command::Interrupt {
            thread_id: child.id,
            take_back: false,
        };
        commands::handle(&d.shared, interrupt).await.unwrap();
        Backend::settle(&d.backend, child.id, Duration::from_secs(5)).await;
        let threads = d.backend.threads().await.unwrap();
        let status = threads.iter().find(|t| t.id == child.id).unwrap().status;
        assert_eq!(status, ThreadStatus::Idle);

        // Its own child was approved when it started.
        d.backend
            .message(d.origin, child.id, "More".into())
            .await
            .unwrap();
        let state = d.backend.thread(d.caller.id).await.unwrap();
        assert!(state.pending_approvals.is_empty());
        assert!(
            d.backend
                .message(d.origin, d.caller.id, "Me".into())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn computer_use_is_off_until_turned_on() {
        let d = delegation().await;
        assert!(!d.backend.uses_computer());
        let refused = d.backend.list_windows(d.origin).await.unwrap_err();
        assert_eq!(refused, computer::OFF);
        let refused = d.backend.read_window(d.origin, 1).await.unwrap_err();
        assert_eq!(refused, computer::OFF);
        d.shared.computer.set(Some(crate::CursorLook::DARK.into()));
        assert!(d.backend.uses_computer());
        d.shared.close();
        assert!(!d.backend.uses_computer());
    }

    #[tokio::test]
    async fn escape_ends_the_turn() {
        let d = delegation().await;
        d.shared.computer.set(Some(crate::CursorLook::DARK.into()));
        tokio::spawn(computer::stop_on_escape(d.shared.clone()));
        tokio::task::yield_now().await;
        let status = async || {
            let threads = d.backend.threads().await.unwrap();
            (threads.iter().find(|t| t.id == d.caller.id).unwrap()).status
        };
        assert_eq!(status().await, ThreadStatus::Running);
        d.shared.computer.escape(d.caller.id);
        until(async || (status().await == ThreadStatus::Idle).then_some(())).await;
    }

    // Only looks at what's open, so it needs no desktop to itself.
    #[cfg(windows)]
    #[tokio::test]
    async fn the_first_use_of_apps_asks_for_all_of_them() {
        let d = delegation().await;
        d.shared.computer.set(Some(crate::CursorLook::DARK.into()));
        let list = || tokio::spawn(d.backend.list_windows(d.origin));

        let task = list();
        let approval = pending(&d.backend, d.caller.id).await;
        assert_eq!(approval.title, "Let this thread use your apps?");
        answer(&d, approval.id, ApprovalDecision::Deny).await;
        assert!(task.await.unwrap().unwrap_err().starts_with(DECLINED));
        let again = d.backend.read_window(d.origin, 1).await.unwrap_err();
        assert!(again.starts_with(DECLINED), "without asking: {again}");

        d.shared.computer.begin_turn(d.caller.id);
        let task = list();
        let approval = pending(&d.backend, d.caller.id).await;
        answer(&d, approval.id, ApprovalDecision::Allow).await;
        task.await.unwrap().unwrap();
        d.shared.computer.begin_turn(d.caller.id);
        d.backend.list_windows(d.origin).await.unwrap();
        let gone = d.backend.read_window(d.origin, 1).await.unwrap_err();
        assert!(!gone.starts_with(DECLINED), "{gone}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn settings_skip_the_question_and_turn_off_typing() {
        let d = delegation().await;
        let mut settings = crate::ComputerUse::from(crate::CursorLook::DARK);
        settings.ask = false;
        settings.typing = false;
        d.shared.computer.set(Some(settings.clone()));
        d.backend.list_windows(d.origin).await.unwrap();
        let press = || {
            let press = Action::Press {
                into: computer_use::Target::Window(1),
                keys: computer_use::Keys::parse("enter").unwrap(),
            };
            d.backend.use_window(d.origin, vec![press])
        };
        assert_eq!(press().await.unwrap_err(), computer::NO_KEYS);

        settings.typing = true;
        d.shared.computer.set(Some(settings.clone()));
        let tried = press().await.unwrap();
        assert_eq!(tried.done, 0, "there's no window 1");

        settings.ask = true;
        d.shared.computer.set(Some(settings));
        let task = tokio::spawn(d.backend.list_windows(d.origin));
        let approval = pending(&d.backend, d.caller.id).await;
        answer(&d, approval.id, ApprovalDecision::Deny).await;
        assert!(task.await.unwrap().is_err());
    }

    #[cfg(windows)]
    const FIXTURE: &str = "\
        Add-Type -AssemblyName System.Windows.Forms; \
        $f = New-Object Windows.Forms.Form; $f.Text = 'Kune test window'; \
        $c = New-Object Windows.Forms.CheckBox; $c.Text = 'Agree'; $f.Controls.Add($c); \
        [void]$f.ShowDialog()";

    #[cfg(windows)]
    const FIXTURE_APP: &str = "powershell";

    #[cfg(windows)]
    fn fixture() -> std::process::Child {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", FIXTURE])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap()
    }

    #[cfg(target_os = "macos")]
    const FIXTURE_APP: &str = "kune-fixture";

    #[cfg(target_os = "macos")]
    fn fixture() -> std::process::Child {
        const SOURCE: &str = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../computer_use/tests/macos/fixture.swift"
        );
        let program = std::env::temp_dir().join(FIXTURE_APP);
        let built = std::process::Command::new("swiftc")
            .args([SOURCE, "-o"])
            .arg(&program)
            .status();
        assert!(built.unwrap().success());
        std::process::Command::new(program)
            .args(["/dev/null", "Kune test window"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }

    // Opens a small window and uses it, on a real desktop: `cargo test -p host -- --ignored`.
    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test]
    #[ignore]
    async fn an_app_is_used_until_the_user_stops_it() {
        struct Fixture(std::process::Child);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = self.0.kill();
            }
        }
        let _fixture = Fixture(fixture());

        let d = delegation().await;
        d.shared.computer.set(Some(crate::CursorLook::DARK.into()));
        let config = RunConfig {
            access: Some(protocol::Access::FullAccess),
            ..RunConfig::default()
        };
        let command = Command::SetThreadConfig {
            thread_id: d.caller.id,
            config,
        };
        commands::handle(&d.shared, command).await.unwrap();

        let agent = computer_use::Agent::start(computer_use::CursorStyle {
            color: [0; 3],
            look: crate::CursorLook::DARK,
        })
        .unwrap();
        let id = until(async || {
            let windows = agent.windows().unwrap();
            let window = windows.iter().find(|w| w.title == "Kune test window");
            window.map(|window| window.id)
        })
        .await;
        drop(agent);
        let task = tokio::spawn(d.backend.read_window(d.origin, id));
        let approval = pending(&d.backend, d.caller.id).await;
        answer(&d, approval.id, ApprovalDecision::Allow).await;
        let (_, outline) = task.await.unwrap().unwrap();
        let element = |name: &str| {
            (outline.lines().find(|line| line.contains(name)))
                .and_then(|line| line.split_once('[')?.1.split([' ', ']']).next())
                .unwrap_or_else(|| panic!("no {name} in {outline}"))
                .to_owned()
        };
        let checkbox = element("Agree");
        let click = || Action::Click {
            on: computer_use::Place::Element(checkbox.clone().into()),
            tap: computer_use::Tap::Single,
        };
        let report = (d.backend.use_window(d.origin, vec![click()]).await).unwrap();
        assert_eq!(report.done, 1);
        assert_eq!(report.apps, [FIXTURE_APP]);
        assert!(!report.changes.is_empty());

        let into = computer_use::Target::Element(checkbox.clone().into());
        let press = match cfg!(windows) {
            true => Action::Press {
                into,
                keys: computer_use::Keys::parse("space").unwrap(),
            },
            // A Mac's checkboxes take no keys, unless the person has turned that on.
            false => Action::Type {
                into: computer_use::Target::Element(element("\"Name\"").into()),
                text: "Ada".into(),
            },
        };
        let pressed = d.backend.use_window(d.origin, vec![press]).await.unwrap();
        assert!(!pressed.changes.is_empty(), "without asking");

        let task = tokio::spawn((d.backend).use_window(d.origin, vec![click(); 500]));
        tokio::time::sleep(Duration::from_millis(700)).await;
        let stopping = std::time::Instant::now();
        let interrupt = Command::Interrupt {
            thread_id: d.caller.id,
            take_back: false,
        };
        commands::handle(&d.shared, interrupt).await.unwrap();
        let report = task.await.unwrap().unwrap();
        assert!(stopping.elapsed() < Duration::from_millis(500));
        assert!((1..500).contains(&report.done), "{report:?}");
        assert!(matches!(
            report.stopped,
            Some(computer_use::Stop::Failed(computer_use::Error::Cancelled))
        ));

        d.shared.computer.halt(d.caller.id);
        let halted = d.backend.list_windows(d.origin).await.unwrap_err();
        assert!(halted.contains("stopped"), "{halted}");
        d.shared.computer.set(None);
        assert!(d.backend.list_windows(d.origin).await.is_err());
    }
}
