use client::{ClientInfo, Connection, HostInfo, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use gpui::TestAppContext;
use protocol::{
    ClientMessage, DeviceId, HostMessage, HostState, Project, ProjectId, ProtocolVersion, Timestamp,
};
use settings::{DeviceSettings, SyncedSettings};
use tokio::sync::mpsc;

// The connection stays open as long as this is kept.
pub(crate) struct FakeConnection {
    pub received: mpsc::Receiver<ClientMessage>,
    pub host: mpsc::Sender<HostMessage>,
}

pub(crate) type Connections = mpsc::UnboundedReceiver<FakeConnection>;

// Answers nothing. Without a state it's still starting.
struct FakeHost {
    state: Option<HostState>,
    connected: mpsc::UnboundedSender<FakeConnection>,
}

impl Transport for FakeHost {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let (tx, received) = mpsc::channel(64);
        let (host, rx) = mpsc::channel(64);
        let welcome = HostMessage::Welcome {
            version: ProtocolVersion::CURRENT,
            host_id: DeviceId::generate(),
            host_name: "test".into(),
            host_version: "0.0.0".into(),
        };
        host.try_send(welcome).unwrap();
        if let Some(state) = self.state.clone() {
            host.try_send(HostMessage::HostSnapshot { state }).unwrap();
        }
        self.connected
            .send(FakeConnection { received, host })
            .unwrap();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

pub(crate) fn init(
    state: Option<HostState>,
    settings: DeviceSettings,
    cx: &mut TestAppContext,
) -> Connections {
    let (connected, connections) = mpsc::unbounded_channel();
    cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), settings, cx);
        cx.set_global(theme::Theme::dark());
        ui::init(cx);
        keymap::init(cx);
        crate::init(cx);
        let id = DeviceId::generate();
        let host = HostInfo {
            id,
            name: "test".into(),
            local: true,
        };
        let info = ClientInfo {
            device_id: id,
            name: "test".into(),
            version: "0.0.0".into(),
        };
        client::init(host, FakeHost { state, connected }, info, cx);
    });
    connections
}

pub(crate) fn project() -> Project {
    Project {
        id: ProjectId::generate(),
        name: "test".into(),
        root: "/test".into(),
        created_at: Timestamp::now(),
        custom_icon: false,
        secrets: Vec::new(),
    }
}
