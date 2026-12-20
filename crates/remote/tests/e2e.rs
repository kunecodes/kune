mod common;

use std::sync::Arc;

use common::{Device, fake_relay::FakeRelay, online, ready, recv, start, start_with};
use protocol::{
    ClientMessage, Command, ContentBlock, DeviceId, HostMessage, ItemKind, Reply, RequestId,
    Stream, ThreadId, ThreadState,
};
use remote::{Connection, DialError, PairingRequest, Peer, Trust, TrustGate};
use tokio::sync::oneshot;
use uuid::Uuid;

const REPLY: &str = "Working on it remotely";

// Two devices on one account: the laptop pairs with the PC, drives a real host there through
// a turn, loses the connection halfway, catches up, and is shut out once the PC revokes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_laptop_drives_a_thread_on_the_pc_through_a_dropped_connection() {
    let relay = FakeRelay::start().await;
    let account = Uuid::now_v7();
    let dir = tempfile::tempdir().unwrap();
    let project_dir = tempfile::tempdir().unwrap();
    let identity = identity::Identity::load_or_create_in(dir.path()).unwrap();
    let pc = Device {
        id: identity.id(),
        secret: identity.private_key().clone(),
        key: identity.public_key(),
    };
    let host = Arc::new(
        host::Host::start(
            host::HostConfig::new(identity, dir.path().join("host.db"))
                .harness(host::FakeHarness::with_reply(REPLY).holding()),
        )
        .unwrap(),
    );
    let laptop = Device::new();
    let laptop_token = relay.add_device(account, laptop.id, laptop.key);
    let pc_token = relay.add_device(account, pc.id, pc.key);

    let trust = Arc::new(Trust::load(dir.path().join("remote.json")).unwrap());
    trust.set_accept_incoming(true).unwrap();
    let serving = host.clone();
    let (gate, mut requests) = TrustGate::new(trust.clone(), move |peer: &Peer| {
        let host::Connection { tx, rx } = serving.connect_as(host::Caller::Remote {
            device_id: peer.device.id,
        });
        Connection { tx, rx }
    });
    let pc_link = start_with(&relay.url, account, &pc, pc_token, Some(Arc::new(gate)));
    ready(&pc_link.link).await;
    let controller = start(&relay.url, account, &laptop, laptop_token, None);
    online(&controller.link, pc.id).await;
    let dial = || controller.link.dial(pc.id, pc.key, None);

    assert_eq!(dial().await.err(), Some(DialError::PairingRequired));
    let (code_tx, code_rx) = oneshot::channel();
    let pairing = tokio::spawn(controller.link.dial(pc.id, pc.key, Some(code_tx)));
    let request = tokio::time::timeout(common::WAIT, requests.recv())
        .await
        .expect("no pairing request")
        .unwrap();
    let code = request.code;
    PairingRequest::approve(request);
    let connection = pairing.await.unwrap().unwrap();
    assert_eq!(code_rx.await.unwrap(), code);
    let mut laptop_end = Remote::start(connection, laptop.id, pc.id).await;

    let project = match laptop_end
        .request(Command::CreateProject {
            root: project_dir.path().into(),
            name: None,
        })
        .await
    {
        Reply::Project { project } => project,
        other => panic!("expected a project, got {other:?}"),
    };
    let thread = match laptop_end
        .request(Command::CreateThread {
            project_id: project.id,
            harness: host::FakeHarness::id(),
            title: None,
            worktree: false,
            config: Default::default(),
            thread_id: None,
            worktree_options: None,
        })
        .await
    {
        Reply::Thread { thread } => thread,
        other => panic!("expected a thread, got {other:?}"),
    };
    laptop_end.subscribe(thread.id, None).await;
    laptop_end
        .request(Command::SendMessage {
            thread_id: thread.id,
            content: vec![ContentBlock::Text {
                text: "Hello from the laptop".into(),
            }],
            message_id: None,
            steer: false,
            suggest: false,
        })
        .await;
    laptop_end
        .follow(|state| {
            state.active_turn.is_some() && answer(state).is_some_and(|text| !text.is_empty())
        })
        .await;

    // The connection drops mid-turn; the turn goes on on the PC.
    let mut state = laptop_end.state.take().unwrap();
    drop(laptop_end);
    let mut laptop_end = Remote::start(dial().await.unwrap(), laptop.id, pc.id).await;
    let since = state.seq;
    laptop_end.state = Some(state);
    laptop_end.subscribe(thread.id, Some(since)).await;
    laptop_end
        .request(Command::Interrupt {
            thread_id: thread.id,
            take_back: false,
        })
        .await;
    laptop_end.follow(|state| state.active_turn.is_none()).await;
    state = laptop_end.state.clone().unwrap();
    assert_eq!(answer(&state), Some(REPLY));

    let mut fresh = Remote::start(dial().await.unwrap(), laptop.id, pc.id).await;
    fresh.subscribe(thread.id, None).await;
    fresh.follow(|state| state.seq > protocol::Seq::ZERO).await;
    assert_eq!(fresh.state, Some(state));

    trust.revoke(laptop.id).unwrap();
    pc_link.link.close_incoming(Some(laptop.id));
    assert!(recv(&mut laptop_end.connection.rx).await.is_none());
    assert_eq!(dial().await.err(), Some(DialError::PairingRequired));

    drop((laptop_end, fresh, pc_link));
    host.shutdown().await;
}

