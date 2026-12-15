use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Task};
use protocol::DeviceId;

use crate::{Client, ClientError, ClientInfo, ConnectionStatus, Transport};

pub type HostId = DeviceId;

#[derive(Clone, Debug)]
pub struct HostSpec {
    pub id: HostId,
    // Shown until the host names itself in `Welcome`.
    pub name: String,
    pub local: bool,
}

#[derive(Default)]
pub struct Hosts {
    entries: Vec<Entry>,
}

struct Entry {
    client: Client,
    _run: Task<()>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostsEvent {
    Added(HostId),
    Removed(HostId),
}

impl EventEmitter<HostsEvent> for Hosts {}

struct GlobalHosts(Entity<Hosts>);

impl Global for GlobalHosts {}

pub fn init(cx: &mut App) -> Entity<Hosts> {
    let hosts = cx.new(|_| Hosts::default());
    cx.set_global(GlobalHosts(hosts.clone()));
    hosts
}

impl Hosts {
    pub fn global(cx: &App) -> Entity<Hosts> {
        cx.global::<GlobalHosts>().0.clone()
    }

    pub fn client(id: HostId, cx: &App) -> Option<Client> {
        Self::global(cx).read(cx).get(id)
    }

    pub fn add(
        &mut self,
        host: HostSpec,
        transport: impl Transport,
        info: ClientInfo,
        cx: &mut Context<Self>,
    ) -> Client {
        let id = host.id;
        self.remove(id, cx);
        let (client, run) = Client::start(host, transport, info, cx);
        self.entries.push(Entry {
            client: client.clone(),
            _run: run,
        });
        cx.emit(HostsEvent::Added(id));
        cx.notify();
        client
    }

    pub fn remove(&mut self, id: HostId, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.entries.iter().position(|e| e.client.host_id() == id) else {
            return false;
        };
        let entry = self.entries.remove(ix);
        entry.client.disconnect();
        let error = ClientError::Disconnected;
        entry.client.status().update(cx, |status, cx| {
            *status = ConnectionStatus::Disconnected { error };
            cx.notify();
        });
        cx.emit(HostsEvent::Removed(id));
        cx.notify();
        true
    }

    pub fn clients(&self) -> impl Iterator<Item = &Client> {
        self.entries.iter().map(|entry| &entry.client)
    }

    pub fn get(&self, id: HostId) -> Option<Client> {
        self.clients().find(|c| c.host_id() == id).cloned()
    }

    pub fn local(&self) -> Option<Client> {
        self.clients().find(|c| c.is_local()).cloned()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
