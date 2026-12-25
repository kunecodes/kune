use std::{
    cell::RefCell, collections::HashMap, ops::Range, pin::pin, rc::Rc, sync::Arc, time::Duration,
};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use futures::{
    StreamExt,
    channel::oneshot,
    future::{self, Either},
};
use gpui::{App, AppContext, AsyncApp, Entity, Image, ImageFormat, Task, WeakEntity};
use protocol::{
    ApprovalDecision, ApprovalId, Attachment, ChangesScope, ClientMessage, Command, ContentBlock,
    DeviceId, DirEntry, ErrorCode, FileRoot, ForkedFrom, GitChange, GitCommitFile, GitRepository,
    GitTips, HarnessId, HarnessInfo, Hidden, HostMessage, HostPath, ItemId, NewSession, Project,
    ProjectIcon, ProjectId, ProtocolError, ProtocolVersion, RecentFolder, Reply, RequestId,
    RunConfig, Secret, Seq, Skill, Stream, TerminalId, TerminalSize, Thread, ThreadId, TurnId,
    WorktreeOptions,
};
use tokio::sync::mpsc::{self, error::TrySendError};

use crate::{
    Branches, ChangedFiles, ClientError, CommitDetails, Commits, Connection, FileMatches, FileText,
    FileWatch, FilesChanged, GitWatch, HostStore, Hosts, ProjectRef, Refusal, Terminal, ThreadRef,
    ThreadStore, Transport, TransportError,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MIN_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(10);
const PONG_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BATCH: usize = 256;

#[derive(Clone, Debug)]
pub struct ClientInfo {
    pub device_id: DeviceId,
    pub name: String,
    pub version: String,
}

// A folder on the host and the folders in it, from `browse_folders`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Folders {
    pub path: HostPath,
    pub parent: Option<HostPath>,
    pub folders: Vec<String>,
    // The host's drives on Windows, `/` elsewhere; empty from an older host.
    pub roots: Vec<HostPath>,
}

// An image file an agent's markdown links to, from `linked_image`.
#[derive(Clone, Debug)]
pub struct LinkedImage {
    pub image: Arc<Image>,
    // Its own size, in pixels.
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ConnectionStatus {
    Connecting,
    Connected {
        host_id: DeviceId,
        host_name: String,
    },
    Reconnecting {
        attempt: u32,
        // Why the last try failed, when it couldn't connect at all; `None` after a session ended.
        reason: Option<String>,
    },
    Disconnected {
        error: ClientError,
    },
}

// Who a client talks to, known before connecting: the host's device and what to call it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HostInfo {
    pub id: DeviceId,
    pub name: String,
    pub local: bool,
}

// One host's client. Reconnects on its own, except after a version mismatch, until the
// returned task is dropped. `Hosts` keeps the task; everything else holds `Client`s.
#[derive(Clone)]
pub struct Client {
    inner: Rc<Inner>,
}

struct Inner {
    host: HostInfo,
    status: Entity<ConnectionStatus>,
    host_store: Entity<HostStore>,
    state: RefCell<State>,
    wake: futures::channel::mpsc::UnboundedSender<()>,
}

impl Client {
    pub(crate) fn start(
        host: HostInfo,
        transport: impl Transport,
        info: ClientInfo,
        cx: &mut App,
    ) -> (Client, Task<()>) {
        let (wake, woken) = futures::channel::mpsc::unbounded();
        let inner = Rc::new(Inner {
            host,
            status: cx.new(|_| ConnectionStatus::Connecting),
            host_store: cx.new(|_| HostStore::default()),
            state: RefCell::default(),
            wake,
        });
        let run = cx.spawn({
            let inner = inner.clone();
            async move |cx| run(Box::new(transport), info, inner, woken, cx).await
        });
        (Client { inner }, run)
    }
}

#[derive(Default)]
struct State {
    outbox: Option<mpsc::Sender<ClientMessage>>,
    pending: HashMap<RequestId, oneshot::Sender<Result<Reply, ClientError>>>,
    /// Set from `Welcome` until the connection closes.
    connected: bool,
    threads: HashMap<ThreadId, WeakEntity<ThreadStore>>,
    files: HashMap<FileRoot, WeakEntity<FileWatch>>,
    git: HashMap<FileRoot, WeakEntity<GitWatch>>,
    terminals: HashMap<TerminalId, WeakEntity<Terminal>>,
}

impl Client {
    // This device's own host.
    pub fn local(cx: &App) -> Client {
        Hosts::global(cx).read(cx).local().clone()
    }

    pub fn for_host(host: DeviceId, cx: &App) -> Option<Client> {
        Hosts::global(cx).read(cx).get(host).cloned()
    }

    pub fn host(&self) -> &HostInfo {
        &self.inner.host
    }

    pub fn host_id(&self) -> DeviceId {
        self.inner.host.id
    }

    pub fn is_local(&self) -> bool {
        self.inner.host.local
    }

    pub fn thread_ref(&self, thread: ThreadId) -> ThreadRef {
        ThreadRef {
            host: self.host_id(),
            thread,
        }
    }

    pub fn project_ref(&self, project: ProjectId) -> ProjectRef {
        ProjectRef {
            host: self.host_id(),
            project,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.inner.state.borrow().connected
    }

    // Retries at once while waiting to: something changed that may let it connect now (the
    // relay is back, the host came online). Ends the wait after a refusal too.
    pub fn reconnect_now(&self) {
        self.inner.wake.unbounded_send(()).ok();
    }

    pub fn status(&self) -> Entity<ConnectionStatus> {
        self.inner.status.clone()
    }

    pub fn host_store(&self) -> Entity<HostStore> {
        self.inner.host_store.clone()
    }

    /// The thread's store, shared with every other view that has it open. The first open
    /// subscribes to the thread stream; it unsubscribes once the last handle is dropped.
    pub fn open_thread(&self, thread_id: ThreadId, cx: &mut App) -> Entity<ThreadStore> {
        let existing = self.inner.state.borrow().threads.get(&thread_id).cloned();
        if let Some(store) = existing.and_then(|weak| weak.upgrade()) {
            return store;
        }
        let owner = Rc::downgrade(&self.inner);
        let store = cx.new(|cx| {
            cx.on_release(move |store: &mut ThreadStore, cx| {
                if let Some(inner) = owner.upgrade() {
                    Client { inner }.release_thread(store.thread_id(), cx);
                }
            })
            .detach();
            ThreadStore::new(thread_id)
        });
        let weak = store.downgrade();
        self.inner
            .state
            .borrow_mut()
            .threads
            .insert(thread_id, weak);
        let stream = Stream::Thread { thread_id };
        let subscribe = ClientMessage::Subscribe {
            stream,
            since: None,
        };
        self.inner.send_if_connected(subscribe, cx);
        store
    }

    /// `open_thread`, resolved once its snapshot is in. Fails right away while there's no
    /// connection, and with `Timeout` if no snapshot comes.
    pub fn load_thread(
        &self,
        thread_id: ThreadId,
        cx: &mut App,
    ) -> Task<Result<Entity<ThreadStore>, ClientError>> {
        if !self.inner.state.borrow().connected {
            return Task::ready(Err(ClientError::Disconnected));
        }
        let store = self.open_thread(thread_id, cx);
        if !store.read(cx).is_loading() {
            return Task::ready(Ok(store));
        }
        let (loaded_tx, loaded_rx) = oneshot::channel();
        let mut loaded_tx = Some(loaded_tx);
        let observing = cx.observe(&store, move |store, cx| {
            if !store.read(cx).is_loading()
                && let Some(tx) = loaded_tx.take()
            {
                tx.send(()).ok();
            }
        });
        let timeout = cx.background_executor().timer(REQUEST_TIMEOUT);
        cx.spawn(async move |_| {
            let loaded = future::select(loaded_rx, timeout).await;
            drop(observing);
            match loaded {
                Either::Left((Ok(()), _)) => Ok(store),
                Either::Left((Err(oneshot::Canceled), _)) => Err(ClientError::Disconnected),
                Either::Right(_) => Err(ClientError::Timeout),
            }
        })
    }

    fn release_thread(&self, thread_id: ThreadId, cx: &App) {
        let mut state = self.inner.state.borrow_mut();
        let released = state
            .threads
            .get(&thread_id)
            .is_some_and(|weak| weak.upgrade().is_none());
        if !released {
            return;
        }
        state.threads.remove(&thread_id);
        drop(state);
        let stream = Stream::Thread { thread_id };
        self.inner
            .send_if_connected(ClientMessage::Unsubscribe { stream }, cx);
    }

    /// Sends `command` and resolves with the `Response` carrying the same `RequestId`. Fails
    /// right away while there's no connection, and with `Timeout` if no reply comes.
    pub fn request(&self, command: Command, cx: &App) -> Task<Result<Reply, ClientError>> {
        let Some(outbox) = self.inner.state.borrow().outbox.clone() else {
            return Task::ready(Err(ClientError::Disconnected));
        };
        let id = RequestId::generate();
        let (reply_tx, reply_rx) = oneshot::channel();
        self.inner.state.borrow_mut().pending.insert(id, reply_tx);
        let timeout = cx.background_executor().timer(REQUEST_TIMEOUT);
        let inner = self.inner.clone();
        cx.spawn(async move |_| {
            if outbox
                .send(ClientMessage::Request { id, command })
                .await
                .is_err()
            {
                inner.state.borrow_mut().pending.remove(&id);
                return Err(ClientError::Disconnected);
            }
            match future::select(reply_rx, timeout).await {
                Either::Left((Ok(result), _)) => result,
                Either::Left((Err(oneshot::Canceled), _)) => Err(ClientError::Disconnected),
                Either::Right(_) => {
                    inner.state.borrow_mut().pending.remove(&id);
                    Err(ClientError::Timeout)
                }
            }
        })
    }

    pub fn create_project(
        &self,
        root: HostPath,
        name: Option<String>,
        cx: &App,
    ) -> Task<Result<Project, ClientError>> {
        self.request_as(Command::CreateProject { root, name }, cx, project)
    }

    // An empty name goes back to the folder's.
    pub fn rename_project(
        &self,
        project_id: ProjectId,
        name: String,
        cx: &App,
    ) -> Task<Result<Project, ClientError>> {
        self.request_as(Command::RenameProject { project_id, name }, cx, project)
    }

    // `None` goes back to the one found in the folder.
    pub fn set_project_icon(
        &self,
        project_id: ProjectId,
        png: Option<Vec<u8>>,
        cx: &App,
    ) -> Task<Result<Project, ClientError>> {
        let icon = png.map(|png| ProjectIcon {
            media_type: "image/png".into(),
            data: BASE64_STANDARD.encode(png),
        });
        self.request_as(Command::SetProjectIcon { project_id, icon }, cx, project)
    }

    pub fn remove_project(&self, project_id: ProjectId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::RemoveProject { project_id }, cx, ok)
    }

