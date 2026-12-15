use std::{cell::RefCell, collections::HashMap, pin::pin, rc::Rc, sync::Arc, time::Duration};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use futures::{
    channel::oneshot,
    future::{self, Either},
};
use gpui::{App, AppContext, AsyncApp, Entity, Image, ImageFormat, SharedString, Task, WeakEntity};
use protocol::{
    ApprovalDecision, ApprovalId, Attachment, ClientMessage, Command, ContentBlock, DeviceId,
    ErrorCode, FolderListing, HarnessId, HarnessInfo, HostMessage, HostPath, PairedDevice, Project,
    ProjectIcon, ProjectId, ProtocolError, ProtocolVersion, Reply, RequestId, RunConfig, Seq,
    Stream, Thread, ThreadId,
};
use tokio::sync::mpsc::{self, error::TrySendError};

use crate::{
    ClientError, Connection, HostId, HostSpec, HostStore, Keepalive, ThreadStore, Transport,
};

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

/// One host's connection. Reconnects on its own, except after a fatal rejection; the run task
/// that does it is owned by [`Hosts`](crate::Hosts).
#[derive(Clone)]
pub struct Client {
    inner: Rc<Inner>,
}

struct Inner {
    host_id: HostId,
    local: bool,
    // The name it was added with, until a `Welcome` names it.
    name: RefCell<SharedString>,
    status: Entity<ConnectionStatus>,
    host_store: Entity<HostStore>,
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    outbox: Option<mpsc::Sender<ClientMessage>>,
    pending: HashMap<RequestId, oneshot::Sender<Result<Reply, ClientError>>>,
    /// Set from `Welcome` until the connection closes.
    connected: bool,
    threads: HashMap<ThreadId, WeakEntity<ThreadStore>>,
}

impl Client {
    pub(crate) fn start(
        host: HostSpec,
        transport: impl Transport,
        info: ClientInfo,
        cx: &mut App,
    ) -> (Client, Task<()>) {
        let inner = Rc::new(Inner {
            host_id: host.id,
            local: host.local,
            name: RefCell::new(host.name.into()),
            status: cx.new(|_| ConnectionStatus::Connecting),
            host_store: cx.new(|_| HostStore::default()),
            state: RefCell::default(),
        });
        let run = cx.spawn({
            let inner = inner.clone();
            async move |cx| run(Box::new(transport), info, inner, cx).await
        });
        (Client { inner }, run)
    }

    pub fn host_id(&self) -> HostId {
        self.inner.host_id
    }

    pub fn is_local(&self) -> bool {
        self.inner.local
    }

    pub fn name(&self) -> SharedString {
        self.inner.name.borrow().clone()
    }

    pub fn status(&self) -> Entity<ConnectionStatus> {
        self.inner.status.clone()
    }

