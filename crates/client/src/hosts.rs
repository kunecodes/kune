use std::cmp::Reverse;

use gpui::{App, AppContext as _, Context, Entity, Global};
use protocol::{DeviceId, Project, ProjectId, Thread, ThreadId};

use crate::{Client, ClientInfo, ConnectionStatus, Transport};

// One project as the user sees it: the same repository's folders on each device. `id` is the
// copy that stands for it, this device's when there is one.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectGroup {
    pub id: ProjectId,
    pub name: String,
    pub copies: Vec<ProjectCopy>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectCopy {
    pub host_id: DeviceId,
    pub project_id: ProjectId,
}

impl ProjectGroup {
    pub fn copy_on(&self, host_id: DeviceId) -> Option<ProjectId> {
        (self.copies.iter())
            .find(|copy| copy.host_id == host_id)
            .map(|copy| copy.project_id)
    }

    pub fn contains(&self, project_id: ProjectId) -> bool {
        self.copies.iter().any(|copy| copy.project_id == project_id)
    }
}

// Copies merge by `Project::repo`, one per device: a second clone on the same device stays a
// project of its own, as does every folder outside git.
pub fn group_projects<'a>(
    hosts: impl IntoIterator<Item = (DeviceId, &'a [Project])>,
) -> Vec<ProjectGroup> {
    let mut groups: Vec<(Option<&str>, ProjectGroup)> = Vec::new();
    for (host_id, projects) in hosts {
        for project in projects {
            let copy = ProjectCopy {
                host_id,
                project_id: project.id,
            };
            let repo = project.repo.as_deref();
            let joined = repo.and_then(|repo| {
                groups.iter_mut().find(|(group_repo, group)| {
                    *group_repo == Some(repo) && group.copy_on(host_id).is_none()
                })
            });
            match joined {
                Some((_, group)) => group.copies.push(copy),
                None => groups.push((
                    repo,
                    ProjectGroup {
                        id: project.id,
                        name: project.name.clone(),
                        copies: vec![copy],
                    },
                )),
            }
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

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

    // This device's own name for the local host.
    pub fn device_name(&self, host_id: DeviceId) -> &str {
        match self.name(host_id) {
            Some(name) => name,
            None if host_id == self.local.host_id() => &self.info.name,
            None => "Another device",
        }
    }

    pub fn is_connected(&self, host_id: DeviceId, cx: &App) -> bool {
        self.get(host_id).is_some_and(|client| {
            matches!(client.status().read(cx), ConnectionStatus::Connected { .. })
        })
    }

    pub fn host_of_thread(&self, thread_id: ThreadId, cx: &App) -> Option<&Client> {
        (self.clients()).find(|client| client.host_store().read(cx).thread(thread_id).is_some())
    }

    pub fn host_of_project(&self, project_id: ProjectId, cx: &App) -> Option<&Client> {
        (self.clients()).find(|client| client.host_store().read(cx).project(project_id).is_some())
    }

    // Every host's projects, the same repository's copies together; this device's first.
    pub fn project_groups(&self, cx: &App) -> Vec<ProjectGroup> {
        group_projects(self.clients().map(|client| {
            let store = client.host_store().read(cx);
            (client.host_id(), store.projects())
        }))
    }

    pub fn group_of(&self, project_id: ProjectId, cx: &App) -> Option<ProjectGroup> {
        (self.project_groups(cx).into_iter()).find(|group| group.contains(project_id))
    }

    // The group's active threads from every copy, in the order a host's store lists them.
    pub fn group_threads<'a>(&self, group: &ProjectGroup, cx: &'a App) -> Vec<&'a Thread> {
        let mut threads: Vec<&Thread> = (group.copies.iter())
            .filter_map(|copy| Some((self.get(copy.host_id)?, copy.project_id)))
            .flat_map(|(client, project_id)| {
                client.host_store().read(cx).threads(project_id).active
            })
            .collect();
        threads.sort_by_key(|t| Reverse((t.pinned_at, t.updated_at, t.created_at, t.id.as_uuid())));
        threads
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

#[cfg(test)]
mod tests {
    use protocol::Timestamp;

    use super::*;

    fn project(name: &str, repo: Option<&str>) -> Project {
        Project {
            id: ProjectId::generate(),
            name: name.into(),
            root: format!("/repos/{name}").into(),
            created_at: Timestamp(0),
            repo: repo.map(Into::into),
        }
    }

    #[test]
    fn copies_of_a_repository_group_once_per_device() {
        let (here, there) = (DeviceId::generate(), DeviceId::generate());
        let kune = project("kune", Some("commit:a"));
        let notes = project("notes", None);
        let second_clone = project("kune-2", Some("commit:a"));
        let local = [kune.clone(), notes.clone(), second_clone.clone()];
        let remote_kune = project("kune", Some("commit:a"));
        let remote_notes = project("notes", None);
        let remote = [remote_notes.clone(), remote_kune.clone()];

        let groups = group_projects([(here, &local[..]), (there, &remote[..])]);
        let copies = |group: &ProjectGroup| -> Vec<ProjectId> {
            group.copies.iter().map(|copy| copy.project_id).collect()
        };
        assert_eq!(groups.len(), 4);
        assert_eq!(groups[0].id, kune.id);
        assert_eq!(copies(&groups[0]), [kune.id, remote_kune.id]);
        assert_eq!(groups[0].copy_on(there), Some(remote_kune.id));
        assert_eq!(copies(&groups[1]), [notes.id]);
        assert_eq!(copies(&groups[2]), [second_clone.id]);
        assert_eq!(copies(&groups[3]), [remote_notes.id]);
        assert_eq!(groups[3].name, "notes");
    }
}