    pub fn hide_project(&self, project_id: ProjectId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::HideProject { project_id }, cx, ok)
    }

    pub fn create_thread(
        &self,
        project_id: ProjectId,
        harness: HarnessId,
        thread_id: Option<ThreadId>,
        worktree: Option<WorktreeOptions>,
        config: RunConfig,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        let command = Command::CreateThread {
            project_id,
            harness,
            title: None,
            worktree: worktree.is_some(),
            config,
            thread_id,
            worktree_options: worktree,
        };
        self.request_as(command, cx, thread)
    }

    // A new thread that knows everything up to the end of `from`'s turn.
    pub fn fork_thread(
        &self,
        thread_id: ThreadId,
        from: ForkedFrom,
        harness: HarnessId,
        worktree: Option<WorktreeOptions>,
        config: RunConfig,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        let command = Command::ForkThread {
            thread_id,
            from,
            harness,
            title: None,
            config,
            worktree: worktree.is_some(),
            worktree_options: worktree,
        };
        self.request_as(command, cx, thread)
    }

    pub fn set_thread_harness(
        &self,
        thread_id: ThreadId,
        harness: HarnessId,
        config: RunConfig,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        let command = Command::SetThreadHarness {
            thread_id,
            harness,
            config,
        };
        self.request_as(command, cx, thread)
    }

    pub fn set_thread_config(
        &self,
        thread_id: ThreadId,
        config: RunConfig,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        self.request_as(Command::SetThreadConfig { thread_id, config }, cx, thread)
    }

    pub fn rename_thread(
        &self,
        thread_id: ThreadId,
        title: String,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        self.request_as(Command::RenameThread { thread_id, title }, cx, thread)
    }

    pub fn archive_thread(
        &self,
        thread_id: ThreadId,
        archived: bool,
        remove_worktree: bool,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        let command = Command::ArchiveThread {
            thread_id,
            archived,
            remove_worktree,
        };
        self.request_as(command, cx, thread)
    }

    pub fn rename_worktree_branch(
        &self,
        thread_id: ThreadId,
        prefix: String,
        name: String,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        let command = Command::RenameWorktreeBranch {
            thread_id,
            prefix,
            name,
        };
        self.request_as(command, cx, thread)
    }

    pub fn pin_thread(
        &self,
        thread_id: ThreadId,
        pinned: bool,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        self.request_as(Command::PinThread { thread_id, pinned }, cx, thread)
    }

    pub fn mark_thread(
        &self,
        thread_id: ThreadId,
        unread: bool,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        self.request_as(Command::MarkThread { thread_id, unread }, cx, thread)
    }

    pub fn mute_thread(
        &self,
        thread_id: ThreadId,
        muted: bool,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        self.request_as(Command::MuteThread { thread_id, muted }, cx, thread)
    }

    pub fn hide_thread(
        &self,
        thread_id: ThreadId,
        hidden: Option<Hidden>,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        self.request_as(Command::HideThread { thread_id, hidden }, cx, thread)
    }

    // `new` is for a thread that doesn't exist yet.
    pub fn prepare_session(
        &self,
        thread_id: ThreadId,
        new: Option<NewSession>,
        suggest: bool,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        let command = Command::PrepareSession {
            thread_id,
            new,
            suggest,
        };
        self.request_as(command, cx, ok)
    }

    pub fn send_message(
        &self,
        thread_id: ThreadId,
        content: Vec<ContentBlock>,
        message_id: Option<ItemId>,
        steer: bool,
        suggest: bool,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        let command = Command::SendMessage {
            thread_id,
            content,
            message_id,
            steer,
            suggest,
        };
        self.request_as(command, cx, ok)
    }

    // `take_back`: withdraw the turn, its message with it, if the agent hasn't answered yet.
    pub fn interrupt(
        &self,
        thread_id: ThreadId,
        take_back: bool,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        let command = Command::Interrupt {
            thread_id,
            take_back,
        };
        self.request_as(command, cx, ok)
    }

    pub fn stop_background(
        &self,
        thread_id: ThreadId,
        call: ItemId,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        self.request_as(Command::StopBackground { thread_id, call }, cx, ok)
    }

    pub fn clear_goal(&self, thread_id: ThreadId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::ClearGoal { thread_id }, cx, ok)
    }

    pub fn stop_thread(&self, thread_id: ThreadId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::StopThread { thread_id }, cx, ok)
    }

    pub fn resolve_approval(
        &self,
        thread_id: ThreadId,
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        answers: Vec<Vec<String>>,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        let command = Command::ResolveApproval {
            thread_id,
            approval_id,
            decision,
            answers,
        };
        self.request_as(command, cx, ok)
    }

    // For an approval that asks for a secret; declining one is `resolve_approval`.
    pub fn provide_secret(
        &self,
        thread_id: ThreadId,
        approval_id: ApprovalId,
        secret: Secret,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        let command = Command::ProvideSecret {
            thread_id,
            approval_id,
            secret,
        };
        self.request_as(command, cx, ok)
    }

    // The same with a secret the project has.
    pub fn provide_saved_secret(
        &self,
        thread_id: ThreadId,
        approval_id: ApprovalId,
        name: String,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        let command = Command::ProvideSavedSecret {
            thread_id,
            approval_id,
            name,
        };
        self.request_as(command, cx, ok)
    }

    // Without `replace`, a name that's taken is refused.
    pub fn save_secret(
        &self,
        project_id: ProjectId,
        name: String,
        secret: Secret,
        replace: bool,
        cx: &App,
    ) -> Task<Result<Project, ClientError>> {
        let command = Command::SaveSecret {
            project_id,
            name,
            secret,
            replace,
        };
        self.request_as(command, cx, project)
    }

    pub fn remove_secret(
        &self,
        project_id: ProjectId,
        name: String,
        cx: &App,
    ) -> Task<Result<Project, ClientError>> {
        let command = Command::RemoveSecret { project_id, name };
        self.request_as(command, cx, project)
    }

    pub fn list_harnesses(&self, cx: &App) -> Task<Result<Vec<HarnessInfo>, ClientError>> {
        self.request_as(Command::ListHarnesses, cx, |reply| match reply {
            Reply::Harnesses { harnesses } => Some(harnesses),
            _ => None,
        })
    }

    pub fn refresh_harnesses(
        &self,
        harness: Option<HarnessId>,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        self.request_as(Command::RefreshHarnesses { harness }, cx, ok)
    }

    pub fn sign_in(&self, harness: HarnessId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::SignIn { harness }, cx, ok)
    }

    pub fn submit_sign_in_code(
        &self,
        harness: HarnessId,
        code: String,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        self.request_as(Command::SubmitSignInCode { harness, code }, cx, ok)
    }

    pub fn cancel_sign_in(&self, harness: HarnessId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::CancelSignIn { harness }, cx, ok)
    }

    pub fn sign_out(&self, harness: HarnessId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::SignOut { harness }, cx, ok)
    }

    pub fn update_harness(&self, harness: HarnessId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::UpdateHarness { harness }, cx, ok)
    }

    pub fn generate_text(
        &self,
        harness: HarnessId,
        model: Option<String>,
        prompt: String,
        cx: &App,
    ) -> Task<Result<String, ClientError>> {
        let command = Command::GenerateText {
            harness,
            model,
            prompt,
        };
        self.request_as(command, cx, |reply| match reply {
            Reply::Text { text } => Some(text),
            _ => None,
        })
    }

    // Empty from a host too old to list them.
    pub fn list_skills(
        &self,
        harness: HarnessId,
        project_id: ProjectId,
        cx: &App,
    ) -> Task<Result<Vec<Skill>, ClientError>> {
        let request = self.request(
            Command::ListSkills {
                harness,
                project_id,
            },
            cx,
        );
        cx.spawn(async move |_| match request.await {
            Ok(Reply::Skills { skills }) => Ok(skills),
            Ok(_) => Err(ClientError::UnexpectedReply),
            Err(ClientError::Command(error)) if error.code == ErrorCode::Unsupported => {
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        })
    }

    // The folders in `path` on the host, its home without one.
    pub fn browse_folders(
        &self,
        path: Option<HostPath>,
        cx: &App,
    ) -> Task<Result<Folders, ClientError>> {
        self.request_as(Command::BrowseFolders { path }, cx, |reply| match reply {
            Reply::Folders {
                path,
                parent,
                folders,
                roots,
            } => Some(Folders {
                path,
                parent,
                folders,
                roots,
            }),
            _ => None,
        })
    }

    // Empty from a host too old to look for them.
    pub fn recent_folders(&self, cx: &App) -> Task<Result<Vec<RecentFolder>, ClientError>> {
        let request = self.request(Command::ListRecentFolders, cx);
        cx.spawn(async move |_| match request.await {
            Ok(Reply::RecentFolders { folders }) => Ok(folders),
            Ok(_) => Err(ClientError::UnexpectedReply),
            Err(ClientError::Command(error)) if error.code == ErrorCode::Unsupported => {
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        })
    }

    /// `None` when the project has no icon, or the host is too old to look for one.
    pub fn list_directory(
        &self,
        root: FileRoot,
        path: String,
        cx: &App,
    ) -> Task<Result<Vec<DirEntry>, ClientError>> {
        self.request_as(
            Command::ListDirectory { root, path },
            cx,
            |reply| match reply {
                Reply::Entries { entries } => Some(entries),
                _ => None,
            },
        )
    }

    pub fn read_file(
        &self,
        root: FileRoot,
        path: String,
        cx: &App,
    ) -> Task<Result<FileText, ClientError>> {
        self.request_as(Command::ReadFile { root, path }, cx, |reply| match reply {
            Reply::File {
                size,
                text,
                version,
            } => Some(FileText {
                size,
                text,
                version,
            }),
            _ => None,
        })
    }

    // Over the version it was read with, or as a new file without one. The new version, or `None`
    // if the file isn't that one anymore; nothing is written then.
    pub fn write_file(
        &self,
        root: FileRoot,
        path: String,
        text: String,
        version: Option<String>,
        cx: &App,
    ) -> Task<Result<Option<String>, ClientError>> {
        let command = Command::WriteFile {
            root,
            path,
            text,
            version,
        };
        self.request_as(command, cx, |reply| match reply {
            Reply::Written { version } => Some(version),
            _ => None,
        })
    }

    // As it is in the last commit, `None` without one to compare with; see `Reply::Committed`.
    pub fn read_committed(
        &self,
        root: FileRoot,
        path: String,
        cx: &App,
    ) -> Task<Result<Option<String>, ClientError>> {
        let command = Command::ReadCommitted { root, path };
        self.request_as(command, cx, |reply| match reply {
            Reply::Committed { text } => Some(text),
            _ => None,
        })
    }

    // The root's files that differ from the last commit. None from a host that can't say.
    pub fn list_changes(
        &self,
        root: FileRoot,
        cx: &App,
    ) -> Task<Result<Vec<GitChange>, ClientError>> {
        let listed = self.request_as(Command::ListChanges { root }, cx, |reply| match reply {
            Reply::Changes { changes } => Some(changes),
            _ => None,
        });
        cx.spawn(async move |_| match listed.await {
            Err(ClientError::Command(error)) if error.code == ErrorCode::Unsupported => {
                Ok(Vec::new())
            }
            listed => listed,
        })
    }

    // `None` when the root isn't in a git repository.
    pub fn repository(
        &self,
        root: FileRoot,
        cx: &App,
    ) -> Task<Result<Option<GitRepository>, ClientError>> {
        self.request_as(Command::GetRepository { root }, cx, |reply| match reply {
            Reply::Repository { repository } => Some(repository.map(|found| *found)),
            _ => None,
        })
    }

    // With `query` only the ones it finds, see `Command::ListCommits`.
    pub fn list_commits(
        &self,
        root: FileRoot,
        tips: GitTips,
        query: Option<String>,
        page: Range<u32>,
        cx: &App,
    ) -> Task<Result<Commits, ClientError>> {
        let command = Command::ListCommits {
            root,
            tips,
            query,
            skip: page.start,
            limit: page.end.saturating_sub(page.start),
        };
        self.request_as(command, cx, |reply| match reply {
            Reply::Commits { commits, more } => Some(Commits { commits, more }),
            _ => None,
        })
    }

    pub fn commit_details(
        &self,
        root: FileRoot,
        id: String,
        cx: &App,
    ) -> Task<Result<CommitDetails, ClientError>> {
        self.request_as(Command::GetCommit { root, id }, cx, |reply| match reply {
            Reply::Commit {
                message,
                files,
                more,
            } => Some(CommitDetails {
                message,
                files,
                more,
            }),
            _ => None,
        })
    }

    // The file's text before and after the commit; see `Reply::CommitFile`.
    pub fn read_commit_file(
        &self,
        root: FileRoot,
        id: String,
        file: &GitCommitFile,
        cx: &App,
    ) -> Task<Result<[Option<String>; 2], ClientError>> {
        let command = Command::ReadCommitFile {
            root,
            id,
            path: file.path.clone(),
            from: file.from.clone(),
        };
        self.request_as(command, cx, |reply| match reply {
            Reply::CommitFile { old, new } => Some([old, new]),
            _ => None,
        })
    }

    // For a turn in `ThreadStore::changes`.
    pub fn turn_changes(
        &self,
        thread_id: ThreadId,
        turn_id: TurnId,
        cx: &App,
    ) -> Task<Result<ChangedFiles, ClientError>> {
        let command = Command::GetTurnChanges { thread_id, turn_id };
        self.request_as(command, cx, |reply| match reply {
            Reply::TurnChanges {
                prefix,
                files,
                more,
            } => Some(ChangedFiles {
                prefix,
                files,
                more,
                base: None,
            }),
            _ => None,
        })
    }

    // The file's text before and after the turn; see `Reply::CommitFile`.
    pub fn read_turn_file(
        &self,
        thread_id: ThreadId,
        turn_id: TurnId,
        file: &GitCommitFile,
        cx: &App,
    ) -> Task<Result<[Option<String>; 2], ClientError>> {
        let command = Command::ReadTurnFile {
            thread_id,
            turn_id,
            path: file.path.clone(),
            from: file.from.clone(),
        };
        self.request_as(command, cx, |reply| match reply {
            Reply::CommitFile { old, new } => Some([old, new]),
            _ => None,
        })
    }

    // The files that differ, by what they're compared with.
    pub fn changed_files(
        &self,
        root: FileRoot,
        scope: ChangesScope,
        cx: &App,
    ) -> Task<Result<ChangedFiles, ClientError>> {
        let command = Command::GetChangedFiles { root, scope };
        self.request_as(command, cx, |reply| match reply {
            Reply::ChangedFiles {
                prefix,
                files,
                more,
                base,
            } => Some(ChangedFiles {
                prefix,
                files,
                more,
                base,
            }),
            _ => None,
        })
    }

    // The file's text before and after; see `Reply::CommitFile`.
    pub fn read_changed_file(
        &self,
        root: FileRoot,
        scope: ChangesScope,
        file: &GitCommitFile,
        cx: &App,
    ) -> Task<Result<[Option<String>; 2], ClientError>> {
        let command = Command::ReadChangedFile {
            root,
            scope,
            path: file.path.clone(),
            from: file.from.clone(),
        };
        self.request_as(command, cx, |reply| match reply {
            Reply::CommitFile { old, new } => Some([old, new]),
            _ => None,
        })
    }

    // The files that paths in a text mean, one for each path; see `Command::FindFiles`.
    pub fn find_files(
        &self,
        root: FileRoot,
        paths: Vec<String>,
        cx: &App,
    ) -> Task<Result<Vec<Option<String>>, ClientError>> {
        let asked = paths.len();
        let command = Command::FindFiles { root, paths };
        self.request_as(command, cx, move |reply| match reply {
            Reply::FilesFound { paths } if paths.len() == asked => Some(paths),
            _ => None,
        })
    }

    pub fn search_files(
        &self,
        root: FileRoot,
        query: String,
        show_hidden: bool,
        cx: &App,
    ) -> Task<Result<FileMatches, ClientError>> {
        let command = Command::SearchFiles {
            root,
            query,
            show_hidden,
        };
        self.request_as(command, cx, |reply| match reply {
            Reply::FileMatches {
                matches,
                truncated,
                incomplete,
            } => Some(FileMatches {
                matches,
                truncated,
                incomplete,
            }),
            _ => None,
        })
    }

    pub fn create_entry(
        &self,
        root: FileRoot,
        path: String,
        directory: bool,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        let command = Command::CreateEntry {
            root,
            path,
            directory,
        };
        self.request_as(command, cx, ok)
    }

    pub fn rename_entry(
        &self,
        root: FileRoot,
        path: String,
        name: String,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        self.request_as(Command::RenameEntry { root, path, name }, cx, ok)
    }

    pub fn trash_entry(
        &self,
        root: FileRoot,
        path: String,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        self.request_as(Command::TrashEntry { root, path }, cx, ok)
    }

    // Changes to the root's files, shared with every other view watching it. The first watch
    // subscribes to its stream; it unsubscribes once the last handle is dropped.
    pub fn watch_files(&self, root: FileRoot, cx: &mut App) -> Entity<FileWatch> {
        let existing = self.inner.state.borrow().files.get(&root).cloned();
        if let Some(watch) = existing.and_then(|weak| weak.upgrade()) {
            return watch;
        }
        let owner = Rc::downgrade(&self.inner);
        let watch = cx.new(|cx| {
            cx.on_release(move |watch: &mut FileWatch, cx| {
                if let Some(inner) = owner.upgrade() {
                    Client { inner }.release_files(watch.root(), cx);
                }
            })
            .detach();
            FileWatch::new(root)
        });
        let weak = watch.downgrade();
        self.inner.state.borrow_mut().files.insert(root, weak);
        let subscribe = ClientMessage::Subscribe {
            stream: Stream::Files { root },
            since: None,
        };
        self.inner.send_if_connected(subscribe, cx);
        watch
    }

    fn release_files(&self, root: FileRoot, cx: &App) {
        let mut state = self.inner.state.borrow_mut();
        let released = (state.files.get(&root)).is_some_and(|weak| weak.upgrade().is_none());
        if !released {
            return;
        }
        state.files.remove(&root);
        drop(state);
        let stream = Stream::Files { root };
        self.inner
            .send_if_connected(ClientMessage::Unsubscribe { stream }, cx);
    }

    pub fn list_branches(&self, root: FileRoot, cx: &App) -> Task<Result<Branches, ClientError>> {
        self.request_as(Command::ListBranches { root }, cx, |reply| match reply {
            Reply::Branches {
                head,
                branches,
                default,
            } => Some(Branches {
                head,
                branches,
                default,
            }),
            _ => None,
        })
    }

    // A `remote` one gets a local branch that tracks it.
    pub fn switch_branch(
        &self,
        root: FileRoot,
        name: String,
        remote: bool,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        self.request_as(Command::SwitchBranch { root, name, remote }, cx, ok)
    }

    pub fn create_branch(
        &self,
        root: FileRoot,
        name: String,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        self.request_as(Command::CreateBranch { root, name }, cx, ok)
    }

    // Where the root's HEAD is, shared like `watch_files`.
    pub fn watch_git(&self, root: FileRoot, cx: &mut App) -> Entity<GitWatch> {
        let existing = self.inner.state.borrow().git.get(&root).cloned();
        if let Some(watch) = existing.and_then(|weak| weak.upgrade()) {
            return watch;
        }
        let owner = Rc::downgrade(&self.inner);
        let watch = cx.new(|cx| {
            cx.on_release(move |watch: &mut GitWatch, cx| {
                if let Some(inner) = owner.upgrade() {
                    Client { inner }.release_git(watch.root(), cx);
                }
            })
            .detach();
            GitWatch::new(root)
        });
        let weak = watch.downgrade();
        self.inner.state.borrow_mut().git.insert(root, weak);
        let subscribe = ClientMessage::Subscribe {
            stream: Stream::Git { root },
            since: None,
        };
        self.inner.send_if_connected(subscribe, cx);
        watch
    }

    fn release_git(&self, root: FileRoot, cx: &App) {
        let mut state = self.inner.state.borrow_mut();
        let released = (state.git.get(&root)).is_some_and(|weak| weak.upgrade().is_none());
        if !released {
            return;
        }
        state.git.remove(&root);
        drop(state);
        let stream = Stream::Git { root };
        self.inner
            .send_if_connected(ClientMessage::Unsubscribe { stream }, cx);
    }

    // A new shell in `root`, the host's home folder without one. It starts once there's a
    // connection; `TerminalEvent`s say how it goes.
    pub fn open_terminal(
        &self,
        root: Option<FileRoot>,
        size: TerminalSize,
        cx: &mut App,
    ) -> Entity<Terminal> {
        let id = TerminalId::generate();
        let terminal = cx.new(|cx| {
            cx.on_release(|terminal: &mut Terminal, cx| terminal.release(cx))
                .detach();
            Terminal::new(id, self.clone(), root, size, cx)
        });
        let mut state = self.inner.state.borrow_mut();
        state.terminals.insert(id, terminal.downgrade());
        let connected = state.connected;
        drop(state);
        if connected {
            terminal.update(cx, |terminal, cx| terminal.connected(cx));
        }
        terminal
    }

    pub(crate) fn request_terminal(
        &self,
        terminal_id: TerminalId,
        root: Option<FileRoot>,
        size: TerminalSize,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        let command = Command::OpenTerminal {
            terminal_id,
            root,
            size,
        };
        self.request_as(command, cx, ok)
    }

    pub(crate) fn close_terminal(&self, terminal_id: TerminalId, cx: &App) {
        self.request(Command::CloseTerminal { terminal_id }, cx)
            .detach();
    }

    pub(crate) fn forget_terminal(&self, terminal_id: TerminalId) {
        self.inner.state.borrow_mut().terminals.remove(&terminal_id);
    }

    pub(crate) fn unsubscribe(&self, stream: Stream, cx: &App) {
        self.inner
            .send_if_connected(ClientMessage::Unsubscribe { stream }, cx);
    }

    pub(crate) fn outbox(&self) -> Option<mpsc::Sender<ClientMessage>> {
        let state = self.inner.state.borrow();
        state.outbox.clone().filter(|_| state.connected)
    }

    pub fn project_icon(
        &self,
        project_id: ProjectId,
        cx: &App,
    ) -> Task<Result<Option<Arc<Image>>, ClientError>> {
        let request = self.request(Command::GetProjectIcon { project_id }, cx);
        cx.spawn(async move |_| {
            let icon = match request.await {
                Ok(Reply::ProjectIcon { icon }) => icon,
                Ok(_) => return Err(ClientError::UnexpectedReply),
                Err(ClientError::Command(error)) if error.code == ErrorCode::Unsupported => None,
                Err(error) => return Err(error),
            };
            Ok(icon.and_then(|icon| decode_icon(project_id, icon)))
        })
    }

    pub fn upload_attachment(
        &self,
        name: String,
        bytes: Vec<u8>,
        cx: &App,
    ) -> Task<Result<Attachment, ClientError>> {
        let client = self.clone();
        cx.spawn(async move |cx| {
            let encode = async move { BASE64_STANDARD.encode(bytes) };
            let data = cx.background_spawn(encode).await;
            let command = Command::UploadAttachment { name, data };
            match cx.update(|cx| client.request(command, cx)).await? {
                Reply::Attachment { attachment } => Ok(attachment),
                _ => Err(ClientError::UnexpectedReply),
            }
        })
    }

    pub fn attachment(&self, path: HostPath, cx: &App) -> Task<Result<Vec<u8>, ClientError>> {
        let request = self.request(Command::GetAttachment { path }, cx);
        cx.spawn(async move |cx| {
            let Reply::AttachmentData { data, .. } = request.await? else {
                return Err(ClientError::UnexpectedReply);
            };
            let decode = async move { BASE64_STANDARD.decode(data) };
            (cx.background_spawn(decode).await).map_err(|_| ClientError::UnexpectedReply)
        })
    }

    // `None` if it's not a format GPUI draws.
    pub fn attachment_image(
        &self,
        path: HostPath,
        cx: &App,
    ) -> Task<Result<Option<Arc<Image>>, ClientError>> {
        let request = self.request(Command::GetAttachment { path }, cx);
        cx.spawn(async move |cx| {
            let Reply::AttachmentData { media_type, data } = request.await? else {
                return Err(ClientError::UnexpectedReply);
            };
            decode_image(&media_type, data, cx).await
        })
    }

    // `None` if it's not a format GPUI draws.
    pub fn linked_image(
        &self,
        root: FileRoot,
        link: String,
        cx: &App,
    ) -> Task<Result<Option<LinkedImage>, ClientError>> {
        let request = self.request(Command::GetImage { root, link }, cx);
        cx.spawn(async move |cx| {
            let Reply::Image {
                media_type,
                data,
                width,
                height,
            } = request.await?
            else {
                return Err(ClientError::UnexpectedReply);
            };
            let image = decode_image(&media_type, data, cx).await?;
            Ok(image.map(|image| LinkedImage {
                image,
                width,
                height,
            }))
        })
    }

    fn request_as<T: 'static>(
        &self,
        command: Command,
        cx: &App,
        extract: impl FnOnce(Reply) -> Option<T> + 'static,
    ) -> Task<Result<T, ClientError>> {
        let request = self.request(command, cx);
        cx.spawn(async move |_| extract(request.await?).ok_or(ClientError::UnexpectedReply))
    }
}

