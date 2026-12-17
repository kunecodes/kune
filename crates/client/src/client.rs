use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use futures::{
    channel::oneshot,
    future::{self, Either},
};
use gpui::{App, AppContext, AsyncApp, Entity, Image, ImageFormat, Task, WeakEntity};
use protocol::{
    ApprovalDecision, ApprovalId, Attachment, ClientMessage, Command, ContentBlock, DeviceId,
    DirEntry, ErrorCode, FileMatches, FileRoot, HarnessId, HarnessInfo, HostMessage, HostPath,
    Project, ProjectIcon, ProjectId, ProtocolError, ProtocolVersion, Reply, RequestId, RunConfig,
    Seq, Skill, Stream, Thread, ThreadId,
};
use tokio::sync::mpsc::{self, error::TrySendError};

use crate::{ClientError, Connection, HostStore, Hosts, ThreadStore, Transport};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MIN_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct ClientInfo {
    pub device_id: DeviceId,
    pub name: String,
    pub version: String,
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
    },
    Disconnected {
        error: ClientError,
    },
}

// Reconnects on its own, except after a version mismatch or `stop`.
#[derive(Clone)]
pub struct Client {
    inner: Rc<Inner>,
}

struct Inner {
    host_id: DeviceId,
    status: Entity<ConnectionStatus>,
    host_store: Entity<HostStore>,
    state: RefCell<State>,
    run: RefCell<Option<Task<()>>>,
}

#[derive(Default)]
struct State {
    outbox: Option<mpsc::Sender<ClientMessage>>,
    pending: HashMap<RequestId, Pending>,
    /// Set from `Welcome` until the connection closes.
    connected: bool,
    threads: HashMap<ThreadId, WeakEntity<ThreadStore>>,
}

// Kept across a reconnect and sent again with the same ID: the host answers a repeat from
// what it remembers instead of running the command twice.
struct Pending {
    command: Command,
    reply: oneshot::Sender<Result<Reply, ClientError>>,
}

impl Client {
    pub(crate) fn start(
        host_id: DeviceId,
        transport: impl Transport,
        info: ClientInfo,
        cx: &mut App,
    ) -> Client {
        let inner = Rc::new(Inner {
            host_id,
            status: cx.new(|_| ConnectionStatus::Connecting),
            host_store: cx.new(|_| HostStore::default()),
            state: RefCell::default(),
            run: RefCell::default(),
        });
        let run = cx.spawn({
            let inner = inner.clone();
            async move |cx| run(Box::new(transport), info, inner, cx).await
        });
        *inner.run.borrow_mut() = Some(run);
        Client { inner }
    }

    // This device's own host.
    pub fn local(cx: &App) -> Client {
        Hosts::global(cx).read(cx).local().clone()
    }

    // The client of the host that has the thread, or the local one if no host has it (yet).
    pub fn for_thread(thread_id: ThreadId, cx: &App) -> Client {
        let hosts = Hosts::global(cx).read(cx);
        hosts
            .clients()
            .find(|client| client.host_store().read(cx).thread(thread_id).is_some())
            .unwrap_or(hosts.local())
            .clone()
    }

    pub fn for_project(project_id: ProjectId, cx: &App) -> Client {
        let hosts = Hosts::global(cx).read(cx);
        hosts
            .clients()
            .find(|client| client.host_store().read(cx).project(project_id).is_some())
            .unwrap_or(hosts.local())
            .clone()
    }

    pub fn host_id(&self) -> DeviceId {
        self.inner.host_id
    }

