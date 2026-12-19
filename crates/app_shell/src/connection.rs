use std::collections::HashSet;

use client::{Client, ConnectionStatus, Hosts};
use gpui::{App, Context, Entity, Subscription};
use protocol::DeviceId;
use ui::{Toast, ToastId, ToastKind};
use workspace::Workspace;

struct Shown {
    host: DeviceId,
    status: ConnectionStatus,
    toast: ToastId,
}

// Tells when the active tab's device, if it's another one, can't be reached.
pub struct ConnectionToast {
    workspace: Entity<Workspace>,
    shown: Option<Shown>,
    // Closed by the user; they stay closed until the host connects again.
    closed: HashSet<DeviceId>,
    statuses: Vec<Subscription>,
    _subscriptions: [Subscription; 2],
}

impl ConnectionToast {
    pub fn new(workspace: &Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        let hosts = Hosts::global(cx);
        let mut this = Self {
            workspace: workspace.clone(),
            shown: None,
            closed: HashSet::new(),
            statuses: Vec::new(),
            _subscriptions: [
                cx.observe(workspace, |this, _, cx| this.sync(cx)),
                cx.observe(&hosts, |this, _, cx| {
                    this.observe_statuses(cx);
                    this.sync(cx);
                }),
            ],
        };
        this.observe_statuses(cx);
        this.sync(cx);
        this
    }

    fn observe_statuses(&mut self, cx: &mut Context<Self>) {
        let clients: Vec<Client> = Hosts::global(cx).read(cx).clients().cloned().collect();
        self.statuses = (clients.iter())
            .map(|client| cx.observe(&client.status(), |this, _, cx| this.sync(cx)))
            .collect();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown.take_if(|shown| !shown.toast.is_open(cx)) {
            self.closed.insert(shown.host);
        }
        self.closed.retain(|host| {
            Client::for_host(*host, cx).is_some_and(|client| !connected(&client, cx))
        });

        let client = (self.workspace.read(cx).active_location(cx))
            .and_then(|location| Client::for_host(location.host(), cx))
            .filter(|client| !client.is_local());
        let next = client.and_then(|client| {
            let status = client.status().read(cx).clone();
            let toast = toast(&client.host().name, &status)?;
            Some((client.host_id(), status, toast))
        });
        let Some((host, status, toast)) = next else {
            self.dismiss(cx);
            return;
        };
        match &mut self.shown {
            Some(shown) if shown.host == host => {
                if shown.status != status {
                    shown.toast.update(toast, cx);
                    shown.status = status;
                }
            }
            _ => {
                self.dismiss(cx);
                if !self.closed.contains(&host) {
                    self.shown = Some(Shown {
                        host,
                        status,
                        toast: toast.show(cx),
                    });
                }
            }
        }
    }

    fn dismiss(&mut self, cx: &mut App) {
        if let Some(shown) = self.shown.take() {
            shown.toast.dismiss(cx);
        }
    }
}

fn connected(client: &Client, cx: &App) -> bool {
    matches!(client.status().read(cx), ConnectionStatus::Connected { .. })
}