fn project(reply: Reply) -> Option<Project> {
    match reply {
        Reply::Project { project } => Some(project),
        _ => None,
    }
}

fn ok(reply: Reply) -> Option<()> {
    matches!(reply, Reply::Ok).then_some(())
}

async fn decode_image(
    media_type: &str,
    data: String,
    cx: &AsyncApp,
) -> Result<Option<Arc<Image>>, ClientError> {
    let Some(format) = ImageFormat::from_mime_type(media_type) else {
        return Ok(None);
    };
    let decode = async move { BASE64_STANDARD.decode(data) };
    match cx.background_spawn(decode).await {
        Ok(bytes) => Ok(Some(Arc::new(Image::from_bytes(format, bytes)))),
        Err(_) => Err(ClientError::UnexpectedReply),
    }
}

fn decode_icon(project_id: ProjectId, icon: ProjectIcon) -> Option<Arc<Image>> {
    let format = match icon.media_type.as_str() {
        "image/x-icon" | "image/vnd.microsoft.icon" => Some(ImageFormat::Ico),
        media_type => ImageFormat::from_mime_type(media_type),
    };
    let Some(format) = format else {
        tracing::debug!(%project_id, media_type = icon.media_type, "unsupported project icon");
        return None;
    };
    match BASE64_STANDARD.decode(icon.data) {
        Ok(bytes) => Some(Arc::new(Image::from_bytes(format, bytes))),
        Err(error) => {
            tracing::warn!(%project_id, %error, "couldn't decode the project icon");
            None
        }
    }
}

