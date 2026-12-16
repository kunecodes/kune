use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use account::{Account, AccountError};
use client::Hosts;
use futures::{FutureExt as _, channel::oneshot};
use gpui::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use identity::Identity;
use protocol::{ClientMessage, DeviceId, HostMessage, ProtocolVersion};
use relay::{
    DialError, DialTarget, Node, NodeConfig, NodeEvent, PairingCode, PairingId, PairingRequest,
    Presence, RelayError, Trust,
};
use settings::{DeviceSettings, Settings as _};
use tokio::{runtime::Runtime, sync::mpsc, task::AbortHandle};
use ui::{Toast, ToastId, ToastKind};

pub use relay::{Connection, Serve};

use crate::transport::RelayTransport;

mod transport;

const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
// A link that stayed up this long starts the backoff over when it drops.
const STABLE: Duration = Duration::from_secs(30);
const WELCOME_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayStatus {
    SignedOut,
    Connecting,
    Online,
    Offline { error: String },
}

pub struct Remote {
    node: Node,
    runtime: Option<Runtime>,
    url: String,
    version: String,
    status: RelayStatus,
    peers: HashMap<DeviceId, Presence>,
    trust: Trust,
    // Other devices using this one's host right now.
    clients: Vec<(DeviceId, String)>,
    pairing_toasts: HashMap<PairingId, ToastId>,
    user: Option<String>,
    connecting: Option<Task<()>>,
    link: Option<AbortHandle>,
    _events: Task<()>,
    _observers: [Subscription; 2],
}

struct GlobalRemote(Entity<Remote>);

impl Global for GlobalRemote {}

// Call after `account::init` and `client::init`. `serve` hands out connections to this device's
// own host.
pub fn init(
    identity: Identity,
    serve: Serve,
    version: String,
    cx: &mut App,
) -> Result<(), RelayError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("kune-relay")
        .enable_all()
        .build()
        .map_err(|error| RelayError::Connect(error.to_string()))?;
    let (node, events) = Node::new(NodeConfig {
        name: identity.name().to_owned(),
        identity: Arc::new(identity),
        version: version.clone(),
        trust_path: paths::trust_file().into(),
        serve,
    })?;
    let remote = cx.new(|cx| Remote::new(node, events, runtime, version, cx));
    cx.set_global(GlobalRemote(remote));
    cx.on_app_quit(|cx| {
        let runtime = Remote::global(cx).update(cx, |this, _| this.runtime.take());
        if let Some(runtime) = runtime {
            runtime.shutdown_background();
        }
        async {}
    })
    .detach();
    Ok(())
}