fn toast(host: &str, status: &ConnectionStatus) -> Option<Toast> {
    let (kind, title, detail) = match status {
        ConnectionStatus::Connecting | ConnectionStatus::Connected { .. } => return None,
        ConnectionStatus::Reconnecting {
            attempt,
            reason: Some(reason),
        } => (
            ToastKind::Warning,
            format!("Can't reach {host}"),
            format!("{}. Retrying (attempt {attempt})…", capitalized(reason)),
        ),
        ConnectionStatus::Reconnecting {
            attempt,
            reason: None,
        } => (
            ToastKind::Warning,
            format!("Lost the connection to {host}"),
            format!("Reconnecting (attempt {attempt})…"),
        ),
        ConnectionStatus::Disconnected { error } => (
            ToastKind::Error,
            format!("Disconnected from {host}"),
            capitalized(&error.to_string()),
        ),
    };
    Some(Toast::new(kind, title).description(detail).persistent())
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io,
        sync::{Arc, Mutex},
    };

    use client::{ClientInfo, Connection, HostInfo, ProjectRef, Transport, TransportError};
    use futures::{FutureExt, future::BoxFuture};
    use gpui::{AppContext, TestAppContext, VisualTestContext};
    use protocol::{ClientMessage, HostMessage, ProjectId, ProtocolVersion};
    use settings::{DeviceSettings, SyncedSettings};
    use tokio::sync::mpsc;

    use super::*;

    // Offline until it's given a connection.
    #[derive(Clone, Default)]
    struct FakeTransport(Arc<Mutex<Option<Connection>>>);

    impl Transport for FakeTransport {
        fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
            let next = self.0.lock().unwrap().take();
            async move { next.ok_or_else(|| io::Error::other("the device is offline").into()) }
                .boxed()
        }
    }

    type Host = (mpsc::Receiver<ClientMessage>, mpsc::Sender<HostMessage>);

    fn connect(client: &Client, transport: &FakeTransport, cx: &mut VisualTestContext) -> Host {
        let (client_tx, host_rx) = mpsc::channel(64);
        let (host_tx, client_rx) = mpsc::channel(64);
        *transport.0.lock().unwrap() = Some(Connection {
            tx: client_tx,
            rx: client_rx,
        });
        let welcome = HostMessage::Welcome {
            version: ProtocolVersion::CURRENT,
            host_id: client.host_id(),
            host_name: "PC B".into(),
            host_version: "0.0.0".into(),
        };
        host_tx.try_send(welcome).unwrap();
        retry(client, cx);
        cx.read(|cx| assert!(connected(client, cx)));
        (host_rx, host_tx)
    }

    fn retry(client: &Client, cx: &mut VisualTestContext) {
        client.reconnect_now();
        cx.run_until_parked();
    }

    fn host(name: &str, local: bool) -> HostInfo {
        HostInfo {
            id: DeviceId::generate(),
            name: name.into(),
            local,
        }
    }

    struct Setup {
        toast: Entity<ConnectionToast>,
        workspace: Entity<Workspace>,
        local: Client,
        other: Client,
        transport: FakeTransport,
    }

    impl Setup {
        fn shown(&self, cx: &mut VisualTestContext) -> Option<(ToastId, ConnectionStatus)> {
            self.toast.read_with(cx, |toast, cx| {
                let shown = toast.shown.as_ref()?;
                (shown.toast.is_open(cx)).then(|| (shown.toast, shown.status.clone()))
            })
        }

        fn open_draft(&self, client: &Client, cx: &mut VisualTestContext) {
            let project = ProjectRef {
                host: client.host_id(),
                project: ProjectId::generate(),
            };
            self.workspace.update_in(cx, |workspace, window, cx| {
                workspace.new_thread(project, window, cx)
            });
            cx.run_until_parked();
        }
    }

    fn setup(cx: &mut TestAppContext) -> (Setup, &mut VisualTestContext) {
        let transport = FakeTransport::default();
        let (local, other) = cx.update(|cx| {
            settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
            cx.set_global(theme::Theme::dark());
            ui::init(cx);
            let info = ClientInfo {
                device_id: DeviceId::generate(),
                name: "test".into(),
                version: "0.0.0".into(),
            };
            let local = client::init(host("PC A", true), FakeTransport::default(), info, cx);
            let other = Hosts::global(cx).update(cx, |hosts, cx| {
                hosts.add(host("PC B", false), transport.clone(), cx)
            });
            (local, other)
        });
        let cx = cx.add_empty_window();
        let workspace = cx.update(Workspace::init);
        let toast = cx.update(|_, cx| cx.new(|cx| ConnectionToast::new(&workspace, cx)));
        cx.run_until_parked();
        let setup = Setup {
            toast,
            workspace,
            local,
            other,
            transport,
        };
        (setup, cx)
    }

    #[gpui::test]
    fn follows_the_active_tabs_device(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx);
        assert_eq!(setup.shown(cx), None, "no tab is on it");
        setup.open_draft(&setup.local, cx);
        assert_eq!(setup.shown(cx), None, "this device's host has the banner");

        setup.open_draft(&setup.other, cx);
        let (id, first) = setup.shown(cx).unwrap();
        retry(&setup.other, cx);
        let (same, second) = setup.shown(cx).unwrap();
        assert_eq!(same, id, "updated in place");
        assert_ne!(first, second);

        setup.open_draft(&setup.local, cx);
        assert_eq!(setup.shown(cx), None);
        cx.read(|cx| assert!(!id.is_open(cx)));
        setup.open_draft(&setup.other, cx);
        let (id, _) = setup.shown(cx).unwrap();

        let _host = connect(&setup.other, &setup.transport, cx);
        assert_eq!(setup.shown(cx), None);
        cx.read(|cx| assert!(!id.is_open(cx)));
    }

    #[gpui::test]
    fn stays_closed_until_the_device_connects_again(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx);
        setup.open_draft(&setup.other, cx);
        let (id, _) = setup.shown(cx).unwrap();
        cx.update(|_, cx| id.dismiss(cx));
        retry(&setup.other, cx);
        assert_eq!(setup.shown(cx), None);
        setup.open_draft(&setup.local, cx);
        setup.open_draft(&setup.other, cx);
        assert_eq!(
            setup.shown(cx),
            None,
            "switching tabs doesn't bring it back"
        );

        let host = connect(&setup.other, &setup.transport, cx);
        drop(host);
        cx.run_until_parked();
        let (_, status) = setup.shown(cx).unwrap();
        assert!(matches!(status, ConnectionStatus::Reconnecting { .. }));
    }

    #[test]
    fn reasons_read_as_sentences() {
        assert_eq!(
            capitalized("the device is offline"),
            "The device is offline"
        );
        assert_eq!(capitalized(""), "");
    }
}