fn thread(reply: Reply) -> Option<Thread> {
    match reply {
        Reply::Thread { thread } => Some(thread),
        _ => None,
    }
}

impl Inner {
    fn set_status(&self, status: ConnectionStatus, cx: &mut AsyncApp) {
        self.status.write(cx, status);
    }

    fn resolve(&self, id: RequestId, result: Result<Reply, ProtocolError>) {
        match self.state.borrow_mut().pending.remove(&id) {
            Some(reply) => _ = reply.send(result.map_err(ClientError::Command)),
            None => tracing::debug!(?id, "response to an unknown or timed-out request"),
        }
    }

    /// For messages sent outside the read loop: queued behind whatever is already on its way,
    /// and dropped while disconnected, since every `Welcome` resubscribes anyway.
    fn send_if_connected(&self, message: ClientMessage, cx: &App) {
        let outbox = {
            let state = self.state.borrow();
            match &state.outbox {
                Some(outbox) if state.connected => outbox.clone(),
                _ => return,
            }
        };
        if let Err(TrySendError::Full(message)) = outbox.try_send(message) {
            cx.spawn(async move |_| _ = outbox.send(message).await)
                .detach();
        }
    }

    fn terminal(&self, id: TerminalId) -> Option<Entity<Terminal>> {
        let state = self.state.borrow();
        state.terminals.get(&id).and_then(|weak| weak.upgrade())
    }

    fn open_terminals(&self) -> Vec<Entity<Terminal>> {
        let state = self.state.borrow();
        (state.terminals.values())
            .filter_map(|weak| weak.upgrade())
            .collect()
    }

    fn file_watch(&self, root: FileRoot) -> Option<Entity<FileWatch>> {
        let state = self.state.borrow();
        state.files.get(&root).and_then(|weak| weak.upgrade())
    }

    fn git_watch(&self, root: FileRoot) -> Option<Entity<GitWatch>> {
        let state = self.state.borrow();
        state.git.get(&root).and_then(|weak| weak.upgrade())
    }

