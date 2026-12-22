use client::{Client, ConnectionStatus, Hosts, ProjectRef};
use gpui::{
    AnyElement, App, AppContext, Context, DismissEvent, ElementId, Entity, FontWeight, IntoElement,
    ParentElement, PathPromptOptions, RenderOnce, SharedString, Styled, Subscription, Task, Window,
    div, px,
};
use project_icon::ProjectIcon;
use protocol::DeviceId;
use settings::Settings;
use ui::{Button, ButtonSize, ButtonVariant, Color, Icon, IconName, IconSize, Text, TextSize};

use crate::{
    categories::{Item, ROW_MIN_HEIGHT, display_path, empty_state, row_with_reset},
    folder_browser::{FolderBrowser, folder_browser_modal},
    providers::{MARK_GAP, MARK_SIZE},
};

// Picks a folder on this device with the system's dialog. `FolderBrowser` does it for others.
pub fn add_project(cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Add project".into()),
    });
    cx.spawn(async move |cx| {
        let path = match paths.await {
            Ok(Ok(Some(paths))) => paths.into_iter().next(),
            Ok(Err(err)) => {
                tracing::error!("folder picker failed: {err:#}");
                None
            }
            _ => None,
        };
        let Some(path) = path else {
            return;
        };
        let created =
            cx.update(|cx| Client::local(cx).create_project(path.as_path().into(), None, cx));
        if let Err(err) = created.await {
            tracing::warn!(path = %path.display(), "couldn't add project: {err}");
        }
    })
    .detach();
}

// Removes the project from its host, with its threads or without, as the setting says.
pub fn remove_project(project: ProjectRef, cx: &App) -> Task<()> {
    let Some(client) = Client::for_host(project.host, cx) else {
        return Task::ready(());
    };
    let removed = match cx.settings().delete_threads_with_project {
        true => client.remove_project(project.project, cx),
        false => client.hide_project(project.project, cx),
    };
    cx.spawn(async move |_| {
        if let Err(err) = removed.await {
            tracing::warn!(%project, "couldn't remove the project: {err}");
        }
    })
}

// What `remove_project` does to the threads and files, to show before it's confirmed.
pub fn removal_note(cx: &App) -> &'static str {
    match cx.settings().delete_threads_with_project {
        true => {
            "This deletes its threads and worktrees. The project folder, branches and worktrees \
             with uncommitted changes are kept."
        }
        false => "Its threads come back if you add it again. No files are deleted.",
    }
}

// The list. Each project's settings are on its own page, `project_items`.
pub(crate) fn items(cx: &App) -> Vec<Item> {
    // As the sidebar orders them.
    let order: Vec<ProjectRef> = (cx.settings().sidebar_projects.iter())
        .filter_map(|text| text.parse().ok())
        .collect();
    let hosts = Hosts::global(cx).read(cx);
    let mut items = Vec::new();
    for client in hosts.clients() {
        let name = &client.host().name;
        let section: SharedString = match online(client, cx) {
            true => name.clone().into(),
            false => format!("{name} · Offline").into(),
        };
        let host = client.host_id();
        let words = ["new", "create", "folder", "open"]
            .into_iter()
            .map(SharedString::from)
            .collect();
        let mut heading = Item::build("Add project", words, {
            let label = section.clone();
            move |_| {
                HostHeading {
                    host,
                    label: label.clone(),
                }
                .into_any_element()
            }
        });
        heading.standalone = true;
        items.push(heading);

        let store = client.host_store().read(cx);
        if store.projects().is_empty() {
            let empty = Item::new("No projects", &[], |cx| {
                empty_state(
                    IconName::Folder,
                    "No projects",
                    "Add a folder to work in it with agents",
                    cx,
                )
            });
            items.push(empty.in_section(Some(section.clone())));
        }
        let mut projects: Vec<_> = (store.projects().iter())
            .map(|project| (client.project_ref(project.id), project))
            .collect();
        projects.sort_by_key(|(id, _)| {
            let ix = order.iter().position(|ordered| ordered == id);
            ix.unwrap_or(usize::MAX)
        });
        items.extend(projects.into_iter().map(|(id, project)| {
            let words = ["project", "remove", "delete", "folder"]
                .into_iter()
                .map(SharedString::from)
                .chain([project.root.to_string().into()])
                .collect();
            Item::build(project.name.clone(), words, move |cx| project_row(id, cx))
                .in_section(Some(section.clone()))
                .on_open(element_id("row", id), move |window, cx| {
                    crate::show_project(id, cx);
                    // The dialog takes the request when it renders.
                    window.refresh();
                })
        }));
    }
    items
}

// This device's own host is always there to reconnect to.
fn online(client: &Client, cx: &App) -> bool {
    client.is_local() || matches!(client.status().read(cx), ConnectionStatus::Connected { .. })
}

fn path(project: ProjectRef, cx: &App) -> Option<SharedString> {
    let client = Client::for_host(project.host, cx)?;
    let store = client.host_store().read(cx);
    let root = &store.project(project.project)?.root;
    Some(match client.is_local() {
        true => display_path(root.as_path()),
        false => root.to_string().into(),
    })
}

pub(crate) fn name(project: ProjectRef, cx: &App) -> Option<SharedString> {
    let client = Client::for_host(project.host, cx)?;
    let store = client.host_store().read(cx);
    Some(store.project(project.project)?.name.clone().into())
}

fn element_id(what: &str, project: ProjectRef) -> ElementId {
    ElementId::Name(format!("settings-project-{what}-{project}").into())
}