// The laptop's end of a connection, keeping a thread's state from whatever arrives.
struct Remote {
    connection: Connection,
    state: Option<ThreadState>,
}

impl Remote {
    async fn start(mut connection: Connection, laptop: DeviceId, pc: DeviceId) -> Self {
        connection.tx.send(common::hello(laptop)).await.unwrap();
        match recv(&mut connection.rx).await.unwrap() {
            HostMessage::Welcome { host_id, .. } => assert_eq!(host_id, pc),
            other => panic!("expected a welcome, got {other:?}"),
        }
        Self {
            connection,
            state: None,
        }
    }

    async fn subscribe(&mut self, thread_id: ThreadId, since: Option<protocol::Seq>) {
        self.connection
            .tx
            .send(ClientMessage::Subscribe {
                stream: Stream::Thread { thread_id },
                since,
            })
            .await
            .unwrap();
    }

    async fn request(&mut self, command: Command) -> Reply {
        let id = RequestId::from_uuid(Uuid::now_v7());
        self.connection
            .tx
            .send(ClientMessage::Request { id, command })
            .await
            .unwrap();
        loop {
            match self.next().await {
                Some(HostMessage::Response { id: reply, result }) if reply == id => {
                    return result.unwrap();
                }
                _ => {}
            }
        }
    }

    async fn follow(&mut self, done: impl Fn(&ThreadState) -> bool) {
        while !self.state.as_ref().is_some_and(&done) {
            self.next().await;
        }
    }

    // The next message; thread messages go into the state instead.
    async fn next(&mut self) -> Option<HostMessage> {
        let message = recv(&mut self.connection.rx)
            .await
            .expect("connection closed");
        match message {
            HostMessage::ThreadSnapshot { state, .. } => self.state = Some(state),
            HostMessage::ThreadEvent { seq, event, .. } => {
                let state = self.state.as_mut().expect("events after a snapshot");
                state.apply(seq, &event).expect("no gaps");
            }
            HostMessage::ThreadDelta { delta, .. } => {
                self.state.as_mut().unwrap().apply_delta(&delta);
            }
            message => return Some(message),
        }
        None
    }
}

fn answer(state: &ThreadState) -> Option<&str> {
    state.items.iter().rev().find_map(|item| match &item.kind {
        ItemKind::AssistantMessage { text } => Some(text.as_str()),
        _ => None,
    })
}
