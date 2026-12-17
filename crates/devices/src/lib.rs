mod transport;

use std::{
    collections::HashMap,
    pin::pin,
    sync::{Arc, Mutex},
};

use account::Account;
use client::{HostInfo, Hosts};
use futures::{
    FutureExt, StreamExt,
    channel::mpsc as fmpsc,
    future::{BoxFuture, Either, select},
};
use gpui::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use identity::Identity;
use protocol::{
    DeviceId, PublicKey, Timestamp,
    relay::{DirectoryDevice, PairingCode},
};
use remote::{
    Connection, DialError, KnownHost, Link, LinkConfig, LinkState, LinkStatus, PairingRequest,
    Trust, TrustError, TrustGate, TrustState,
};
use tokio::sync::oneshot;
use uuid::Uuid;
use x25519_dalek::StaticSecret;

pub use transport::RelayTransport;

pub(crate) type LinkSlot = Arc<Mutex<Option<Arc<Link>>>>;

// Connects an admitted remote device to this device's host.
pub type ConnectHost = Arc<dyn Fn(DeviceId) -> Connection + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pairing {
    // `code` once the handshake is done: what both screens show.
    Waiting { code: Option<PairingCode> },
    Failed(DialError),
}

struct GlobalDevices(Entity<Devices>);

impl Global for GlobalDevices {}

pub struct ThisDevice {
    pub id: DeviceId,
    pub name: String,
    pub private_key: StaticSecret,
}

impl ThisDevice {
    pub fn new(identity: &Identity) -> Self {
        Self {
            id: identity.id(),
            name: identity.name().to_owned(),
            private_key: identity.private_key().clone(),
        }
    }
}

// This device among the account's: the relay link while signed in, who may control this
// device, the devices it controls (added to `Hosts`), and pairing either way.
pub struct Devices {
    me: ThisDevice,
    trust: Arc<Trust>,
    trust_state: TrustState,
    connect: ConnectHost,
    slot: LinkSlot,
    link: Option<Running>,
    requests: Vec<Request>,
    next_request: u64,
    pairing: HashMap<DeviceId, Pairing>,
    pairing_tasks: HashMap<DeviceId, Vec<Task<()>>>,
    added: HashMap<DeviceId, PublicKey>,
    // The `accepts_remote` last sent to the account, so a failure isn't retried in a loop.
    hint_sent: Option<bool>,
    _subscriptions: Vec<Subscription>,
    _trust_task: Task<()>,
}

// A `PairingRequest` waits in its own task, so it's dropped (and leaves this list) when the
// device stops waiting.
struct Request {
    id: u64,
    device: DirectoryDevice,
    code: PairingCode,
    answer: oneshot::Sender<bool>,
}

struct Running {
    account: Uuid,
    link: Arc<Link>,
    state: LinkState,
    _tasks: Vec<Task<()>>,
}

// Call after `client::init` and `account::init`. A corrupt trust file is moved aside: the
// device starts over with nobody trusted and incoming connections off.
pub fn init(me: ThisDevice, connect: ConnectHost, cx: &mut App) -> Result<(), TrustError> {
    let path = paths::remote_file();
    let trust = match Trust::load(path) {
        Ok(trust) => trust,
        Err(error @ TrustError::Corrupt { .. }) => {
            tracing::error!(%error, "starting over with an empty trust file");
            let _ = std::fs::rename(path, path.with_extension("json.corrupt"));
            Trust::load(path)?
        }
        Err(error) => return Err(error),
    };
    let devices = cx.new(|cx| Devices::new(me, Arc::new(trust), connect, cx));
    cx.set_global(GlobalDevices(devices));
    Ok(())
}