// A host's name over its projects, and the button to add one there.
#[derive(IntoElement)]
struct HostHeading {
    host: DeviceId,
    label: SharedString,
}

type Browser = Option<(Entity<FolderBrowser>, Subscription)>;

impl RenderOnce for HostHeading {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let host = self.host;
        let id = |what: &str| ElementId::Name(format!("settings-projects-{what}-{host}").into());
        // Inside the dialog: two modals side by side would pull the focus from each other.
        let browser = window.use_keyed_state(id("browser"), cx, |_, _| Browser::None);
        let client = Client::for_host(host, cx);
        let offline = (client.as_ref()).is_none_or(|client| !online(client, cx));
        let modal = browser.read(cx).as_ref().map(|(folders, _)| {
            let browser = browser.clone();
            folder_browser_modal(
                id("folders"),
                folders.clone(),
                move |_, cx| close(&browser, cx),
                cx,
            )
        });
        div()
            .h(px(24.))
            .px(px(2.))
            .flex()
            .items_center()
            .justify_between()
            .child(
                Text::new(self.label)
                    .size(TextSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .child(
                Button::new(id("add"))
                    .label("Add project")
                    .icon(IconName::AddFolder)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .disabled(offline)
                    .on_click(move |_, window, cx| {
                        let Some(client) = client.clone() else {
                            return;
                        };
                        if client.is_local() {
                            return add_project(cx);
                        }
                        let folders = cx.new(|cx| FolderBrowser::new(client, window, cx));
                        browser.update(cx, |browser, cx| {
                            let closed =
                                cx.subscribe(&folders, |browser, _, _: &DismissEvent, cx| {
                                    *browser = None;
                                    cx.notify();
                                });
                            *browser = Some((folders, closed));
                            cx.notify();
                        });
                    }),
            )
            .children(modal)
    }
}

fn close(browser: &Entity<Browser>, cx: &mut App) {
    browser.update(cx, |browser, cx| {
        *browser = None;
        cx.notify();
    });
}

fn project_row(id: ProjectRef, cx: &App) -> AnyElement {
    let (Some(name), Some(path)) = (name(id, cx), path(id, cx)) else {
        return div().into_any_element();
    };
    div()
        .min_h(ROW_MIN_HEIGHT)
        .py(px(10.))
        .flex()
        .items_center()
        .gap(MARK_GAP)
        .child(
            div()
                .flex_none()
                .size(MARK_SIZE)
                .flex()
                .items_center()
                .justify_center()
                .child(ProjectIcon::new(id)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(Text::new(name).weight(FontWeight::MEDIUM).truncate(true))
                .child(
                    Text::new(path)
                        .size(TextSize::Small)
                        .color(Color::Muted)
                        .truncate(true),
                ),
        )
        .child(
            Icon::new(IconName::ChevronRight)
                .icon_size(IconSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}

// A project's own page.
pub(crate) fn project_items(id: ProjectRef) -> Vec<Item> {
    vec![
        Item::build("Folder", Vec::new(), move |cx| {
            row_with_reset(
                "Folder".into(),
                (path(id, cx).unwrap_or_default(), Color::Muted),
                None,
                div(),
            )
        })
        .section("General"),
        Item::build("Remove project", Vec::new(), move |_| {
            RemoveRow { id }.into_any_element()
        }),
    ]
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Removal {
    #[default]
    Idle,
    Confirming,
    // Stopping a project's agents can take a while.
    Running,
}

impl Removal {
    fn set(&mut self, to: Self, cx: &mut Context<Self>) {
        *self = to;
        cx.notify();
    }

    fn start(&mut self, project: ProjectRef, cx: &mut Context<Self>) {
        self.set(Removal::Running, cx);
        let removed = remove_project(project, cx);
        cx.spawn(async move |this, cx| {
            removed.await;
            this.update(cx, |this, cx| this.set(Removal::Idle, cx)).ok();
        })
        .detach();
    }
}

#[derive(IntoElement)]
struct RemoveRow {
    id: ProjectRef,
}

impl RenderOnce for RemoveRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let removal =
            window.use_keyed_state(element_id("removal", id), cx, |_, _| Removal::default());
        let state = *removal.read(cx);
        let offline = Client::for_host(id.host, cx).is_none_or(|client| !online(&client, cx));

        if state != Removal::Confirming {
            let description = match offline {
                true => "Its device is offline",
                false => removal_note(cx),
            };
            return row_with_reset(
                "Remove project".into(),
                (description.into(), Color::Muted),
                None,
                Button::new(element_id("remove", id))
                    .label("Remove")
                    .variant(ButtonVariant::Destructive)
                    .disabled(offline)
                    .loading(state == Removal::Running)
                    .on_click(move |_, _, cx| {
                        removal.update(cx, |removal, cx| removal.set(Removal::Confirming, cx))
                    }),
            );
        }
        let cancel = removal.clone();
        let name = name(id, cx).unwrap_or_default();
        row_with_reset(
            format!("Remove “{name}”?").into(),
            (removal_note(cx).into(), Color::Warning),
            None,
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new(element_id("remove-cancel", id))
                        .label("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, _, cx| {
                            cancel.update(cx, |removal, cx| removal.set(Removal::Idle, cx))
                        }),
                )
                .child(
                    Button::new(element_id("remove-confirm", id))
                        .label("Remove")
                        .variant(ButtonVariant::Destructive)
                        .disabled(offline)
                        .on_click(move |_, _, cx| {
                            removal.update(cx, |removal, cx| removal.start(id, cx))
                        }),
                ),
        )
    }
}
