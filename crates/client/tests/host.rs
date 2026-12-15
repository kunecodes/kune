use std::sync::Arc;

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostSpec, Hosts, Transport, TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{Entity, TestAppContext};
use host::{FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::{ContentBlock, EndReason, ItemKind, ItemStatus, Project, ThreadStatus};
use tempfile::TempDir;

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

fn local(cx: &gpui::App) -> Client {
    Hosts::global(cx).read(cx).local().expect("the local host")
}

struct Setup {
    _dir: TempDir,
    host: Arc<Host>,
    project: Project,
}

async fn setup(harness: FakeHarness, cx: &mut TestAppContext) -> Setup {
    // The host answers from its own threads.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let info = ClientInfo {
        device_id: identity.id(),
        name: "test".into(),
        version: "0.0.0".into(),
    };
    let config = HostConfig::new(identity, dir.path().join("host.db")).harness(harness);
    let host = Arc::new(Host::start(config).unwrap());
    let spec = HostSpec {
        id: info.device_id,
        name: "test".into(),
        local: true,
    };
    cx.update(|cx| {
        let transport = InProcessTransport(host.clone());
        client::init(cx).update(cx, |hosts, cx| hosts.add(spec, transport, info, cx));
    });

    let status = cx.update(|cx| local(cx).status());
    cx.condition(&status, |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;

    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let project = cx
        .update(|cx| local(cx).create_project(root.as_path().into(), None, cx))
        .await
        .unwrap();
    Setup {
        _dir: dir,
        host,
        project,
    }
}

async fn send(thread_id: protocol::ThreadId, text: &str, cx: &mut TestAppContext) {
    let content = vec![ContentBlock::Text { text: text.into() }];
    cx.update(|cx| local(cx).send_message(thread_id, content, cx))
        .await
        .unwrap();
}

async fn idle(
    host_store: &Entity<client::HostStore>,
    thread_id: protocol::ThreadId,
    cx: &mut TestAppContext,
) {
    cx.condition(host_store, |store, _| {
        store
            .thread(thread_id)
            .is_some_and(|thread| thread.status == ThreadStatus::Idle)
    })
    .await;
}

#[gpui::test]
async fn a_message_reaches_the_thread_store(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Hello there"), cx).await;
    let thread = cx
        .update(|cx| {
            local(cx).create_thread(
                setup.project.id,
                FakeHarness::id(),
                None,
                false,
                Default::default(),
                cx,
            )
        })
        .await
        .unwrap();
    let host_store = cx.update(|cx| local(cx).host_store());
    cx.condition(&host_store, |store, _| store.thread(thread.id).is_some())
        .await;

    let store = cx.update(|cx| local(cx).open_thread(thread.id, cx));
    cx.condition(&store, |store, _| !store.is_loading()).await;

    send(thread.id, "hi", cx).await;
    cx.condition(&store, |store, _| {
        store.usage().input_tokens > 0 && store.active_turn().is_none()
    })
    .await;
    idle(&host_store, thread.id, cx).await;

    store.read_with(cx, |store, _| {
        let items = store.items();
        assert_eq!(items.len(), 2, "{items:#?}");
        assert!(matches!(items[0].kind, ItemKind::UserMessage { .. }));
        assert_eq!(
            items[1].kind,
            ItemKind::AssistantMessage {
                text: "Hello there".into()
            }
        );
        assert!(
            items
                .iter()
                .all(|item| item.status == ItemStatus::Completed)
        );
        assert_eq!(store.sessions().len(), 1);
    });

    let other = cx.update(|cx| local(cx).open_thread(thread.id, cx));
    assert_eq!(other, store, "views of one thread share its store");
    setup.host.shutdown().await;
}

#[gpui::test]
async fn interrupting_and_stopping_a_thread(cx: &mut TestAppContext) {
    let setup = setup(FakeHarness::with_reply("Working").holding(), cx).await;
    let thread = cx
        .update(|cx| {
            local(cx).create_thread(
                setup.project.id,
                FakeHarness::id(),
                None,
                false,
                Default::default(),
                cx,
            )
        })
        .await
        .unwrap();
    let store = cx.update(|cx| local(cx).open_thread(thread.id, cx));
    cx.condition(&store, |store, _| !store.is_loading()).await;

    send(thread.id, "hi", cx).await;
    cx.condition(&store, |store, _| {
        store.active_turn().is_some()
            && store.items().get(1).is_some_and(|item| {
                item.kind
                    == ItemKind::AssistantMessage {
                        text: "Working".into(),
                    }
            })
    })
    .await;
    let host_store = cx.update(|cx| local(cx).host_store());
    cx.condition(&host_store, |store, _| {
        store
            .thread(thread.id)
            .is_some_and(|thread| thread.status == ThreadStatus::Running)
    })
    .await;

    cx.update(|cx| local(cx).interrupt(thread.id, cx))
        .await
        .unwrap();
    cx.condition(&store, |store, _| store.active_turn().is_none())
        .await;
    store.read_with(cx, |store, _| {
        assert_eq!(store.items()[1].status, ItemStatus::Interrupted);
    });
    idle(&host_store, thread.id, cx).await;

    cx.update(|cx| local(cx).stop_thread(thread.id, cx))
        .await
        .unwrap();
    cx.condition(&store, |store, _| {
        store
            .sessions()
            .first()
            .is_some_and(|session| session.end_reason == Some(EndReason::Stopped))
    })
    .await;
    setup.host.shutdown().await;
}

#[gpui::test]
async fn a_host_in_another_process_over_the_local_socket(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let id = identity.id();
    let host = Host::start(HostConfig::new(identity, dir.path().join("host.db"))).unwrap();
    let path = dir.path().join("host.sock");
    let _listener = host.listen_locally(&path).unwrap();
    let device = protocol::PairedDevice {
        id: protocol::DeviceId::generate(),
        name: "Laptop".into(),
        public_key: protocol::PublicKey::from_bytes([5; 32]),
        paired_at: protocol::Timestamp::now(),
    };
    host.paired_devices().insert(device.clone()).unwrap();

    let client = cx.update(|cx| {
        let info = ClientInfo {
            device_id: id,
            name: "test".into(),
            version: "0.0.0".into(),
        };
        let spec = HostSpec {
            id,
            name: "test".into(),
            local: true,
        };
        let transport = client::LocalTransport::new(&path).unwrap();
        client::init(cx).update(cx, |hosts, cx| hosts.add(spec, transport, info, cx))
    });
    let status = client.status();
    cx.condition(&status, |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    let devices = cx
        .update(|cx| client.list_paired_devices(cx))
        .await
        .unwrap();
    assert_eq!(devices, [device]);

    host.shutdown().await;
    cx.condition(&status, |status, _| {
        matches!(status, ConnectionStatus::Reconnecting { .. })
    })
    .await;
}
