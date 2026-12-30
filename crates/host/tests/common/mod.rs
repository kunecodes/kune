#![allow(dead_code)]

pub mod fake_cli;

use std::{collections::VecDeque, path::Path, process, time::Duration};

use host::{Caller, Connection, Host, HostConfig};
use identity::Identity;
use protocol::{
    ClientMessage, Command, ContentBlock, DeviceId, HarnessId, HostEvent, HostMessage, HostState,
    Project, ProjectId, ProtocolError, ProtocolVersion, Reply, RequestId, Seq, Stream, Thread,
    ThreadEvent, ThreadId, ThreadState, ThreadStatus,
};
use tempfile::TempDir;

pub const TIMEOUT: Duration = Duration::from_secs(10);

pub fn start() -> (TempDir, Host) {
    start_with(|config| config)
}

pub fn start_with(configure: impl FnOnce(HostConfig) -> HostConfig) -> (TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in_with(dir.path(), configure);
    (dir, host)
}

pub fn start_in(dir: &Path) -> Host {
    start_in_with(dir, |config| config)
}

pub fn start_in_with(dir: &Path, configure: impl FnOnce(HostConfig) -> HostConfig) -> Host {
    let identity = Identity::load_or_create_in(dir).unwrap();
    Host::start(configure(HostConfig::new(identity, dir.join("host.db")))).unwrap()
}

pub fn hello(version: ProtocolVersion) -> ClientMessage {
    ClientMessage::Hello {
        version,
        device_id: DeviceId::generate(),
        client_name: "test".into(),
        client_version: "0.0.0".into(),
    }
}

pub fn git_repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let status = process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    dir
}

pub fn same_dir(a: &Path, b: &Path) -> bool {
    a.canonicalize().unwrap() == b.canonicalize().unwrap()
}