    fn open_git_watches(&self) -> Vec<Entity<GitWatch>> {
        let mut state = self.state.borrow_mut();
        state.git.retain(|_, weak| weak.upgrade().is_some());
        (state.git.values())
            .filter_map(|weak| weak.upgrade())
            .collect()
    }

    fn open_file_watches(&self) -> Vec<Entity<FileWatch>> {
        let mut state = self.state.borrow_mut();
        state.files.retain(|_, weak| weak.upgrade().is_some());
        state
            .files
            .values()
            .filter_map(|weak| weak.upgrade())
            .collect()
    }

    fn thread_store(&self, thread_id: ThreadId) -> Option<Entity<ThreadStore>> {
        let state = self.state.borrow();
        state
            .threads
            .get(&thread_id)
            .and_then(|weak| weak.upgrade())
    }

    /// The stores still open, forgetting the ones that aren't.
    fn open_threads(&self) -> Vec<Entity<ThreadStore>> {
        let mut state = self.state.borrow_mut();
        state.threads.retain(|_, weak| weak.upgrade().is_some());
        state
            .threads
            .values()
            .filter_map(|weak| weak.upgrade())
            .collect()
    }

    /// Dropping the pending senders fails their requests with `Disconnected`.
    fn disconnect(&self) {
        let mut state = self.state.borrow_mut();
        state.outbox = None;
        state.connected = false;
        state.pending.clear();
    }
}

enum Ended {
    Closed {
        welcomed: bool,
        reason: Option<String>,
    },
    Rejected(ProtocolError),
    Refused(Refusal),
}

async fn run(
    transport: Box<dyn Transport>,
    info: ClientInfo,
    inner: Rc<Inner>,
    mut woken: futures::channel::mpsc::UnboundedReceiver<()>,
    cx: &mut AsyncApp,
) {
    let mut attempt = 0;
    let mut logged_error = None;
    loop {
        let ended = match transport.connect().await {
            Ok(connection) => {
                let keepalive = transport.keepalive();
                session(connection, keepalive, &info, &inner, cx).await
            }
            Err(TransportError::Refused(refusal)) => Ended::Refused(refusal),
            Err(TransportError::Io(error)) => {
                let reason = Some(error.to_string());
                if logged_error != reason {
                    tracing::warn!(%error, "couldn't connect to the host");
                    logged_error = reason.clone();
                }
                Ended::Closed {
                    welcomed: false,
                    reason,
                }
            }
        };
        if matches!(ended, Ended::Closed { welcomed: true, .. }) {
            logged_error = None;
        }
        attempt = match ended {
            Ended::Closed { welcomed: true, .. } => 1,
            Ended::Closed { .. } => attempt + 1,
            Ended::Rejected(_) | Ended::Refused(_) => 0,
        };
        // `None` waits for `reconnect_now` alone.
        let wait = match ended {
            Ended::Rejected(error) => {
                let reason = Some(error.to_string());
                if logged_error != reason {
                    tracing::warn!(%error, "host rejected the connection");
                    logged_error = reason;
                }
                let fatal = error.code == ErrorCode::VersionMismatch;
                let error = ClientError::Rejected(error);
                inner.set_status(ConnectionStatus::Disconnected { error }, cx);
                (!fatal).then(|| backoff(1))
            }
            Ended::Refused(refusal) => {
                tracing::info!(%refusal, "the host can't be reached until something changes");
                let error = ClientError::Refused(refusal);
                inner.set_status(ConnectionStatus::Disconnected { error }, cx);
                None
            }
            Ended::Closed { reason, .. } => {
                inner.set_status(ConnectionStatus::Reconnecting { attempt, reason }, cx);
                Some(backoff(attempt))
            }
        };
        match wait {
            Some(delay) => {
                let timer = cx.background_executor().timer(delay);
                future::select(timer, woken.next()).await;
            }
            None => _ = woken.next().await,
        }
        while woken.try_recv().is_ok() {}
    }
}

fn backoff(attempt: u32) -> Duration {
    MIN_BACKOFF
        .saturating_mul(1 << attempt.saturating_sub(1).min(16))
        .min(MAX_BACKOFF)
}

async fn session(
    connection: Connection,
    keepalive: Option<Duration>,
    info: &ClientInfo,
    inner: &Inner,
    cx: &mut AsyncApp,
) -> Ended {
    let Connection { tx, mut rx } = connection;
    let hello = ClientMessage::Hello {
        version: ProtocolVersion::CURRENT,
        device_id: info.device_id,
        client_name: info.name.clone(),
        client_version: info.version.clone(),
    };
    if tx.send(hello).await.is_err() {
        return Ended::Closed {
            welcomed: false,
            reason: None,
        };
    }
    inner.state.borrow_mut().outbox = Some(tx.clone());

    let mut welcomed = false;
    let mut pinged = false;
    let closed = |welcomed| Ended::Closed {
        welcomed,
        reason: None,
    };
    let ended = 'session: loop {
        let message = match keepalive {
            None => rx.recv().await,
            Some(quiet) => {
                let wait = if pinged { PONG_TIMEOUT } else { quiet };
                let timer = cx.background_executor().timer(wait);
                match future::select(pin!(rx.recv()), timer).await {
                    Either::Left((message, _)) => message,
                    // A relay can stay up with the host behind it asleep or gone.
                    Either::Right(_) if pinged => {
                        break Ended::Closed {
                            welcomed,
                            reason: Some("the host stopped answering".into()),
                        };
                    }
                    Either::Right(_) => {
                        pinged = true;
                        if tx.send(ClientMessage::Ping).await.is_err() {
                            break closed(welcomed);
                        }
                        continue;
                    }
                }
            }
        };
        pinged = false;
        let Some(message) = message else {
            break closed(welcomed);
        };
        let mut batch = vec![message];
        while batch.len() < MAX_BATCH {
            let Ok(message) = rx.try_recv() else {
                break;
            };
            batch.push(message);
        }
        let mut run = Vec::new();
        for message in batch {
            match message {
                HostMessage::Welcome {
                    host_id, host_name, ..
                } => {
                    let resubscribe = apply_run(inner, std::mem::take(&mut run), cx);
                    if !resubscribe_threads(&tx, resubscribe).await {
                        break 'session closed(welcomed);
                    }
                    tracing::info!(?host_id, host_name, "connected to the host");
                    welcomed = true;
                    inner.state.borrow_mut().connected = true;
                    inner.set_status(ConnectionStatus::Connected { host_id, host_name }, cx);
                    if subscribe_all(inner, &tx, cx).await.is_err() {
                        break 'session closed(welcomed);
                    }
                }
                HostMessage::Rejected { error } => {
                    apply_run(inner, std::mem::take(&mut run), cx);
                    break 'session Ended::Rejected(error);
                }
                message => run.push(message),
            }
        }
        let resubscribe = apply_run(inner, run, cx);
        if !resubscribe_threads(&tx, resubscribe).await {
            break closed(welcomed);
        }
    };
    inner.disconnect();
    ended
}

// One update for the whole run, so each entity notifies its observers once per batch.
fn apply_run(inner: &Inner, run: Vec<HostMessage>, cx: &mut AsyncApp) -> Vec<(ThreadId, Seq)> {
    cx.update(|cx| {
        let mut resubscribe = Vec::new();
        for message in run {
            match message {
                HostMessage::Response { id, result } => inner.resolve(id, result),
                HostMessage::HostSnapshot { state } => {
                    inner
                        .host_store
                        .update(cx, |store, cx| store.apply_snapshot(state, cx));
                }
                HostMessage::HostEvent { event } => {
                    inner
                        .host_store
                        .update(cx, |store, cx| store.apply_event(&event, cx));
                }
                HostMessage::ThreadSnapshot { thread_id, state } => {
                    if let Some(store) = inner.thread_store(thread_id) {
                        store.update(cx, |store, cx| store.apply_snapshot(state, cx));
                    }
                }
                HostMessage::ThreadEvent {
                    thread_id,
                    seq,
                    event,
                } => {
                    let since = inner.thread_store(thread_id).and_then(|store| {
                        store.update(cx, |store, cx| store.apply_event(seq, &event, cx))
                    });
                    resubscribe.extend(since.map(|since| (thread_id, since)));
                }
                HostMessage::ThreadDelta { thread_id, delta } => {
                    if let Some(store) = inner.thread_store(thread_id) {
                        store.update(cx, |store, cx| store.apply_delta(&delta, cx));
                    }
                }
                HostMessage::FilesChanged {
                    root,
                    paths,
                    rescan,
                } => {
                    if let Some(watch) = inner.file_watch(root) {
                        watch.update(cx, |_, cx| cx.emit(FilesChanged { paths, rescan }));
                    }
                }
                HostMessage::GitHead { root, head } => {
                    if let Some(watch) = inner.git_watch(root) {
                        watch.update(cx, |watch, cx| watch.set_head(head, cx));
                    }
                }
                HostMessage::TerminalOutput {
                    terminal_id,
                    seq,
                    data,
                    reset,
                    replay,
                } => {
                    if let Some(terminal) = inner.terminal(terminal_id) {
                        terminal.update(cx, |terminal, cx| {
                            terminal.output(seq, data.0, reset, replay, cx)
                        });
                    }
                }
                HostMessage::TerminalExited { terminal_id, code } => {
                    if let Some(terminal) = inner.terminal(terminal_id) {
                        terminal.update(cx, |terminal, cx| terminal.exited(code, cx));
                    }
                }
                HostMessage::Pong => {}
                HostMessage::Unknown => tracing::debug!("unknown message from the host"),
                HostMessage::Welcome { .. } | HostMessage::Rejected { .. } => {
                    unreachable!("the session handles these between runs")
                }
            }
        }
        resubscribe
    })
}

async fn resubscribe_threads(
    tx: &mpsc::Sender<ClientMessage>,
    threads: Vec<(ThreadId, Seq)>,
) -> bool {
    for (thread_id, since) in threads {
        if subscribe(tx, Stream::Thread { thread_id }, Some(since))
            .await
            .is_err()
        {
            return false;
        }
    }
    true
}

