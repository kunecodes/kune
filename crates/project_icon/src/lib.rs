mod raster;

use std::collections::HashMap;

use client::{Client, HostStoreEvent, Hosts, ProjectRef};
use gpui::{
    App, AppContext, Context, Entity, Global, ImageSource, IntoElement, Pixels, RenderOnce, Styled,
    StyledImage, Subscription, Task, Window, img, px,
};
use protocol::DeviceId;
use settings::Settings;
use ui::{Color, Icon, IconName, IconSize};

use crate::raster::Raster;

pub const SIZE: Pixels = px(14.);

// The icon found in every project's folder, on every host. Made on first use, after
// `client::init`; notifies as they come in.
pub struct ProjectIcons {
    icons: HashMap<ProjectRef, Raster>,
    tasks: HashMap<ProjectRef, Task<()>>,
    hosts: HashMap<DeviceId, Subscription>,
    _hosts: Subscription,
}

struct GlobalIcons(Entity<ProjectIcons>);

impl Global for GlobalIcons {}

impl ProjectIcons {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(icons) = cx.try_global::<GlobalIcons>() {
            return icons.0.clone();
        }
        let icons = cx.new(Self::new);
        cx.set_global(GlobalIcons(icons.clone()));
        icons
    }

    fn new(cx: &mut Context<Self>) -> Self {
        let _hosts = cx.observe(&Hosts::global(cx), |this, _, cx| this.sync_hosts(cx));
        let mut this = Self {
            icons: HashMap::new(),
            tasks: HashMap::new(),
            hosts: HashMap::new(),
            _hosts,
        };
        this.sync_hosts(cx);
        this
    }

    fn sync_hosts(&mut self, cx: &mut Context<Self>) {
        let clients: Vec<Client> = Hosts::global(cx).read(cx).clients().cloned().collect();
        let known = |host: &DeviceId| clients.iter().any(|client| client.host_id() == *host);
        self.hosts.retain(|host, _| known(host));
        self.icons.retain(|project, _| known(&project.host));
        self.tasks.retain(|project, _| known(&project.host));
        for client in &clients {
            let host = client.host_id();
            if self.hosts.contains_key(&host) {
                continue;
            }
            let store = client.host_store();
            let events = cx.subscribe(&store, move |this, _, event, cx| {
                let project = |id| ProjectRef { host, project: id };
                match event {
                    HostStoreEvent::Snapshot => this.load_all(host, cx),
                    HostStoreEvent::ProjectAdded(id) | HostStoreEvent::ProjectUpdated(id) => {
                        this.load(project(*id), cx)
                    }
                    HostStoreEvent::ProjectRemoved(id) => {
                        this.icons.remove(&project(*id));
                        this.tasks.remove(&project(*id));
                    }
                    _ => {}
                }
            });
            self.hosts.insert(host, events);
            if store.read(cx).is_loaded() {
                self.load_all(host, cx);
            }
        }
    }

    // A snapshot comes with every (re)connect, so icons added since are picked up then.
    fn load_all(&mut self, host: DeviceId, cx: &mut Context<Self>) {
        let Some(client) = Client::for_host(host, cx) else {
            return;
        };
        let projects: Vec<ProjectRef> = (client.host_store().read(cx).projects().iter())
            .map(|project| client.project_ref(project.id))
            .collect();
        let keep = |project: &ProjectRef| project.host != host || projects.contains(project);
        self.icons.retain(|project, _| keep(project));
        self.tasks.retain(|project, _| keep(project));
        for project in projects {
            self.load(project, cx);
        }
    }

    fn load(&mut self, project: ProjectRef, cx: &mut Context<Self>) {
        let Some(client) = Client::for_host(project.host, cx) else {
            return;
        };
        let icon = client.project_icon(project.project, cx);
        let task = cx.spawn(async move |this, cx| {
            let icon = icon.await;
            this.update(cx, |this, cx| {
                match icon {
                    Ok(Some(icon)) => _ = this.icons.insert(project, Raster::new(icon)),
                    Ok(None) => _ = this.icons.remove(&project),
                    Err(error) => {
                        tracing::debug!(%project, %error, "couldn't load the project icon");
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.tasks.insert(project, task);
    }
}

// Rasterizes the icons for the window's scale; call while rendering, before `image`.
pub fn prepare(window: &Window, cx: &mut App) {
    ProjectIcons::global(cx).update(cx, |icons, cx| {
        for icon in icons.icons.values_mut() {
            icon.prepare(SIZE, window, cx);
        }
    });
}

// `None` without an icon, or with `settings.show_project_icons` off.
pub fn image(project: ProjectRef, cx: &App) -> Option<ImageSource> {
    if !cx.settings().show_project_icons {
        return None;
    }
    let icons = cx.try_global::<GlobalIcons>()?.0.read(cx);
    icons.icons.get(&project).map(Raster::image)
}

// A project's icon, or a folder.
#[derive(IntoElement)]
pub struct ProjectIcon(ProjectRef);

impl ProjectIcon {
    pub fn new(project: ProjectRef) -> Self {
        Self(project)
    }
}

impl RenderOnce for ProjectIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        prepare(window, cx);
        mark(image(self.0, cx))
    }
}

pub fn mark(image: Option<ImageSource>) -> gpui::AnyElement {
    match image {
        Some(image) => img(image)
            .flex_none()
            .size(SIZE)
            .rounded(px(3.))
            .with_fallback(|| folder().into_any_element())
            .into_any_element(),
        None => folder().into_any_element(),
    }
}

fn folder() -> Icon {
    Icon::new(IconName::Folder)
        .icon_size(IconSize::Small)
        .color(Color::Muted)
}