impl Devices {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalDevices>().0.clone()
    }

    // `None` when `init` failed.
    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalDevices>()
            .map(|global| global.0.clone())
    }

    fn new(
        me: ThisDevice,
        trust: Arc<Trust>,
        connect: ConnectHost,
        cx: &mut Context<Self>,
    ) -> Self {
        let account = Account::global(cx);
        let mut changes = trust.subscribe();
        let trust_task = cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                let state = changes.borrow_and_update().clone();
                let updated = this.update(cx, |this, cx| {
                    this.trust_state = state;
                    this.sync_hosts(cx);
                    this.sync_accepts_remote(cx);
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            me,
            trust_state: trust.state(),
            trust,
            connect,
            slot: LinkSlot::default(),
            link: None,
            requests: Vec::new(),
            next_request: 0,
            pairing: HashMap::new(),
            pairing_tasks: HashMap::new(),
            added: HashMap::new(),
            hint_sent: None,
            _subscriptions: vec![cx.observe(&account, |this, _, cx| this.sync_account(cx))],
            _trust_task: trust_task,
        };
        this.sync_hosts(cx);
        this.sync_account(cx);
        this
    }

    pub fn id(&self) -> DeviceId {
        self.me.id
    }

    // As the account knows it, once the relay said.
    pub fn name(&self) -> &str {
        self.link_state()
            .and_then(|state| state.device(self.me.id))
            .map_or(&self.me.name, |device| &device.name)
    }

    // `None` while signed out.
    pub fn status(&self) -> Option<LinkStatus> {
        self.link.as_ref().map(|running| running.state.status)
    }

    pub fn link_state(&self) -> Option<&LinkState> {
        self.link.as_ref().map(|running| &running.state)
    }

    // The account's other devices, as the relay last said.
    pub fn others(&self) -> impl Iterator<Item = &DirectoryDevice> {
        self.link_state()
            .into_iter()
            .flat_map(|state| &state.devices)
            .filter(|device| device.id != self.me.id)
    }

    pub fn trust(&self) -> &TrustState {
        &self.trust_state
    }

    // Devices waiting for the user to approve them, oldest first.
    pub fn requests(&self) -> impl Iterator<Item = (&DirectoryDevice, PairingCode)> {
        self.requests
            .iter()
            .map(|request| (&request.device, request.code))
    }

    pub fn pairing(&self, device: DeviceId) -> Option<Pairing> {
        self.pairing.get(&device).copied()
    }

    // Lets the account's devices ask to control this one (pairing first). Off closes every
    // incoming channel. The account directory's `accepts_remote` follows, as a hint, once the
    // relay is connected.
    pub fn set_accept_incoming(&mut self, accept: bool, _cx: &mut Context<Self>) {
        if let Err(error) = self.trust.set_accept_incoming(accept) {
            tracing::error!(%error, "couldn't save whether this device accepts connections");
            return;
        }
        if !accept && let Some(running) = &self.link {
            running.link.close_incoming(None);
        }
    }

    fn sync_accepts_remote(&mut self, cx: &mut Context<Self>) {
        let want = self.trust_state.accept_incoming;
        let Some(running) = &self.link else {
            return;
        };
        let Some(me) = running.state.device(self.me.id) else {
            return;
        };
        if running.state.status != LinkStatus::Ready
            || me.accepts_remote == want
            || self.hint_sent == Some(want)
        {
            return;
        }
        self.hint_sent = Some(want);
        let id = self.me.id;
        let update = Account::global(cx).update(cx, |account, cx| {
            account.update_device(id, None, Some(want), cx)
        });
        log_failure(
            update,
            "couldn't tell the account whether this device accepts connections",
            cx,
        );
    }

    pub fn approve(&mut self, device: DeviceId, cx: &mut Context<Self>) {
        self.answer(device, true, cx);
    }

    pub fn deny(&mut self, device: DeviceId, cx: &mut Context<Self>) {
        self.answer(device, false, cx);
    }

    // Stops a device controlling this one; it must pair again.
    pub fn revoke(&mut self, device: DeviceId, _cx: &mut Context<Self>) {
        if let Err(error) = self.trust.revoke(device) {
            tracing::error!(%error, "couldn't revoke a device");
            return;
        }
        if let Some(running) = &self.link {
            running.link.close_incoming(Some(device));
        }
    }

    // Asks `device` to let this one control it. Its user approves after checking the code
    // `pairing(device)` shows; then it's added to `Hosts`.
    pub fn pair(&mut self, device: DeviceId, cx: &mut Context<Self>) {
        let Some(running) = &self.link else {
            return;
        };
        let Some(entry) = running.state.device(device).cloned() else {
            return;
        };
        let (code_tx, code_rx) = oneshot::channel();
        let dial = running.link.dial(device, entry.public_key, Some(code_tx));
        self.pairing.insert(device, Pairing::Waiting { code: None });
        let code = cx.spawn(async move |this, cx| {
            if let Ok(code) = code_rx.await {
                this.update(cx, |this, cx| {
                    if let Some(Pairing::Waiting { code: shown }) = this.pairing.get_mut(&device) {
                        *shown = Some(code);
                        cx.notify();
                    }
                })
                .ok();
            }
        });
        let dialing = cx.spawn(async move |this, cx| {
            let result = dial.await;
            this.update(cx, |this, cx| this.paired(entry, result, cx))
                .ok();
        });
        self.pairing_tasks.insert(device, vec![code, dialing]);
        cx.notify();
    }

    pub fn cancel_pairing(&mut self, device: DeviceId, cx: &mut Context<Self>) {
        self.pairing_tasks.remove(&device);
        if self.pairing.remove(&device).is_some() {
            cx.notify();
        }
    }

    // Stops controlling `device`: its pinned key goes, and so does its client.
    pub fn forget(&mut self, device: DeviceId, _cx: &mut Context<Self>) {
        if let Err(error) = self.trust.forget(device) {
            tracing::error!(%error, "couldn't forget a device");
            return;
        }
        if let Some(running) = &self.link {
            running.link.close_outgoing(device);
        }
    }

    pub fn rename(&mut self, device: DeviceId, name: String, cx: &mut Context<Self>) {
        let update = Account::global(cx).update(cx, |account, cx| {
            account.update_device(device, Some(name), None, cx)
        });
        log_failure(update, "couldn't rename a device", cx);
    }

    // Removes another device from the account: it's signed out and every host drops its trust.
    pub fn remove(&mut self, device: DeviceId, cx: &mut Context<Self>) {
        let removal =
            Account::global(cx).update(cx, |account, cx| account.remove_device(device, cx));
        log_failure(removal, "couldn't remove a device", cx);
    }

    fn answer(&mut self, device: DeviceId, approve: bool, cx: &mut Context<Self>) {
        if let Some(index) = self.requests.iter().position(|r| r.device.id == device) {
            let _ = self.requests.remove(index).answer.send(approve);
            cx.notify();
        }
    }

    // One request per device: a newer one replaces it, and the older expires.
    fn add_request(&mut self, mut request: PairingRequest, cx: &mut Context<Self>) {
        self.next_request += 1;
        let id = self.next_request;
        let (answer, answered) = oneshot::channel();
        self.requests.retain(|r| r.device.id != request.device.id);
        self.requests.push(Request {
            id,
            device: request.device.clone(),
            code: request.code,
            answer,
        });
        cx.spawn(async move |this, cx| {
            let answer = {
                let expired = pin!(request.expired());
                match select(answered, expired).await {
                    Either::Left((answer, _)) => answer.ok(),
                    Either::Right(_) => None,
                }
            };
            match answer {
                Some(true) => request.approve(),
                Some(false) => request.deny(),
                None => drop(request),
            }
            this.update(cx, |this, cx| {
                let before = this.requests.len();
                this.requests.retain(|r| r.id != id);
                if this.requests.len() != before {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn paired(
        &mut self,
        device: DirectoryDevice,
        result: Result<Connection, DialError>,
        cx: &mut Context<Self>,
    ) {
        self.pairing_tasks.remove(&device.id);
        match result {
            // The host's client dials its own channel; this one only paired.
            Ok(_) => {
                self.pairing.remove(&device.id);
                let pinned = self.trust.pin(KnownHost {
                    device_id: device.id,
                    public_key: device.public_key,
                    name: device.name,
                    platform: device.platform,
                    paired_at: Timestamp::now(),
                });
                if let Err(error) = pinned {
                    tracing::error!(%error, "couldn't save a paired device");
                }
            }
            Err(error) => {
                self.pairing.insert(device.id, Pairing::Failed(error));
            }
        }
        cx.notify();
    }

    fn sync_account(&mut self, cx: &mut Context<Self>) {
        let account = Account::global(cx).read(cx);
        let signed_in = account
            .profile()
            .and_then(|profile| profile.user.id.parse::<Uuid>().ok());
        let server = account.server().to_owned();
        match (signed_in, &self.link) {
            // Signed in again after the relay refused the token.
            (Some(user), Some(running)) if running.account == user => {
                if running.state.status == LinkStatus::SignedOut {
                    running.link.reconnect_now();
                }
            }
            (Some(user), _) => self.start_link(user, &server, cx),
            (None, None) => {}
            (None, Some(_)) => self.stop_link(cx),
        }
    }

    fn start_link(&mut self, account: Uuid, server: &str, cx: &mut Context<Self>) {
        self.stop_link(cx);
        self.hint_sent = None;
        let connect = self.connect.clone();
        let (gate, mut requests) =
            TrustGate::new(self.trust.clone(), move |peer| connect(peer.device.id));
        let (tokens_tx, mut tokens_rx) = fmpsc::unbounded();
        let config = LinkConfig {
            url: relay_url(server),
            account,
            device_id: self.me.id,
            private_key: self.me.private_key.clone(),
            name: self.me.name.clone(),
            platform: std::env::consts::OS.into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            tokens: Arc::new(AccountTokens(tokens_tx)),
            gatekeeper: Some(Arc::new(gate)),
        };
        let link = match Link::start(config) {
            Ok(link) => Arc::new(link),
            Err(error) => {
                tracing::error!(%error, "couldn't start the relay link");
                return;
            }
        };

        let tokens = cx.spawn(async move |_, cx| {
            while let Some(reply) = tokens_rx.next().await {
                let token =
                    cx.update(|cx| Account::global(cx).update(cx, |a, cx| a.access_token(cx)));
                let _ = reply.send(token.await.ok());
            }
        });
        let mut state = link.state();
        let watch_state = cx.spawn(async move |this, cx| {
            while state.changed().await.is_ok() {
                let next = state.borrow_and_update().clone();
                let updated = this.update(cx, |this, cx| {
                    if let Some(running) = &mut this.link {
                        running.state = next;
                        this.sync_accepts_remote(cx);
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        let watch_requests = cx.spawn(async move |this, cx| {
            while let Some(request) = requests.recv().await {
                let updated = this.update(cx, |this, cx| this.add_request(request, cx));
                if updated.is_err() {
                    break;
                }
            }
        });

        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(link.clone());
        self.link = Some(Running {
            account,
            state: link.state().borrow().clone(),
            link,
            _tasks: vec![tokens, watch_state, watch_requests],
        });
        cx.notify();
    }

    fn stop_link(&mut self, cx: &mut Context<Self>) {
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.link = None;
        self.requests.clear();
        self.pairing.clear();
        self.pairing_tasks.clear();
        cx.notify();
    }

    // A client per paired host, over the relay. Forgotten hosts' clients go.
    fn sync_hosts(&mut self, cx: &mut Context<Self>) {
        let pinned: HashMap<DeviceId, KnownHost> = self
            .trust_state
            .hosts
            .iter()
            .map(|host| (host.device_id, host.clone()))
            .collect();
        let trust_hosts = self.trust_state.hosts.clone();
        let slot = self.slot.clone();
        let added = &mut self.added;
        Hosts::global(cx).update(cx, |hosts, cx| {
            added.retain(|id, key| {
                let keep = pinned.get(id).is_some_and(|host| host.public_key == *key);
                if !keep {
                    hosts.remove(*id, cx);
                }
                keep
            });
            // In the order they were paired.
            for host in &trust_hosts {
                if added.contains_key(&host.device_id) {
                    continue;
                }
                let info = HostInfo {
                    id: host.device_id,
                    name: host.name.clone(),
                    local: false,
                };
                hosts.add(
                    info,
                    RelayTransport::new(slot.clone(), host.device_id, host.public_key),
                    cx,
                );
                added.insert(host.device_id, host.public_key);
            }
        });
    }
}

// How people write an OS's name, from `std::env::consts::OS`.
pub fn platform_name(platform: &str) -> &str {
    match platform {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    }
}

fn relay_url(server: &str) -> String {
    let server = server.trim_end_matches('/');
    let socket = match server.split_once("://") {
        Some(("https", rest)) => format!("wss://{rest}"),
        Some((_, rest)) => format!("ws://{rest}"),
        None => format!("ws://{server}"),
    };
    format!("{socket}/relay/v1")
}

fn log_failure(
    task: Task<Result<(), account::AccountError>>,
    what: &'static str,
    cx: &mut Context<Devices>,
) {
    cx.spawn(async move |_, _| {
        if let Err(error) = task.await {
            tracing::warn!(%error, "{what}");
        }
    })
    .detach();
}

// The link asks for a token from its own thread; the account lives on GPUI's.
struct AccountTokens(fmpsc::UnboundedSender<oneshot::Sender<Option<String>>>);

impl remote::TokenSource for AccountTokens {
    fn token(&self) -> BoxFuture<'static, Option<String>> {
        let (reply, answer) = oneshot::channel();
        let sent = self.0.unbounded_send(reply).is_ok();
        async move {
            if !sent {
                return None;
            }
            answer.await.ok().flatten()
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platforms_read_as_people_write_them() {
        assert_eq!(platform_name("macos"), "macOS");
        assert_eq!(platform_name("freebsd"), "freebsd");
    }

    #[test]
    fn the_relay_is_on_the_account_server() {
        assert_eq!(relay_url("https://kune.codes"), "wss://kune.codes/relay/v1");
        assert_eq!(
            relay_url("http://localhost:8787/"),
            "ws://localhost:8787/relay/v1"
        );
    }
}