    pub(crate) fn disconnect(&self) {
        self.inner.disconnect();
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
        let client = self.clone();
        let store = cx.new(|cx| {
            cx.on_release(move |store: &mut ThreadStore, cx| {
                client.release_thread(store.thread_id(), cx);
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
        cx: &App,
    ) -> Task<Result<(), ClientError>> {
        let command = Command::ResolveApproval {
            thread_id,
            approval_id,
            decision,
        };
        self.request_as(command, cx, ok)
    }

    pub fn list_harnesses(&self, cx: &App) -> Task<Result<Vec<HarnessInfo>, ClientError>> {
        self.request_as(Command::ListHarnesses, cx, |reply| match reply {
            Reply::Harnesses { harnesses } => Some(harnesses),
            _ => None,
        })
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

    pub fn list_paired_devices(&self, cx: &App) -> Task<Result<Vec<PairedDevice>, ClientError>> {
        self.request_as(Command::ListPairedDevices, cx, |reply| match reply {
            Reply::PairedDevices { devices } => Some(devices),
            _ => None,
        })
    }

    pub fn list_folders(
        &self,
        path: Option<HostPath>,
        cx: &App,
    ) -> Task<Result<FolderListing, ClientError>> {
        self.request_as(Command::ListFolders { path }, cx, |reply| match reply {
            Reply::Folders { listing } => Some(listing),
            _ => None,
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
    Closed { welcomed: bool },
    Rejected(ProtocolError),
}

async fn run(transport: Box<dyn Transport>, info: ClientInfo, inner: Rc<Inner>, cx: &mut AsyncApp) {
    let mut attempt = 0;
    loop {
        let ended = match transport.connect().await {
            Ok(connection) => {
                let keepalive = transport.keepalive();
                session(connection, keepalive, &info, &inner, cx).await
            }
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
                // Retrying can't help until the app is updated or the device is paired again.
                let fatal = matches!(
                    error.code,
                    ErrorCode::VersionMismatch | ErrorCode::Unauthorized
                );
                let error = ClientError::Rejected(error);
                inner.set_status(ConnectionStatus::Disconnected { error }, cx);
                if fatal {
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
    keepalive: Option<Keepalive>,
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
    let mut pinged = false;
    let ended = loop {
        let next = match keepalive {
            None => Some(rx.recv().await),
            Some(keepalive) => {
                let wait = if pinged {
                    keepalive.timeout
                } else {
                    keepalive.interval
                };
                let timer = cx.background_executor().timer(wait);
                match future::select(pin!(rx.recv()), timer).await {
                    Either::Left((message, _)) => Some(message),
                    Either::Right(_) => None,
                }
            }
        };
        // `None`: nothing from the host in time.
        let message = match next {
            Some(Some(message)) => message,
            Some(None) => break Ended::Closed { welcomed },
            None if pinged => {
                tracing::warn!("the host stopped answering, reconnecting");
                break Ended::Closed { welcomed };
            }
            None => {
                pinged = true;
                // A full outbox means the host isn't reading; the timeout catches that too.
                if let Err(TrySendError::Closed(_)) = tx.try_send(ClientMessage::Ping) {
                    break Ended::Closed { welcomed };
                }
                continue;
            }
        };
        pinged = false;
        match message {
            HostMessage::Welcome {
                host_id, host_name, ..
            } => {
                tracing::info!(?host_id, host_name, "connected to the host");
                *inner.name.borrow_mut() = host_name.clone().into();
                welcomed = true;
                inner.state.borrow_mut().connected = true;
                inner.set_status(ConnectionStatus::Connected { host_id, host_name }, cx);
                if subscribe_all(inner, &tx, cx).await.is_err() {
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
            HostMessage::Pong | HostMessage::Paired { .. } => {}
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
        keepalive: Option<Keepalive>,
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

        fn keepalive(&self) -> Option<Keepalive> {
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

    const HOST: HostId = DeviceId::from_uuid(uuid::Uuid::from_u128(7));

    fn the_client(cx: &App) -> Client {
        crate::Hosts::client(HOST, cx).expect("the test host")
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
        let spec = HostSpec {
            id: HOST,
            name: "test host".into(),
            local: true,
        };
        cx.update(|cx| {
            let transport = transport.clone();
            crate::init(cx).update(cx, |hosts, cx| hosts.add(spec, transport, info, cx));
        });
        cx.run_until_parked();
        (transport, host)
    }

    fn connect(host: &mut FakeHost, cx: &mut TestAppContext) {
        host.welcome();
        cx.run_until_parked();
        host.subscribed_host();
    }

    fn status(cx: &mut TestAppContext) -> ConnectionStatus {
        cx.update(|cx| the_client(cx).status().read(cx).clone())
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
        fatal_rejection_stops_retrying(ErrorCode::VersionMismatch, cx);
    }

    #[gpui::test]
    fn unauthorized_stops_retrying(cx: &mut TestAppContext) {
        fatal_rejection_stops_retrying(ErrorCode::Unauthorized, cx);
    }

    fn fatal_rejection_stops_retrying(code: ErrorCode, cx: &mut TestAppContext) {
        let (transport, mut host) = start(cx);
        host.recv();
        let error = ProtocolError::new(code, "no");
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

        let harnesses = cx.update(|cx| the_client(cx).list_harnesses(cx));
        let removed = cx.update(|cx| the_client(cx).remove_project(ProjectId::generate(), cx));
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

        let harnesses = cx.update(|cx| the_client(cx).list_harnesses(cx));
        cx.run_until_parked();
        let id = host.request_id();
        host.respond(id, Ok(Reply::Ok));
        assert_eq!(harnesses.await, Err(ClientError::UnexpectedReply));
    }

    #[gpui::test]
    async fn requests_time_out(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        connect(&mut host, cx);

        let request = cx.update(|cx| the_client(cx).list_harnesses(cx));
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

        let request = cx.update(|cx| the_client(cx).list_harnesses(cx));
        cx.run_until_parked();
        host.request_id();
        let mut next = transport.push();
        drop(host);
        assert_eq!(request.await, Err(ClientError::Disconnected));
        cx.run_until_parked();
        assert_eq!(status(cx), ConnectionStatus::Reconnecting { attempt: 1 });

        let rejected = cx.update(|cx| the_client(cx).list_harnesses(cx));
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
        }
    }

    fn host_projects(cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            let store = the_client(cx).host_store();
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
        cx.update(|cx| the_client(cx).open_thread(thread_id, cx))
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
        let pending = cx.update(|cx| the_client(cx).list_harnesses(cx));
        cx.run_until_parked();
        host.request_id();

        drop(host);
        assert_eq!(pending.await, Err(ClientError::Disconnected));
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
        assert!(next.rx.try_recv().is_err());
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
        assert!(!store.read_with(cx, |store, _| store.is_loading()));
    }

    fn start_keepalive(cx: &mut TestAppContext) -> (FakeTransport, FakeHost) {
        let transport = FakeTransport {
            keepalive: Some(Keepalive::DEFAULT),
            ..FakeTransport::default()
        };
        let (transport, mut host) = start_with(transport, cx);
        connect(&mut host, cx);
        (transport, host)
    }

    fn advance(by: Duration, cx: &mut TestAppContext) {
        cx.executor().advance_clock(by);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_quiet_host_gets_pinged(cx: &mut TestAppContext) {
        let (transport, mut host) = start_keepalive(cx);
        let interval = Keepalive::DEFAULT.interval;
        for _ in 0..3 {
            advance(interval, cx);
            assert_eq!(host.recv(), ClientMessage::Ping);
            host.send(HostMessage::Pong);
            cx.run_until_parked();
        }
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
        assert_eq!(transport.attempts(), 1);
    }

    #[gpui::test]
    fn any_message_puts_off_the_ping(cx: &mut TestAppContext) {
        let (_transport, mut host) = start_keepalive(cx);
        let interval = Keepalive::DEFAULT.interval;
        advance(interval - Duration::from_secs(1), cx);
        host.send(HostMessage::HostEvent {
            event: protocol::HostEvent::ThreadRemoved {
                thread_id: ThreadId::generate(),
            },
        });
        cx.run_until_parked();
        advance(Duration::from_secs(1), cx);
        assert!(host.rx.try_recv().is_err());
        advance(interval, cx);
        assert_eq!(host.recv(), ClientMessage::Ping);
    }

    #[gpui::test]
    fn a_silent_host_is_dropped_and_reconnected(cx: &mut TestAppContext) {
        let (transport, mut host) = start_keepalive(cx);
        let Keepalive { interval, timeout } = Keepalive::DEFAULT;
        let mut next = transport.push();
        advance(interval, cx);
        assert_eq!(host.recv(), ClientMessage::Ping);
        advance(timeout - Duration::from_millis(1), cx);
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));

        advance(Duration::from_millis(1), cx);
        assert_eq!(status(cx), ConnectionStatus::Reconnecting { attempt: 1 });
        advance(backoff(1), cx);
        assert_eq!(transport.attempts(), 2);
        connect(&mut next, cx);
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
    }

    #[gpui::test]
    fn no_keepalive_no_pings(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        connect(&mut host, cx);
        advance(Duration::from_secs(600), cx);
        assert!(host.rx.try_recv().is_err());
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
    }

    #[gpui::test]
    fn hosts_connect_and_go_independently(cx: &mut TestAppContext) {
        let (_transport, mut host) = start(cx);
        let other_transport = FakeTransport::default();
        let mut other = other_transport.push();
        let other_id = DeviceId::generate();
        let spec = HostSpec {
            id: other_id,
            name: "Studio".into(),
            local: false,
        };
        let added = cx.update(|cx| {
            let info = ClientInfo {
                device_id: DeviceId::generate(),
                name: "test".into(),
                version: "0.0.0".into(),
            };
            crate::Hosts::global(cx).update(cx, |hosts, cx| {
                hosts.add(spec, other_transport.clone(), info, cx)
            })
        });
        cx.run_until_parked();
        assert_eq!(added.name(), "Studio");
        assert!(!added.is_local());
        assert!(cx.read(|cx| the_client(cx).is_local()));

        connect(&mut host, cx);
        let other_status = || added.status();
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
        assert_eq!(
            cx.read(|cx| other_status().read(cx).clone()),
            ConnectionStatus::Connecting
        );
        connect(&mut other, cx);
        assert_eq!(added.name(), "test host");

        let removed = cx.update(|cx| {
            crate::Hosts::global(cx).update(cx, |hosts, cx| hosts.remove(other_id, cx))
        });
        cx.run_until_parked();
        assert!(removed);
        assert!(other.tx.is_closed());
        assert!(cx.read(|cx| crate::Hosts::client(other_id, cx)).is_none());
        assert_eq!(
            cx.read(|cx| other_status().read(cx).clone()),
            ConnectionStatus::Disconnected {
                error: ClientError::Disconnected
            }
        );
        let request = cx.update(|cx| added.list_harnesses(cx));
        assert_eq!(
            cx.foreground_executor().block_test(request),
            Err(ClientError::Disconnected)
        );
        assert!(matches!(status(cx), ConnectionStatus::Connected { .. }));
    }
}