pub fn text(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

pub struct Client {
    conn: Connection,
    inbox: VecDeque<HostMessage>,
}

impl Client {
    pub async fn connect(host: &Host) -> Self {
        Self::connect_as(host, Caller::Local).await
    }

    pub fn raw(host: &Host) -> Self {
        Self::raw_as(host, Caller::Local)
    }

    pub fn raw_as(host: &Host, caller: Caller) -> Self {
        Self {
            conn: host.connect_as(caller),
            inbox: VecDeque::new(),
        }
    }

    pub async fn connect_as(host: &Host, caller: Caller) -> Self {
        let mut client = Self::raw_as(host, caller);
        client.send(hello(ProtocolVersion::CURRENT)).await;
        let welcome = client.next().await;
        assert!(
            matches!(welcome, HostMessage::Welcome { .. }),
            "{welcome:?}"
        );
        client
    }

    pub async fn send(&self, message: ClientMessage) {
        self.conn.tx.send(message).await.unwrap();
    }

    pub async fn recv(&mut self) -> Option<HostMessage> {
        tokio::time::timeout(TIMEOUT, self.conn.rx.recv())
            .await
            .expect("timed out waiting for the host")
    }

    // For waiting longer than `TIMEOUT`; `Err` when nothing came by then.
    pub async fn recv_by(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<Option<HostMessage>, tokio::time::error::Elapsed> {
        match self.inbox.pop_front() {
            Some(message) => Ok(Some(message)),
            None => tokio::time::timeout_at(deadline, self.conn.rx.recv()).await,
        }
    }

    pub async fn next(&mut self) -> HostMessage {
        match self.inbox.pop_front() {
            Some(message) => message,
            None => self.recv().await.expect("connection closed"),
        }
    }

    // Anything else that arrives first is kept for `next`.
    pub async fn request(&mut self, command: Command) -> Result<Reply, ProtocolError> {
        let id = RequestId::generate();
        self.send(ClientMessage::Request { id, command }).await;
        loop {
            match self.recv().await.expect("connection closed") {
                HostMessage::Response { id: got, result } if got == id => return result,
                other => self.inbox.push_back(other),
            }
        }
    }

    // Keeps what arrives first, as `request` does: a thread's stream may be live.
    pub async fn subscribe(&mut self) -> HostState {
        self.send(ClientMessage::Subscribe {
            stream: Stream::Host,
            since: None,
        })
        .await;
        loop {
            match self.recv().await.expect("connection closed") {
                HostMessage::HostSnapshot { state } => return state,
                other => self.inbox.push_back(other),
            }
        }
    }

    pub async fn event(&mut self) -> HostEvent {
        match self.next().await {
            HostMessage::HostEvent { event } => event,
            other => panic!("expected a host event, got {other:?}"),
        }
    }

    pub async fn create_project(&mut self, root: &Path) -> Result<Project, ProtocolError> {
        let command = Command::CreateProject {
            root: root.into(),
            name: None,
        };
        self.request(command).await.map(|reply| match reply {
            Reply::Project { project } => project,
            other => panic!("expected a project, got {other:?}"),
        })
    }

    pub async fn thread_request(&mut self, command: Command) -> Result<Thread, ProtocolError> {
        self.request(command).await.map(|reply| match reply {
            Reply::Thread { thread } => thread,
            other => panic!("expected a thread, got {other:?}"),
        })
    }

    pub async fn create_thread(
        &mut self,
        project_id: ProjectId,
        title: Option<&str>,
    ) -> Result<Thread, ProtocolError> {
        self.create_thread_with(project_id, HarnessId::CLAUDE_CODE, title)
            .await
    }

    pub async fn create_thread_with(
        &mut self,
        project_id: ProjectId,
        harness: HarnessId,
        title: Option<&str>,
    ) -> Result<Thread, ProtocolError> {
        self.thread_request(Command::CreateThread {
            project_id,
            harness,
            title: title.map(Into::into),
            worktree: false,
            config: Default::default(),
            thread_id: None,
            worktree_options: None,
        })
        .await
    }

    pub async fn rename_thread(
        &mut self,
        thread_id: ThreadId,
        title: &str,
    ) -> Result<Thread, ProtocolError> {
        self.thread_request(Command::RenameThread {
            thread_id,
            title: title.into(),
        })
        .await
    }

    pub async fn archive_thread(
        &mut self,
        thread_id: ThreadId,
        archived: bool,
    ) -> Result<Thread, ProtocolError> {
        self.thread_request(Command::ArchiveThread {
            thread_id,
            archived,
            remove_worktree: false,
        })
        .await
    }

    pub async fn pin_thread(
        &mut self,
        thread_id: ThreadId,
        pinned: bool,
    ) -> Result<Thread, ProtocolError> {
        self.thread_request(Command::PinThread { thread_id, pinned })
            .await
    }

    pub async fn ok(&mut self, command: Command) -> Result<(), ProtocolError> {
        self.request(command).await.map(|reply| match reply {
            Reply::Ok => (),
            other => panic!("expected ok, got {other:?}"),
        })
    }

    pub async fn send_message(
        &mut self,
        thread_id: ThreadId,
        message: &str,
    ) -> Result<(), ProtocolError> {
        self.ok(Command::SendMessage {
            thread_id,
            content: text(message),
            message_id: None,
            steer: false,
            suggest: false,
        })
        .await
    }

    pub async fn steer(&mut self, thread_id: ThreadId, message: &str) -> Result<(), ProtocolError> {
        self.ok(Command::SendMessage {
            thread_id,
            content: text(message),
            message_id: None,
            steer: true,
            suggest: false,
        })
        .await
    }

    pub async fn subscribe_thread(&mut self, thread_id: ThreadId, since: Option<Seq>) {
        self.send(ClientMessage::Subscribe {
            stream: Stream::Thread { thread_id },
            since,
        })
        .await;
    }

    pub async fn thread_snapshot(&mut self) -> ThreadState {
        match self.next_thread_message().await {
            HostMessage::ThreadSnapshot { state, .. } => state,
            other => panic!("expected a thread snapshot, got {other:?}"),
        }
    }

    // Skips host stream messages.
    pub async fn next_thread_message(&mut self) -> HostMessage {
        loop {
            match self.next().await {
                HostMessage::HostEvent { .. } | HostMessage::HostSnapshot { .. } => {}
                message => return message,
            }
        }
    }

    // Feeds thread messages into `state` until `done` holds; returns the events seen.
    pub async fn follow(
        &mut self,
        state: &mut ThreadState,
        done: impl Fn(&ThreadState) -> bool,
    ) -> Vec<ThreadEvent> {
        let mut events = Vec::new();
        while !done(state) {
            match self.next_thread_message().await {
                HostMessage::ThreadSnapshot {
                    state: snapshot, ..
                } => *state = snapshot,
                HostMessage::ThreadEvent { seq, event, .. } => {
                    state.apply(seq, &event).expect("no gaps");
                    events.push(event);
                }
                HostMessage::ThreadDelta { delta, .. } => {
                    state.apply_delta(&delta);
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        events
    }
}

pub async fn project_in_plain_dir(client: &mut Client) -> (TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let project = client.create_project(dir.path()).await.unwrap();
    (dir, project)
}

pub async fn fake_thread(client: &mut Client) -> (TempDir, Thread) {
    let (dir, project) = project_in_plain_dir(client).await;
    let thread = client
        .create_thread_with(project.id, host::FakeHarness::id(), None)
        .await
        .unwrap();
    (dir, thread)
}

// The thread's statuses from `ThreadUpdated`s, up to and including `last`. Needs a host
// subscription.
pub async fn statuses_until(
    client: &mut Client,
    thread_id: ThreadId,
    last: ThreadStatus,
) -> Vec<ThreadStatus> {
    let mut statuses = Vec::new();
    loop {
        if let HostEvent::ThreadUpdated(thread) = client.event().await
            && thread.id == thread_id
        {
            statuses.push(thread.status);
            if thread.status == last {
                return statuses;
            }
        }
    }
}