    pub fn same(&self, other: &Client) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    // Hangs up for good; requests fail with `Disconnected` from here on.
    pub(crate) fn stop(&self, cx: &mut App) {
        drop(self.inner.run.borrow_mut().take());
        self.inner.disconnect();
        self.inner.fail_pending();
        let error = ClientError::Disconnected;
        self.inner.status.update(cx, |status, cx| {
            *status = ConnectionStatus::Disconnected { error };
            cx.notify();
        });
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
        let weak = Rc::downgrade(&self.inner);
        let store = cx.new(|cx| {
            cx.on_release(move |store: &mut ThreadStore, cx| {
                if let Some(inner) = Weak::upgrade(&weak) {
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
    /// right away while there's no connection, and with `Timeout` if no reply comes. A request
    /// on its way when the connection drops goes again after the next `Welcome`.
    pub fn request(&self, command: Command, cx: &App) -> Task<Result<Reply, ClientError>> {
        let Some(outbox) = self.inner.state.borrow().outbox.clone() else {
            return Task::ready(Err(ClientError::Disconnected));
        };
        let id = RequestId::generate();
        let (reply_tx, reply_rx) = oneshot::channel();
        let pending = Pending {
            command: command.clone(),
            reply: reply_tx,
        };
        self.inner.state.borrow_mut().pending.insert(id, pending);
        let timeout = cx.background_executor().timer(REQUEST_TIMEOUT);
        let inner = self.inner.clone();
        cx.spawn(async move |_| {
            // A connection that closed in the meantime is fine: the next `Welcome` sends it.
            _ = outbox.send(ClientMessage::Request { id, command }).await;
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
        self.request_as(
            Command::CreateProject { root, name },
            cx,
            |reply| match reply {
                Reply::Project { project } => Some(project),
                _ => None,
            },
        )
    }

    pub fn remove_project(&self, project_id: ProjectId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::RemoveProject { project_id }, cx, ok)
    }

    pub fn create_thread(
        &self,
        project_id: ProjectId,
        harness: HarnessId,
        title: Option<String>,
        worktree: bool,
        config: RunConfig,
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        let command = Command::CreateThread {
            project_id,
            harness,
            title,
            worktree,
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
        cx: &App,
    ) -> Task<Result<Thread, ClientError>> {
        let command = Command::ArchiveThread {
            thread_id,
            archived,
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

    pub fn send_message(
        &self,
        thread_id: ThreadId,
        content: Vec<ContentBlock>,
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        self.request_as(Command::SendMessage { thread_id, content }, cx, ok)
    }

    pub fn interrupt(&self, thread_id: ThreadId, cx: &App) -> Task<Result<(), ClientError>> {
        self.request_as(Command::Interrupt { thread_id }, cx, ok)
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
    pub fn search_files(
        &self,
        root: FileRoot,
        query: String,
        include_hidden: bool,
        cx: &App,
    ) -> Task<Result<FileMatches, ClientError>> {
        let command = Command::SearchFiles {
            root,
            query,
            include_hidden,
        };
        self.request_as(command, cx, |reply| match reply {
            Reply::Files { files } => Some(files),
            _ => None,
        })
    }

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
                Reply::Directory { entries } => Some(entries),
                _ => None,
            },
        )
    }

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

    /// `None` when the project has no icon, or the host is too old to look for one.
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
            let Some(format) = ImageFormat::from_mime_type(&media_type) else {
                return Ok(None);
            };
            let decode = async move { BASE64_STANDARD.decode(data) };
            match cx.background_spawn(decode).await {
                Ok(bytes) => Ok(Some(Arc::new(Image::from_bytes(format, bytes)))),
                Err(_) => Err(ClientError::UnexpectedReply),
            }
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

fn ok(reply: Reply) -> Option<()> {
    matches!(reply, Reply::Ok).then_some(())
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
            Some(pending) => _ = pending.reply.send(result.map_err(ClientError::Command)),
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

    fn disconnect(&self) {
        let mut state = self.state.borrow_mut();
        state.outbox = None;
        state.connected = false;
    }

    /// Dropping the pending senders fails their requests with `Disconnected`.
    fn fail_pending(&self) {
        self.state.borrow_mut().pending.clear();
    }

    fn pending_requests(&self) -> Vec<ClientMessage> {
        let state = self.state.borrow();
        (state.pending.iter())
            .map(|(id, pending)| ClientMessage::Request {
                id: *id,
                command: pending.command.clone(),
            })
            .collect()
    }
}

enum Ended {
    Closed { welcomed: bool },
    Rejected(ProtocolError),
}

async fn run(transport: Box<dyn Transport>, info: ClientInfo, inner: Rc<Inner>, cx: &mut AsyncApp) {
    let mut attempt = 0;
    loop {
        let ended = match transport.connect().await {
            Ok(connection) => session(connection, &info, &inner, cx).await,
            Err(error) => {
                tracing::warn!(%error, "couldn't connect to the host");
                Ended::Closed { welcomed: false }
            }
        };
        attempt = match ended {
            Ended::Closed { welcomed: true } => 1,
            _ => attempt + 1,
        };
        match ended {
            Ended::Rejected(error) => {
                tracing::warn!(%error, "host rejected the connection");
                let fatal = error.code == ErrorCode::VersionMismatch;
                let error = ClientError::Rejected(error);
                inner.set_status(ConnectionStatus::Disconnected { error }, cx);
                if fatal {
                    inner.fail_pending();
                    return;
                }
            }
            Ended::Closed { .. } => {
                inner.set_status(ConnectionStatus::Reconnecting { attempt }, cx);
            }
        }
        cx.background_executor().timer(backoff(attempt)).await;
    }
}

fn backoff(attempt: u32) -> Duration {
    MIN_BACKOFF
        .saturating_mul(1 << attempt.saturating_sub(1).min(16))
        .min(MAX_BACKOFF)
}

async fn session(
    connection: Connection,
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
        return Ended::Closed { welcomed: false };
    }
    inner.state.borrow_mut().outbox = Some(tx.clone());

    let mut welcomed = false;
    let ended = loop {
        let Some(message) = rx.recv().await else {
            break Ended::Closed { welcomed };
        };
        match message {
            HostMessage::Welcome {
                host_id, host_name, ..
            } => {
                tracing::info!(?host_id, host_name, "connected to the host");
                welcomed = true;
                inner.state.borrow_mut().connected = true;
                inner.set_status(ConnectionStatus::Connected { host_id, host_name }, cx);
                if subscribe_all(inner, &tx, cx).await.is_err() {
                    break Ended::Closed { welcomed };
                }
                let mut resent = Ok(());
                for request in inner.pending_requests() {
                    resent = tx.send(request).await;
                    if resent.is_err() {
                        break;
                    }
                }
                if resent.is_err() {
                    break Ended::Closed { welcomed };
                }
            }
            HostMessage::Rejected { error } => break Ended::Rejected(error),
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
                let resubscribe = inner.thread_store(thread_id).and_then(|store| {
                    store.update(cx, |store, cx| store.apply_event(seq, &event, cx))
                });
                if let Some(since) = resubscribe
                    && subscribe(&tx, Stream::Thread { thread_id }, Some(since))
                        .await
                        .is_err()
                {
                    break Ended::Closed { welcomed };
                }
            }
            HostMessage::ThreadDelta { thread_id, delta } => {
                if let Some(store) = inner.thread_store(thread_id) {
                    store.update(cx, |store, cx| store.apply_delta(&delta, cx));
                }
            }
            HostMessage::Pong => {}
            HostMessage::Unknown => tracing::debug!("unknown message from the host"),
        }
    };
    inner.disconnect();
    ended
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
            let next = self.connections.lock().unwrap().pop_front();
            async move { next.ok_or_else(|| io::Error::from(io::ErrorKind::ConnectionRefused).into()) }
                .boxed()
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
        let transport = FakeTransport::default();
        let host = transport.push();
        let info = ClientInfo {
            device_id: DeviceId::generate(),
            name: "test".into(),
            version: "0.0.0".into(),
        };
        cx.update(|cx| crate::init(transport.clone(), info, cx));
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
    async fn disconnect_resends_pending_and_reconnects(cx: &mut TestAppContext) {
        let (transport, mut host) = start(cx);
        connect(&mut host, cx);

        let request = cx.update(|cx| Client::local(cx).list_harnesses(cx));
        cx.run_until_parked();
        let id = host.request_id();
        let mut next = transport.push();
        drop(host);
        cx.run_until_parked();
        assert_eq!(status(cx), ConnectionStatus::Reconnecting { attempt: 1 });

        let rejected = cx.update(|cx| Client::local(cx).list_harnesses(cx));
        assert_eq!(rejected.await, Err(ClientError::Disconnected));

        cx.executor().advance_clock(MAX_BACKOFF);
        cx.run_until_parked();
        connect(&mut next, cx);
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
        assert_eq!(transport.attempts(), 2);

        assert_eq!(next.request_id(), id, "sent again under the same ID");
        next.respond(id, Ok(Reply::Harnesses { harnesses: vec![] }));
        assert_eq!(request.await, Ok(vec![]));
    }

    fn project(name: &str) -> Project {
        Project {
            id: ProjectId::generate(),
            name: name.into(),
            root: format!("/repos/{name}").into(),
            created_at: protocol::Timestamp(0),
            repo: None,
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
    async fn each_host_has_its_own_client(cx: &mut TestAppContext) {
        let (_local_transport, mut local) = start(cx);
        connect(&mut local, cx);
        let remote_transport = FakeTransport::default();
        let mut remote = remote_transport.push();
        let remote_id = DeviceId::generate();
        cx.update(|cx| {
            Hosts::global(cx).update(cx, |hosts, cx| {
                hosts.add(remote_id, "Desktop".into(), remote_transport.clone(), cx)
            })
        });
        cx.run_until_parked();
        connect(&mut remote, cx);

        let there = project("there");
        let project_id = there.id;
        let state = protocol::HostState {
            projects: vec![there],
            threads: vec![],
            harnesses: vec![],
        };
        remote.send(HostMessage::HostSnapshot { state });
        cx.run_until_parked();
        let resolved = cx.update(|cx| Client::for_project(project_id, cx).host_id());
        assert_eq!(resolved, remote_id);
        let unknown = cx.update(|cx| Client::for_project(ProjectId::generate(), cx));
        assert!(cx.update(|cx| Hosts::global(cx).read(cx).is_local(&unknown)));

        let client = cx.update(|cx| Hosts::global(cx).read(cx).get(remote_id).cloned().unwrap());
        cx.update(|cx| Hosts::global(cx).update(cx, |hosts, cx| hosts.remove(remote_id, cx)));
        cx.run_until_parked();
        assert!(cx.update(|cx| Hosts::global(cx).read(cx).get(remote_id).is_none()));
        let request = cx.update(|cx| client.list_harnesses(cx));
        assert_eq!(request.await, Err(ClientError::Disconnected));
        assert_eq!(
            remote_transport.attempts(),
            1,
            "a removed host isn't redialed"
        );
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
        let id = host.request_id();

        drop(host);
        cx.run_until_parked();
        assert_eq!(status(cx), ConnectionStatus::Reconnecting { attempt: 1 });

        cx.executor().advance_clock(backoff(1));
        cx.run_until_parked();
        assert_eq!(transport.attempts(), 2);
        assert_eq!(status(cx), ConnectionStatus::Reconnecting { attempt: 2 });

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
        assert_eq!(next.request_id(), id);
        assert!(next.rx.try_recv().is_err());
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
        assert!(!store.read_with(cx, |store, _| store.is_loading()));
        drop(pending);
    }
}