impl Remote {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalRemote>().0.clone()
    }

    fn new(
        node: Node,
        mut events: mpsc::UnboundedReceiver<NodeEvent>,
        runtime: Runtime,
        version: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let _events = cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this.update(cx, |this, cx| this.handle(event, cx)).is_err() {
                    break;
                }
            }
        });
        let account = Account::global(cx);
        let _observers = [
            cx.observe(&account, |this, _, cx| this.sync_account(cx)),
            cx.observe_global::<DeviceSettings>(|this, cx| {
                this.node.set_accepting(cx.device_settings().remote_access);
                cx.notify();
            }),
        ];
        node.set_accepting(cx.device_settings().remote_access);
        let mut this = Self {
            trust: node.trust(),
            node,
            runtime: Some(runtime),
            url: relay::relay_url(&account::server_url()),
            version,
            status: RelayStatus::SignedOut,
            peers: HashMap::new(),
            clients: Vec::new(),
            pairing_toasts: HashMap::new(),
            user: None,
            connecting: None,
            link: None,
            _events,
            _observers,
        };
        this.sync_account(cx);
        this
    }

    pub fn status(&self) -> &RelayStatus {
        &self.status
    }

    // `None` while this device isn't on the relay and can't tell.
    pub fn presence(&self, device_id: DeviceId) -> Option<Presence> {
        (self.status == RelayStatus::Online).then(|| {
            self.peers.get(&device_id).copied().unwrap_or(Presence {
                device_id,
                online: false,
                accepting: false,
            })
        })
    }

    pub fn trust(&self) -> &Trust {
        &self.trust
    }

    // Paired with as a host: its projects show in the sidebar.
    pub fn is_host(&self, device_id: DeviceId) -> bool {
        self.trust.host(device_id).is_some()
    }

    pub fn is_client(&self, device_id: DeviceId) -> bool {
        self.trust
            .clients
            .iter()
            .any(|client| client.device_id == device_id)
    }

    pub fn connected_clients(&self) -> &[(DeviceId, String)] {
        &self.clients
    }

    // Stops using another device's host; using it again takes pairing again.
    pub fn forget_host(&mut self, device_id: DeviceId, cx: &mut Context<Self>) {
        if let Err(error) = self.node.remove_host(device_id) {
            Toast::new(ToastKind::Error, "Couldn't forget the device")
                .description(error.to_string())
                .show(cx);
        }
    }

    pub fn remove_client(&mut self, device_id: DeviceId, cx: &mut Context<Self>) {
        if let Err(error) = self.node.remove_client(device_id) {
            Toast::new(ToastKind::Error, "Couldn't remove the device's access")
                .description(error.to_string())
                .show(cx);
        }
    }

    // Pairs with `target` if needed, then says hello to its host and hangs up: the host's name
    // comes back. `on_pending` gets the code to compare while the host is asked.
    pub fn connect(
        &mut self,
        target: DialTarget,
        on_pending: impl FnOnce(PairingCode, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, DialError>> {
        let Some(runtime) = &self.runtime else {
            return Task::ready(Err(DialError::NotConnected));
        };
        let node = self.node.clone();
        let hello = ClientMessage::Hello {
            version: ProtocolVersion::CURRENT,
            device_id: node.device_id(),
            client_name: "kune".into(),
            client_version: self.version.clone(),
        };
        let (code_tx, code_rx) = oneshot::channel();
        let dial = runtime.spawn(async move {
            let mut connection = node
                .dial(target, move |code| _ = code_tx.send(code))
                .await?;
            let closed = || DialError::Failed(RelayError::ChannelClosed);
            connection.tx.send(hello).await.map_err(|_| closed())?;
            match tokio::time::timeout(WELCOME_TIMEOUT, connection.rx.recv()).await {
                Ok(Some(HostMessage::Welcome { host_name, .. })) => Ok(host_name),
                Ok(Some(HostMessage::Rejected { error })) => {
                    Err(DialError::Failed(RelayError::Protocol(error.message)))
                }
                Ok(_) => Err(closed()),
                Err(_) => Err(DialError::TimedOut),
            }
        });
        cx.spawn(async move |_, cx| {
            let mut dial = dial.fuse();
            let mut code = code_rx.fuse();
            let mut on_pending = Some(on_pending);
            loop {
                futures::select! {
                    code = code => {
                        if let (Ok(code), Some(on_pending)) = (code, on_pending.take()) {
                            cx.update(|cx| on_pending(code, cx));
                        }
                    }
                    result = dial => {
                        return result.unwrap_or(Err(DialError::NotConnected));
                    }
                }
            }
        })
    }

    fn sync_account(&mut self, cx: &mut Context<Self>) {
        let profile = Account::global(cx).read(cx).profile().cloned();
        if let Some(profile) = &profile {
            self.node.set_name(profile.device.name.clone());
        }
        let user = profile.map(|profile| profile.user.id);
        if user == self.user {
            return;
        }
        self.user = user;
        self.sync_hosts(cx);
        self.stop();
        if self.user.is_some() {
            self.status = RelayStatus::Connecting;
            self.connecting = Some(self.keep_connected(cx));
        } else {
            self.status = RelayStatus::SignedOut;
        }
        cx.notify();
    }

    fn stop(&mut self) {
        self.connecting = None;
        if let Some(link) = self.link.take() {
            link.abort();
        }
    }

    fn keep_connected(&mut self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut backoff = MIN_BACKOFF;
            loop {
                let token = cx.update(|cx| {
                    Account::global(cx).update(cx, |account, cx| account.access_token(cx))
                });
                let wait = match token.await {
                    Err(AccountError::SignedOut) => return,
                    Err(error) => Err(error.to_string()),
                    Ok(token) => {
                        let Ok(Some((link, url))) = this.update(cx, |this, _| {
                            let runtime = this.runtime.as_ref()?;
                            let node = this.node.clone();
                            let url = this.url.clone();
                            let token = token.clone();
                            let link = runtime.spawn(async move { node.run(&url, &token).await });
                            this.link = Some(link.abort_handle());
                            Some((link, this.url.clone()))
                        }) else {
                            return;
                        };
                        let started = Instant::now();
                        match link.await {
                            Err(_) => return,
                            Ok(Ok(())) => Ok(()),
                            Ok(Err(error)) => {
                                tracing::warn!(%error, url, "relay link ended");
                                if error.is_signed_out() {
                                    cx.update(|cx| {
                                        Account::global(cx).update(cx, |account, _| {
                                            account.expire_access_token(&token)
                                        })
                                    });
                                }
                                if error.is_replaced() {
                                    backoff = MAX_BACKOFF;
                                }
                                if started.elapsed() > STABLE {
                                    backoff = MIN_BACKOFF;
                                }
                                Err(error.to_string())
                            }
                        }
                    }
                };
                let alive = this.update(cx, |this, cx| {
                    this.link = None;
                    this.status = match wait {
                        Ok(()) => RelayStatus::Connecting,
                        Err(error) => RelayStatus::Offline { error },
                    };
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                if this
                    .update(cx, |this, cx| {
                        this.status = RelayStatus::Connecting;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
    }

    fn handle(&mut self, event: NodeEvent, cx: &mut Context<Self>) {
        match event {
            NodeEvent::Connected { peers } => {
                self.status = RelayStatus::Online;
                self.peers = peers
                    .into_iter()
                    .map(|peer| (peer.device_id, peer))
                    .collect();
            }
            NodeEvent::Presence(presence) => {
                if presence.online {
                    self.peers.insert(presence.device_id, presence);
                } else {
                    self.peers.remove(&presence.device_id);
                }
            }
            NodeEvent::Disconnected => {
                self.peers.clear();
                self.clients.clear();
                if self.status == RelayStatus::Online {
                    self.status = RelayStatus::Connecting;
                }
            }
            NodeEvent::PairingRequested(request) => self.ask(request, cx),
            NodeEvent::PairingEnded { id } => {
                if let Some(toast) = self.pairing_toasts.remove(&id) {
                    toast.dismiss(cx);
                }
            }
            NodeEvent::ClientConnected { device_id, name } => self.clients.push((device_id, name)),
            NodeEvent::ClientDisconnected { device_id } => {
                if let Some(index) = self.clients.iter().position(|(id, _)| *id == device_id) {
                    self.clients.remove(index);
                }
            }
            NodeEvent::TrustChanged => {
                self.trust = self.node.trust();
                self.sync_hosts(cx);
            }
        }
        cx.notify();
    }

    // Keeps a client for each paired host while signed in; each connects whenever its device
    // is reachable.
    fn sync_hosts(&self, cx: &mut Context<Self>) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let paired = match self.user {
            Some(_) => self.trust.hosts.clone(),
            None => Vec::new(),
        };
        let runtime = runtime.handle().clone();
        let node = self.node.clone();
        Hosts::global(cx).update(cx, |hosts, cx| {
            let gone: Vec<DeviceId> = hosts
                .remote_ids()
                .filter(|id| !paired.iter().any(|host| host.device_id == *id))
                .collect();
            for id in gone {
                hosts.remove(id, cx);
            }
            for host in paired {
                let transport = RelayTransport {
                    node: node.clone(),
                    runtime: runtime.clone(),
                    host_id: host.device_id,
                };
                hosts.add(host.device_id, host.name, transport, cx);
            }
        });
    }

    fn ask(&mut self, request: PairingRequest, cx: &mut Context<Self>) {
        let PairingRequest { id, name, code, .. } = request;
        let (deny, allow) = (self.node.clone(), self.node.clone());
        let toast = Toast::new(
            ToastKind::Info,
            format!("{name} wants to use this computer"),
        )
        .description(format!(
            "It can run agents in your projects here. Allow it only if {name} shows {code}."
        ))
        .persistent()
        .action("Deny", move |_, _| deny.respond(id, false))
        .action("Allow", move |_, _| allow.respond(id, true))
        .show(cx);
        self.pairing_toasts.insert(id, toast);
    }
}
