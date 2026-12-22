mod raster;

use std::collections::HashMap;

use client::{Client, HostStoreEvent, Hosts, ProjectRef};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, Global, Hsla, ImageSource,
    IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, StyledImage,
    Subscription, Task, TextAlign, Window, canvas, div, img, point, px,
};
use protocol::DeviceId;
use settings::Settings;
use theme::ActiveTheme;

use crate::raster::Raster;

pub use crate::raster::read;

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

// A project's icon, or the first letter of its name.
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
        let name = Client::for_host(self.0.host, cx)
            .and_then(|client| {
                let store = client.host_store().read(cx);
                Some(store.project(self.0.project)?.name.clone())
            })
            .unwrap_or_default();
        mark(image(self.0, cx), &name, cx)
    }
}

pub fn mark(image: Option<ImageSource>, name: &str, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let (bg, fg) = (colors.border, colors.muted);
    let letter = initial(name);
    match image {
        Some(image) => img(image)
            .flex_none()
            .size(SIZE)
            .rounded(px(3.))
            .with_fallback(move || letter_box(letter, bg, fg))
            .into_any_element(),
        None => letter_box(letter, bg, fg),
    }
}

// The first letter of a project's name, in the middle of its parent and in its text style.
pub fn letter(name: &str) -> Option<impl IntoElement + use<>> {
    initial(name).map(centered)
}

fn initial(name: &str) -> Option<char> {
    (name.chars())
        .find(|c| c.is_alphanumeric())
        .and_then(|c| c.to_uppercase().next())
}

fn letter_box(letter: Option<char>, bg: Hsla, fg: Hsla) -> AnyElement {
    div()
        .flex_none()
        .size(SIZE)
        .rounded(px(4.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(9.))
        .font_weight(FontWeight::SEMIBOLD)
        .children(letter.map(centered))
        .into_any_element()
}

// Layout rounds a text's box to whole pixels, which shows at this size: letters an odd number
// of pixels wide would sit off center. Painted glyphs can start between pixels.
fn centered(letter: char) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let style = window.text_style();
            let size = style.font_size.to_pixels(window.rem_size());
            let text = SharedString::from(letter.to_string());
            let run = style.to_run(text.len());
            let system = window.text_system().clone();
            let font = system.resolve_font(&run.font);
            let line = system.shape_line(text, size, &[run], None);
            let middle = (system.typographic_bounds(font, size, letter))
                .map_or(line.width() / 2., |ink| ink.center().x);
            let origin = point(bounds.center().x - middle, bounds.top());
            if let Err(error) = line.paint(
                origin,
                bounds.size.height,
                TextAlign::Left,
                None,
                window,
                cx,
            ) {
                tracing::debug!(%error, "couldn't paint the project's letter");
            }
        },
    )
    .size_full()
}
