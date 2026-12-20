use std::{fmt, str::FromStr};

use gpui::{App, AppContext, Context, Entity, Global, Task};
use protocol::{DeviceId, ProjectId, ThreadId};

use crate::{Client, ClientInfo, HostInfo, Transport};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ThreadRef {
    pub host: DeviceId,
    pub thread: ThreadId,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ProjectRef {
    pub host: DeviceId,
    pub project: ProjectId,
}

impl fmt::Display for ThreadRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.host, self.thread)
    }
}

impl fmt::Display for ProjectRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.host, self.project)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct InvalidRef;

impl FromStr for ThreadRef {
    type Err = InvalidRef;

    fn from_str(text: &str) -> Result<Self, InvalidRef> {
        let (host, thread) = text.split_once('/').ok_or(InvalidRef)?;
        Ok(Self {
            host: host.parse().map_err(|_| InvalidRef)?,
            thread: thread.parse().map_err(|_| InvalidRef)?,
        })
    }
}

impl FromStr for ProjectRef {
    type Err = InvalidRef;

    fn from_str(text: &str) -> Result<Self, InvalidRef> {
        let (host, project) = text.split_once('/').ok_or(InvalidRef)?;
        Ok(Self {
            host: host.parse().map_err(|_| InvalidRef)?,
            project: project.parse().map_err(|_| InvalidRef)?,
        })
    }
}

struct Entry {
    client: Client,
    _run: Task<()>,
}

// Every host this app has a client for: this device's own first, then the others in the
// order they were added. Notifies when one is added or removed.
pub struct Hosts {
    info: ClientInfo,
    entries: Vec<Entry>,
}

struct GlobalHosts(Entity<Hosts>);

impl Global for GlobalHosts {}

// Starts the client for this device's own host and sets the `Hosts` global. Call once.
pub fn init(host: HostInfo, transport: impl Transport, info: ClientInfo, cx: &mut App) -> Client {
    let (client, run) = Client::start(host, transport, info.clone(), cx);
    let hosts = cx.new(|_| Hosts {
        info,
        entries: vec![Entry {
            client: client.clone(),
            _run: run,
        }],
    });
    cx.set_global(GlobalHosts(hosts));
    client
}

impl Hosts {
    pub fn global(cx: &App) -> Entity<Hosts> {
        cx.global::<GlobalHosts>().0.clone()
    }

    pub fn local(&self) -> &Client {
        &self.entries[0].client
    }

    pub fn get(&self, host: DeviceId) -> Option<&Client> {
        self.clients().find(|client| client.host_id() == host)
    }

    pub fn clients(&self) -> impl Iterator<Item = &Client> {
        self.entries.iter().map(|entry| &entry.client)
    }

    // Replaces a client the host already has.
    pub fn add(
        &mut self,
        host: HostInfo,
        transport: impl Transport,
        cx: &mut Context<Self>,
    ) -> Client {
        self.remove(host.id, cx);
        let (client, run) = Client::start(host, transport, self.info.clone(), cx);
        self.entries.push(Entry {
            client: client.clone(),
            _run: run,
        });
        cx.notify();
        client
    }

    // Stops the host's client: its connection closes and its requests fail. The local host
    // stays.
    pub fn remove(&mut self, host: DeviceId, cx: &mut Context<Self>) {
        let before = self.entries.len();
        let local = self.local().host_id();
        (self.entries).retain(|entry| entry.client.host_id() != host || host == local);
        if self.entries.len() != before {
            cx.notify();
        }
    }
}