type Closed = mpsc::error::SendError<ClientMessage>;

async fn subscribe_all(
    inner: &Inner,
    tx: &mpsc::Sender<ClientMessage>,
    cx: &mut AsyncApp,
) -> Result<(), Closed> {
    subscribe(tx, Stream::Host, None).await?;
    for store in inner.open_threads() {
        let (thread_id, since) =
            store.update(cx, |store, _| (store.thread_id(), store.subscribe_since()));
        subscribe(tx, Stream::Thread { thread_id }, since).await?;
    }
    // Whatever changed while disconnected went unreported.
    for watch in inner.open_file_watches() {
        let root = watch.read_with(cx, |watch, _| watch.root());
        subscribe(tx, Stream::Files { root }, None).await?;
        watch.update(cx, |_, cx| {
            cx.emit(FilesChanged {
                paths: Vec::new(),
                rescan: true,
            })
        });
    }
    for watch in inner.open_git_watches() {
        let root = watch.read_with(cx, |watch, _| watch.root());
        subscribe(tx, Stream::Git { root }, None).await?;
    }
    for terminal in inner.open_terminals() {
        terminal.update(cx, |terminal, cx| terminal.connected(cx));
    }
    Ok(())
}

async fn subscribe(
    tx: &mpsc::Sender<ClientMessage>,
    stream: Stream,
    since: Option<Seq>,
) -> Result<(), Closed> {
    tx.send(ClientMessage::Subscribe { stream, since }).await
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        io,
        sync::{Arc, Mutex},
    };

    use futures::{FutureExt, future::BoxFuture};
    use gpui::TestAppContext;

    use super::*;
    use crate::TransportError;

    #[derive(Clone, Default)]
    struct FakeTransport {
        connections: Arc<Mutex<VecDeque<Connection>>>,
        attempts: Arc<Mutex<u32>>,
        refusal: Arc<Mutex<Option<Refusal>>>,
        keepalive: Option<Duration>,
    }

    impl FakeTransport {
        fn push(&self) -> FakeHost {
            let (client_tx, client_rx) = mpsc::channel(16);
            let (host_tx, host_rx) = mpsc::channel(16);
            self.connections.lock().unwrap().push_back(Connection {
                tx: client_tx,
                rx: host_rx,
            });
            FakeHost {
                rx: client_rx,
                tx: host_tx,
            }
        }

        fn attempts(&self) -> u32 {
            *self.attempts.lock().unwrap()
        }
    }

    impl Transport for FakeTransport {
        fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
            *self.attempts.lock().unwrap() += 1;
            if let Some(refusal) = *self.refusal.lock().unwrap() {
                return async move { Err(TransportError::Refused(refusal)) }.boxed();
            }
            let next = self.connections.lock().unwrap().pop_front();
            async move { next.ok_or_else(|| io::Error::from(io::ErrorKind::ConnectionRefused).into()) }
                .boxed()
        }

        fn keepalive(&self) -> Option<Duration> {
            self.keepalive
        }
    }

    struct FakeHost {
        rx: mpsc::Receiver<ClientMessage>,
        tx: mpsc::Sender<HostMessage>,
    }

    impl FakeHost {
        fn recv(&mut self) -> ClientMessage {
            self.rx.try_recv().expect("a message from the client")
        }

        fn send(&self, message: HostMessage) {
            self.tx.try_send(message).unwrap();
        }

        fn welcome(&mut self) {
            assert!(matches!(self.recv(), ClientMessage::Hello { .. }));
            self.send(HostMessage::Welcome {
                version: ProtocolVersion::CURRENT,
                host_id: DeviceId::generate(),
                host_name: "test host".into(),
                host_version: "0.0.0".into(),
            });
        }

        fn subscribed_host(&mut self) {
            match self.recv() {
                ClientMessage::Subscribe {
                    stream: Stream::Host,
                    since: None,
                } => {}
                other => panic!("expected a host subscription, got {other:?}"),
            }
        }

        fn subscribed_thread(&mut self, thread_id: ThreadId) -> Option<Seq> {
            match self.recv() {
                ClientMessage::Subscribe {
                    stream: Stream::Thread { thread_id: id },
                    since,
                } if id == thread_id => since,
                other => panic!("expected a subscription to {thread_id:?}, got {other:?}"),
            }
        }

        fn request_id(&mut self) -> RequestId {
            match self.recv() {
                ClientMessage::Request { id, .. } => id,
                other => panic!("expected a request, got {other:?}"),
            }
        }

        fn respond(&self, id: RequestId, result: Result<Reply, ProtocolError>) {
            self.send(HostMessage::Response { id, result });
        }
    }

    fn start(cx: &mut TestAppContext) -> (FakeTransport, FakeHost) {
        start_with(FakeTransport::default(), cx)
    }

    fn start_with(transport: FakeTransport, cx: &mut TestAppContext) -> (FakeTransport, FakeHost) {
        let host = transport.push();
        let info = ClientInfo {
            device_id: DeviceId::generate(),
            name: "test".into(),
            version: "0.0.0".into(),
        };
        let host_info = HostInfo {
            id: DeviceId::generate(),
            name: "test host".into(),
            local: true,
        };
        cx.update(|cx| crate::init(host_info, transport.clone(), info, cx));
        cx.run_until_parked();
        (transport, host)
    }

    fn connect(host: &mut FakeHost, cx: &mut TestAppContext) {
        host.welcome();
        cx.run_until_parked();
        host.subscribed_host();
    }

    fn status(cx: &mut TestAppContext) -> ConnectionStatus {
        cx.update(|cx| Client::local(cx).status().read(cx).clone())
    }

    #[gpui::test]
    fn welcome_connects(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        assert_eq!(status(cx), ConnectionStatus::Connecting);
        connect(&mut host, cx);
        assert!(matches!(
            status(cx),
            ConnectionStatus::Connected { host_name, .. } if host_name == "test host"
        ));
    }

    #[gpui::test]
    fn version_mismatch_stops_retrying(cx: &mut TestAppContext) {
        let (transport, mut host) = start(cx);
        host.recv();
        let error = ProtocolError::new(ErrorCode::VersionMismatch, "too old");
        host.send(HostMessage::Rejected {
            error: error.clone(),
        });
        drop(host);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
        assert_eq!(
            status(cx),
            ConnectionStatus::Disconnected {
                error: ClientError::Rejected(error)
            }
        );
        assert_eq!(transport.attempts(), 1);
    }

    #[gpui::test]
    fn other_rejections_retry(cx: &mut TestAppContext) {
        let (transport, mut host) = start(cx);
        host.recv();
        let error = ProtocolError::new(ErrorCode::Internal, "not ready");
        host.send(HostMessage::Rejected {
            error: error.clone(),
        });
        let mut next = transport.push();
        drop(host);
        cx.run_until_parked();
        assert_eq!(
            status(cx),
            ConnectionStatus::Disconnected {
                error: ClientError::Rejected(error)
            }
        );

        cx.executor().advance_clock(backoff(1));
        cx.run_until_parked();
        assert_eq!(transport.attempts(), 2);
        connect(&mut next, cx);
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
    }

    #[gpui::test]
    async fn replies_match_by_request_id(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        connect(&mut host, cx);

        let harnesses = cx.update(|cx| Client::local(cx).list_harnesses(cx));
        let removed = cx.update(|cx| Client::local(cx).remove_project(ProjectId::generate(), cx));
        cx.run_until_parked();
        let first = host.request_id();
        let second = host.request_id();
        let error = ProtocolError::new(ErrorCode::NotFound, "no such project");
        host.respond(second, Err(error.clone()));
        host.respond(first, Ok(Reply::Harnesses { harnesses: vec![] }));

        assert_eq!(removed.await, Err(ClientError::Command(error)));
        assert_eq!(harnesses.await, Ok(vec![]));
    }

    #[gpui::test]
    async fn wrong_reply_type_is_unexpected(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        connect(&mut host, cx);

        let harnesses = cx.update(|cx| Client::local(cx).list_harnesses(cx));
        cx.run_until_parked();
        let id = host.request_id();
        host.respond(id, Ok(Reply::Ok));
        assert_eq!(harnesses.await, Err(ClientError::UnexpectedReply));
    }

    #[gpui::test]
    async fn requests_time_out(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        connect(&mut host, cx);

        let request = cx.update(|cx| Client::local(cx).list_harnesses(cx));
        cx.run_until_parked();
        let id = host.request_id();
        cx.executor().advance_clock(REQUEST_TIMEOUT);
        assert_eq!(request.await, Err(ClientError::Timeout));

        host.respond(id, Ok(Reply::Harnesses { harnesses: vec![] }));
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn disconnect_fails_pending_and_reconnects(cx: &mut TestAppContext) {
        let (transport, mut host) = start(cx);
        connect(&mut host, cx);

        let request = cx.update(|cx| Client::local(cx).list_harnesses(cx));
        cx.run_until_parked();
        host.request_id();
        let mut next = transport.push();
        drop(host);
        assert_eq!(request.await, Err(ClientError::Disconnected));
        cx.run_until_parked();
        assert_eq!(
            status(cx),
            ConnectionStatus::Reconnecting {
                attempt: 1,
                reason: None
            }
        );

        let rejected = cx.update(|cx| Client::local(cx).list_harnesses(cx));
        assert_eq!(rejected.await, Err(ClientError::Disconnected));

        cx.executor().advance_clock(MAX_BACKOFF);
        cx.run_until_parked();
        connect(&mut next, cx);
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
        assert_eq!(transport.attempts(), 2);
    }

    fn project(name: &str) -> Project {
        Project {
            id: ProjectId::generate(),
            name: name.into(),
            root: format!("/repos/{name}").into(),
            created_at: protocol::Timestamp(0),
            custom_icon: false,
            secrets: Vec::new(),
        }
    }

    fn host_projects(cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            let store = Client::local(cx).host_store();
            let names = store.read(cx).projects().iter().map(|p| p.name.clone());
            names.collect()
        })
    }

    #[gpui::test]
    fn host_stream_feeds_the_store(cx: &mut TestAppContext) {
        let (transport, mut host) = start(cx);
        connect(&mut host, cx);

        let state = protocol::HostState {
            projects: vec![project("a")],
            threads: vec![],
            harnesses: vec![],
        };
        host.send(HostMessage::HostSnapshot { state });
        let event = |name| protocol::HostEvent::ProjectAdded(project(name));
        host.send(HostMessage::HostEvent { event: event("b") });
        cx.run_until_parked();
        assert_eq!(host_projects(cx), ["a", "b"]);

        let mut next = transport.push();
        drop(host);
        cx.run_until_parked();
        cx.executor().advance_clock(MAX_BACKOFF);
        cx.run_until_parked();
        connect(&mut next, cx);
        assert_eq!(host_projects(cx), ["a", "b"]);

        let state = protocol::HostState {
            projects: vec![project("c")],
            threads: vec![],
            harnesses: vec![],
        };
        next.send(HostMessage::HostSnapshot { state });
        cx.run_until_parked();
        assert_eq!(host_projects(cx), ["c"]);
    }

    fn open(thread_id: ThreadId, cx: &mut TestAppContext) -> Entity<ThreadStore> {
        cx.update(|cx| Client::local(cx).open_thread(thread_id, cx))
    }

    #[gpui::test]
    fn open_thread_is_shared_and_unsubscribes(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        connect(&mut host, cx);
        let thread_id = ThreadId::generate();

        let first = open(thread_id, cx);
        let second = open(thread_id, cx);
        assert_eq!(first.entity_id(), second.entity_id());
        cx.run_until_parked();
        assert_eq!(host.subscribed_thread(thread_id), None);
        assert!(host.rx.try_recv().is_err());

        drop(first);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(host.rx.try_recv().is_err());

        drop(second);
        cx.update(|_| {});
        cx.run_until_parked();
        assert_eq!(
            host.recv(),
            ClientMessage::Unsubscribe {
                stream: Stream::Thread { thread_id }
            }
        );

        let _reopened = open(thread_id, cx);
        cx.run_until_parked();
        assert_eq!(host.subscribed_thread(thread_id), None);
    }

    #[gpui::test]
    fn thread_stream_feeds_the_store(cx: &mut TestAppContext) {
        use protocol::{
            Item, ItemKind, ItemStatus, SessionId, ThreadDelta, ThreadEvent, ThreadState,
        };

        let (transport, mut host) = start(cx);
        let thread_id = ThreadId::generate();
        let store = open(thread_id, cx);
        cx.run_until_parked();
        connect(&mut host, cx);
        assert_eq!(host.subscribed_thread(thread_id), None);
        assert!(store.read_with(cx, |store, _| store.is_loading()));

        let mut state = ThreadState::new(thread_id);
        state.seq = Seq(5);
        host.send(HostMessage::ThreadSnapshot { thread_id, state });
        let kind = ItemKind::AssistantMessage {
            text: String::new(),
        };
        let item = Item::new(SessionId::generate(), None, ItemStatus::InProgress, kind);
        host.send(HostMessage::ThreadEvent {
            thread_id,
            seq: Seq(6),
            event: ThreadEvent::ItemStarted(item.clone()),
        });
        host.send(HostMessage::ThreadDelta {
            thread_id,
            delta: ThreadDelta::Text {
                item_id: item.id,
                text: "hi".into(),
            },
        });
        cx.run_until_parked();
        store.read_with(cx, |store, _| {
            assert!(!store.is_loading());
            let text = ItemKind::AssistantMessage { text: "hi".into() };
            assert_eq!(store.items()[0].kind, text);
        });

        host.send(HostMessage::ThreadEvent {
            thread_id,
            seq: Seq(8),
            event: ThreadEvent::Unknown,
        });
        cx.run_until_parked();
        assert_eq!(host.subscribed_thread(thread_id), Some(Seq(6)));

        let mut next = transport.push();
        drop(host);
        cx.run_until_parked();
        cx.executor().advance_clock(MAX_BACKOFF);
        cx.run_until_parked();
        connect(&mut next, cx);
        assert_eq!(next.subscribed_thread(thread_id), Some(Seq(6)));
    }

    fn streaming_thread(
        cx: &mut TestAppContext,
    ) -> (FakeHost, ThreadId, Entity<ThreadStore>, protocol::ItemId) {
        use protocol::{Item, ItemKind, ItemStatus, SessionId, ThreadEvent, ThreadState};

        let (_transport, mut host) = start(cx);
        let thread_id = ThreadId::generate();
        let store = open(thread_id, cx);
        cx.run_until_parked();
        connect(&mut host, cx);
        assert_eq!(host.subscribed_thread(thread_id), None);
        let mut state = ThreadState::new(thread_id);
        state.seq = Seq(5);
        host.send(HostMessage::ThreadSnapshot { thread_id, state });
        let kind = ItemKind::AssistantMessage {
            text: String::new(),
        };
        let item = Item::new(SessionId::generate(), None, ItemStatus::InProgress, kind);
        host.send(HostMessage::ThreadEvent {
            thread_id,
            seq: Seq(6),
            event: ThreadEvent::ItemStarted(item.clone()),
        });
        cx.run_until_parked();
        (host, thread_id, store, item.id)
    }

    #[gpui::test]
    fn a_batch_notifies_once_and_applies_in_order(cx: &mut TestAppContext) {
        use protocol::{ItemKind, ThreadDelta};

        let (mut host, thread_id, store, item_id) = streaming_thread(cx);
        let notified = Rc::new(std::cell::Cell::new(0));
        cx.update(|cx| {
            let notified = notified.clone();
            cx.observe(&store, move |_, _| notified.set(notified.get() + 1))
                .detach();
        });
        for text in ["a", "b", "c"] {
            host.send(HostMessage::ThreadDelta {
                thread_id,
                delta: ThreadDelta::Text {
                    item_id,
                    text: text.into(),
                },
            });
        }
        cx.run_until_parked();
        assert_eq!(notified.get(), 1);
        store.read_with(cx, |store, _| {
            let text = ItemKind::AssistantMessage { text: "abc".into() };
            assert_eq!(store.items()[0].kind, text);
        });
    }

    #[gpui::test]
    fn a_gap_in_a_batch_resubscribes_after_it(cx: &mut TestAppContext) {
        use protocol::{ItemKind, ThreadDelta, ThreadEvent};

        let (mut host, thread_id, store, item_id) = streaming_thread(cx);
        let delta = |text: &str| HostMessage::ThreadDelta {
            thread_id,
            delta: ThreadDelta::Text {
                item_id,
                text: text.into(),
            },
        };
        host.send(delta("a"));
        host.send(HostMessage::ThreadEvent {
            thread_id,
            seq: Seq(8),
            event: ThreadEvent::Unknown,
        });
        host.send(delta("b"));
        cx.run_until_parked();
        assert_eq!(host.subscribed_thread(thread_id), Some(Seq(6)));
        store.read_with(cx, |store, _| {
            let text = ItemKind::AssistantMessage { text: "ab".into() };
            assert_eq!(store.items()[0].kind, text);
        });
    }

    #[gpui::test]
    fn file_watches_forward_changes_and_rescan_after_a_reconnect(cx: &mut TestAppContext) {
        let (transport, mut host) = start(cx);
        connect(&mut host, cx);
        let root = FileRoot {
            project_id: ProjectId::generate(),
            thread_id: None,
        };
        let subscribed = ClientMessage::Subscribe {
            stream: Stream::Files { root },
            since: None,
        };

        let watch = cx.update(|cx| Client::local(cx).watch_files(root, cx));
        let again = cx.update(|cx| Client::local(cx).watch_files(root, cx));
        assert_eq!(watch.entity_id(), again.entity_id());
        drop(again);
        cx.run_until_parked();
        assert_eq!(host.recv(), subscribed);
        assert!(host.rx.try_recv().is_err());
        let seen = Rc::new(RefCell::new(Vec::new()));
        let _seeing = cx.update(|cx| {
            let seen = seen.clone();
            cx.subscribe(&watch, move |_, event: &FilesChanged, _| {
                seen.borrow_mut().push((event.paths.clone(), event.rescan));
            })
        });
        host.send(HostMessage::FilesChanged {
            root,
            paths: vec!["src".into()],
            rescan: false,
        });
        cx.run_until_parked();
        assert_eq!(*seen.borrow(), [(vec!["src".to_owned()], false)]);

        let mut next = transport.push();
        drop(host);
        cx.run_until_parked();
        cx.executor().advance_clock(MAX_BACKOFF);
        cx.run_until_parked();
        connect(&mut next, cx);
        assert_eq!(next.recv(), subscribed);
        assert_eq!(seen.borrow().last(), Some(&(Vec::new(), true)));

        drop(watch);
        cx.update(|_| {});
        cx.run_until_parked();
        assert_eq!(
            next.recv(),
            ClientMessage::Unsubscribe {
                stream: Stream::Files { root }
            }
        );
    }

    #[gpui::test]
    fn git_watches_keep_the_head_and_resubscribe_after_a_reconnect(cx: &mut TestAppContext) {
        let (transport, mut host) = start(cx);
        connect(&mut host, cx);
        let root = FileRoot {
            project_id: ProjectId::generate(),
            thread_id: None,
        };
        let subscribed = ClientMessage::Subscribe {
            stream: Stream::Git { root },
            since: None,
        };
        let on = |branch: &str| protocol::GitHead {
            branch: Some(branch.into()),
            commit: None,
        };

        let watch = cx.update(|cx| Client::local(cx).watch_git(root, cx));
        let again = cx.update(|cx| Client::local(cx).watch_git(root, cx));
        assert_eq!(watch.entity_id(), again.entity_id());
        drop(again);
        cx.run_until_parked();
        assert_eq!(host.recv(), subscribed);
        assert_eq!(watch.read_with(cx, |watch, _| watch.head().cloned()), None);
        host.send(HostMessage::GitHead {
            root,
            head: Some(on("main")),
        });
        cx.run_until_parked();
        let head = watch.read_with(cx, |watch, _| watch.head().cloned());
        assert_eq!(head, Some(on("main")));

        let mut next = transport.push();
        drop(host);
        cx.run_until_parked();
        cx.executor().advance_clock(MAX_BACKOFF);
        cx.run_until_parked();
        connect(&mut next, cx);
        assert_eq!(next.recv(), subscribed);
        let head = watch.read_with(cx, |watch, _| watch.head().cloned());
        assert_eq!(head, Some(on("main")), "kept while away");

        drop(watch);
        cx.update(|_| {});
        cx.run_until_parked();
        assert_eq!(
            next.recv(),
            ClientMessage::Unsubscribe {
                stream: Stream::Git { root }
            }
        );
    }

    #[gpui::test]
    fn a_quiet_host_gets_pinged_and_one_that_never_answers_is_dropped(cx: &mut TestAppContext) {
        let keepalive = Duration::from_secs(15);
        let transport = FakeTransport {
            keepalive: Some(keepalive),
            ..FakeTransport::default()
        };
        let (transport, mut host) = start_with(transport, cx);
        connect(&mut host, cx);

        cx.executor().advance_clock(keepalive);
        cx.run_until_parked();
        assert_eq!(host.recv(), ClientMessage::Ping);
        host.send(HostMessage::Pong);
        cx.run_until_parked();
        // The answer starts the quiet time over.
        cx.executor().advance_clock(PONG_TIMEOUT);
        cx.run_until_parked();
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
        assert!(host.rx.try_recv().is_err());

        cx.executor().advance_clock(keepalive - PONG_TIMEOUT);
        cx.run_until_parked();
        assert_eq!(host.recv(), ClientMessage::Ping);
        cx.executor().advance_clock(PONG_TIMEOUT);
        cx.run_until_parked();
        assert_eq!(
            status(cx),
            ConnectionStatus::Reconnecting {
                attempt: 1,
                reason: Some("the host stopped answering".into()),
            }
        );
        assert_eq!(transport.attempts(), 1);
    }

    #[gpui::test]
    fn a_refusal_waits_for_reconnect_now(cx: &mut TestAppContext) {
        let transport = FakeTransport::default();
        *transport.refusal.lock().unwrap() = Some(Refusal::Revoked);
        let (transport, mut host) = start_with(transport, cx);
        assert_eq!(
            status(cx),
            ConnectionStatus::Disconnected {
                error: ClientError::Refused(Refusal::Revoked),
            }
        );
        cx.executor().advance_clock(MAX_BACKOFF * 10);
        cx.run_until_parked();
        assert_eq!(transport.attempts(), 1);

        *transport.refusal.lock().unwrap() = None;
        cx.update(|cx| Client::local(cx).reconnect_now());
        cx.run_until_parked();
        assert_eq!(transport.attempts(), 2);
        connect(&mut host, cx);
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
    }

    #[gpui::test]
    fn reconnect_now_cuts_the_wait_short(cx: &mut TestAppContext) {
        let (transport, host) = start(cx);
        drop(host);
        cx.run_until_parked();
        cx.executor().advance_clock(MAX_BACKOFF);
        cx.run_until_parked();
        let attempts = transport.attempts();
        assert!(matches!(status(cx), ConnectionStatus::Reconnecting { .. }));

        let mut host = transport.push();
        cx.update(|cx| Client::local(cx).reconnect_now());
        cx.update(|cx| Client::local(cx).reconnect_now());
        cx.run_until_parked();
        assert_eq!(transport.attempts(), attempts + 1);
        connect(&mut host, cx);
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
    }

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        let secs: Vec<f64> = (1..=7).map(|n| backoff(n).as_secs_f64()).collect();
        assert_eq!(secs, [0.5, 1.0, 2.0, 4.0, 8.0, 10.0, 10.0]);
        assert_eq!(backoff(u32::MAX), MAX_BACKOFF);
    }

    #[gpui::test]
    async fn reconnect_resubscribes_everything(cx: &mut TestAppContext) {
        use protocol::{HostState, ThreadState};

        let (transport, mut host) = start(cx);
        connect(&mut host, cx);
        let thread_id = ThreadId::generate();
        let store = open(thread_id, cx);
        cx.run_until_parked();
        host.subscribed_thread(thread_id);
        host.send(HostMessage::HostSnapshot {
            state: HostState::default(),
        });
        let mut state = ThreadState::new(thread_id);
        state.seq = Seq(5);
        host.send(HostMessage::ThreadSnapshot { thread_id, state });
        let pending = cx.update(|cx| Client::local(cx).list_harnesses(cx));
        cx.run_until_parked();
        host.request_id();

        drop(host);
        assert_eq!(pending.await, Err(ClientError::Disconnected));
        cx.run_until_parked();
        assert_eq!(
            status(cx),
            ConnectionStatus::Reconnecting {
                attempt: 1,
                reason: None
            }
        );

        cx.executor().advance_clock(backoff(1));
        cx.run_until_parked();
        assert_eq!(transport.attempts(), 2);
        assert_eq!(
            status(cx),
            ConnectionStatus::Reconnecting {
                attempt: 2,
                reason: Some(io::Error::from(io::ErrorKind::ConnectionRefused).to_string()),
            }
        );

        let mut next = transport.push();
        cx.executor()
            .advance_clock(backoff(2) - Duration::from_millis(1));
        cx.run_until_parked();
        assert_eq!(transport.attempts(), 2);
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        assert_eq!(transport.attempts(), 3);

        connect(&mut next, cx);
        assert_eq!(next.subscribed_thread(thread_id), Some(Seq(5)));
        assert!(next.rx.try_recv().is_err());
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
        assert!(!store.read_with(cx, |store, _| store.is_loading()));
    }

    const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

    type Events = Rc<RefCell<Vec<crate::TerminalEvent>>>;

    fn open_terminal(cx: &mut TestAppContext) -> (Entity<Terminal>, Events) {
        let events = Events::default();
        let terminal = cx.update(|cx| {
            let terminal = Client::local(cx).open_terminal(None, SIZE, cx);
            let events = events.clone();
            cx.subscribe(&terminal, move |_, event, _| {
                events.borrow_mut().push(event.clone())
            })
            .detach();
            terminal
        });
        cx.run_until_parked();
        (terminal, events)
    }

    fn opening(host: &mut FakeHost) -> (RequestId, TerminalId) {
        match host.recv() {
            ClientMessage::Request {
                id,
                command: Command::OpenTerminal { terminal_id, .. },
            } => (id, terminal_id),
            other => panic!("expected a terminal to open, got {other:?}"),
        }
    }

    #[gpui::test]
    fn a_terminal_survives_reconnecting(cx: &mut TestAppContext) {
        use crate::TerminalEvent;

        let (transport, mut host) = start(cx);
        let (terminal, events) = open_terminal(cx);
        connect(&mut host, cx);
        let (request, terminal_id) = opening(&mut host);
        let stream = Stream::Terminal { terminal_id };
        let size = TerminalSize { cols: 90, rows: 24 };
        terminal.update(cx, |terminal, _| {
            terminal.input(b"ls".to_vec());
            terminal.input(b"\r".to_vec());
            terminal.resize(size);
        });
        cx.run_until_parked();
        assert!(host.rx.try_recv().is_err());

        host.respond(request, Ok(Reply::Ok));
        cx.run_until_parked();
        let subscribe = |since| ClientMessage::Subscribe { stream, since };
        let resize = ClientMessage::ResizeTerminal { terminal_id, size };
        assert_eq!(host.recv(), subscribe(None));
        assert_eq!(host.recv(), resize);
        let data = protocol::TerminalData(b"ls\r".to_vec());
        assert_eq!(
            host.recv(),
            ClientMessage::TerminalInput { terminal_id, data }
        );

        host.send(HostMessage::TerminalOutput {
            terminal_id,
            seq: Seq(2),
            data: protocol::TerminalData(b"hi".to_vec()),
            reset: false,
            replay: false,
        });
        let mut next = transport.push();
        cx.run_until_parked();
        drop(host);
        cx.run_until_parked();
        cx.executor().advance_clock(MAX_BACKOFF);
        cx.run_until_parked();
        connect(&mut next, cx);
        assert_eq!(next.recv(), subscribe(Some(Seq(2))));
        assert_eq!(next.recv(), resize);

        next.send(HostMessage::TerminalExited {
            terminal_id,
            code: Some(1),
        });
        cx.run_until_parked();
        let output = TerminalEvent::Output {
            bytes: b"hi".to_vec(),
            reset: false,
            replay: false,
        };
        let exited = TerminalEvent::Exited { code: Some(1) };
        assert_eq!(*events.borrow(), [output, exited]);

        drop(terminal);
        cx.update(|_| {});
        cx.run_until_parked();
        assert_eq!(next.recv(), ClientMessage::Unsubscribe { stream });
        assert!(matches!(
            next.recv(),
            ClientMessage::Request { command: Command::CloseTerminal { terminal_id: id }, .. }
                if id == terminal_id
        ));
    }

    #[gpui::test]
    fn a_terminal_dropped_while_opening_is_closed(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        connect(&mut host, cx);
        let (terminal, _events) = open_terminal(cx);
        let (request, terminal_id) = opening(&mut host);
        drop(terminal);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(host.rx.try_recv().is_err());
        host.respond(request, Ok(Reply::Ok));
        cx.run_until_parked();
        assert!(matches!(
            host.recv(),
            ClientMessage::Request { command: Command::CloseTerminal { terminal_id: id }, .. }
                if id == terminal_id
        ));
    }

    #[gpui::test]
    fn a_terminal_that_cannot_open_says_why(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        connect(&mut host, cx);
        let (_terminal, events) = open_terminal(cx);
        let (request, _) = opening(&mut host);
        let error = ProtocolError::new(ErrorCode::Unsupported, "unknown command");
        host.respond(request, Err(error.clone()));
        cx.run_until_parked();
        let error = ClientError::Command(error);
        assert_eq!(*events.borrow(), [crate::TerminalEvent::Failed { error }]);
    }
}
