use gpui::{App, AppContext as _, Context, Entity, Global};
use protocol::{DeviceId, Project, ProjectId, Thread, ThreadId};

use crate::{Client, ClientInfo, Transport};

// Every host this app talks to: this device's own, always first, then other devices' over the
// relay. Notifies when one is added or removed.
pub struct Hosts {
    info: ClientInfo,
    local: Client,
    remote: Vec<RemoteHost>,
}

struct RemoteHost {
    client: Client,
    name: String,
}

struct GlobalHosts(Entity<Hosts>);

impl Global for GlobalHosts {}

// Connects to this device's own host, whose id is `info.device_id`.
pub fn init(transport: impl Transport, info: ClientInfo, cx: &mut App) {
    let local = Client::start(info.device_id, transport, info.clone(), cx);
    let hosts = cx.new(|_| Hosts {
        info,
        local,
        remote: Vec::new(),
    });
    cx.set_global(GlobalHosts(hosts));
}

impl Hosts {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalHosts>().0.clone()
    }

    pub fn local(&self) -> &Client {
        &self.local
    }

    pub fn is_local(&self, client: &Client) -> bool {
        client.same(&self.local)
    }

    pub fn clients(&self) -> impl Iterator<Item = &Client> {
        std::iter::once(&self.local).chain(self.remote.iter().map(|host| &host.client))
    }

    pub fn get(&self, host_id: DeviceId) -> Option<&Client> {
        self.clients().find(|client| client.host_id() == host_id)
    }

    // The device's name for a remote host, `None` for the local one.
    pub fn name(&self, host_id: DeviceId) -> Option<&str> {
        self.remote
            .iter()
            .find(|host| host.client.host_id() == host_id)
            .map(|host| host.name.as_str())
    }

    pub fn thread<'a>(&self, thread_id: ThreadId, cx: &'a App) -> Option<&'a Thread> {
        self.clients()
            .find_map(|client| client.host_store().read(cx).thread(thread_id))
    }

    pub fn project<'a>(&self, project_id: ProjectId, cx: &'a App) -> Option<&'a Project> {
        self.clients()
            .find_map(|client| client.host_store().read(cx).project(project_id))
    }

    pub fn remote_ids(&self) -> impl Iterator<Item = DeviceId> + '_ {
        self.remote.iter().map(|host| host.client.host_id())
    }

    // Starts connecting to another device's host; a no-op if it's already here.
    pub fn add(
        &mut self,
        host_id: DeviceId,
        name: String,
        transport: impl Transport,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self
            .remote
            .iter_mut()
            .find(|h| h.client.host_id() == host_id)
        {
            if host.name != name {
                host.name = name;
                cx.notify();
            }
            return;
        }
        let client = Client::start(host_id, transport, self.info.clone(), cx);
        self.remote.push(RemoteHost { client, name });
        cx.notify();
    }

    pub fn remove(&mut self, host_id: DeviceId, cx: &mut Context<Self>) {
        let Some(index) = self
            .remote
            .iter()
            .position(|h| h.client.host_id() == host_id)
        else {
            return;
        };
        let host = self.remote.remove(index);
        host.client.stop(cx);
        cx.notify();
    }
}
