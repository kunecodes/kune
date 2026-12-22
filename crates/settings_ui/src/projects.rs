use std::{path::PathBuf, rc::Rc};

use client::{Client, ClientError, ConnectionStatus, Hosts, ProjectRef};
use gpui::{
    AnyElement, App, AppContext, AsyncApp, Context, ElementId, Entity, FontWeight, IntoElement,
    ParentElement, RenderOnce, SharedString, Styled, Subscription, Task, Window, div, px,
};
use project_icon::ProjectIcon;
use protocol::{DeviceId, ErrorCode, Project};
use settings::Settings;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, Icon, IconName, IconSize, Text, TextInput,
    TextInputEvent, TextSize,
};

use crate::{
    categories::{
        CONTROL_WIDTH, Item, ROW_MIN_HEIGHT, ResetDot, choose_file, display_path, empty_state,
        row_with_reset,
    },
    folder_browser::{FolderBrowser, OpenBrowser, last_segment, open_browser, open_browser_modal},
    project_secrets,
    providers::{MARK_GAP, MARK_SIZE},
};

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

// What `remove_project` does to the threads and files, for the sidebar's dialog.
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
    Some(record(project, cx)?.name.into())
}

pub(crate) fn record(project: ProjectRef, cx: &App) -> Option<Project> {
    let client = Client::for_host(project.host, cx)?;
    let store = client.host_store().read(cx);
    store.project(project.project).cloned()
}

pub(crate) fn offline(project: ProjectRef, cx: &App) -> bool {
    Client::for_host(project.host, cx).is_none_or(|client| !online(&client, cx))
}

pub(crate) fn element_id(what: &str, project: ProjectRef) -> ElementId {
    ElementId::Name(format!("settings-project-{what}-{project}").into())
}

// A host's name over its projects, and the button to add one there.
#[derive(IntoElement)]
struct HostHeading {
    host: DeviceId,
    label: SharedString,
}

impl RenderOnce for HostHeading {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let host = self.host;
        let id = |what: &str| ElementId::Name(format!("settings-projects-{what}-{host}").into());
        // Inside the dialog: two modals side by side would pull the focus from each other.
        let browser = window.use_keyed_state(id("browser"), cx, |_, _| OpenBrowser::None);
        let client = Client::for_host(host, cx);
        let offline = (client.as_ref()).is_none_or(|client| !online(client, cx));
        let modal = open_browser_modal(id("folders"), &browser, cx);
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
                        let folders = cx.new(|cx| FolderBrowser::new(client, window, cx));
                        open_browser(&browser, folders, cx);
                    }),
            )
            .children(modal)
    }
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
pub(crate) fn project_items(id: ProjectRef, cx: &App) -> Vec<Item> {
    let mut items = vec![
        Item::build("Name", Vec::new(), move |_| {
            NameRow { id }.into_any_element()
        })
        .section("General"),
        Item::build("Icon", Vec::new(), move |_| {
            IconRow { id }.into_any_element()
        })
        .section("General"),
    ];
    items.extend(project_secrets::items(id, cx));
    items.push(Item::build("Remove project", Vec::new(), move |_| {
        RemoveRow { id }.into_any_element()
    }));
    items
}

// Like `setting_row`, for what the project's host keeps.
fn project_setting(
    id: ProjectRef,
    label: &'static str,
    description: (&'static str, Option<SharedString>),
    modified: bool,
    reset: impl Fn(&mut App) + 'static,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let offline = offline(id, cx);
    let description = match description {
        _ if offline => ("Its device is offline".into(), Color::Muted),
        (_, Some(error)) => (error, Color::Danger),
        (description, None) => (description.into(), Color::Muted),
    };
    let reset = ResetDot {
        id: format!("{label}-{id}").into(),
        modified: modified && !offline,
        on_reset: Rc::new(reset),
    };
    row_with_reset(
        label.into(),
        description,
        Some(reset.into_any_element()),
        control,
    )
}

pub(crate) fn failure(error: ClientError) -> SharedString {
    match error {
        ClientError::Command(error) if error.code == ErrorCode::Unsupported => {
            "Update Kune on that device first".into()
        }
        ClientError::Command(error) => error.message.into(),
        error => error.to_string().into(),
    }
}

fn rename(id: ProjectRef, name: String, cx: &App) -> Task<Result<Project, ClientError>> {
    match Client::for_host(id.host, cx) {
        Some(client) => client.rename_project(id.project, name, cx),
        None => Task::ready(Err(ClientError::Disconnected)),
    }
}

// Saves on enter and when it's left, not as it's typed: requests may overtake each other.
struct NameField {
    id: ProjectRef,
    input: Entity<TextInput>,
    // What the host last had, to tell a change there from what's being typed here.
    saved: String,
    sending: Option<String>,
    error: Option<SharedString>,
    disabled: bool,
    _events: Subscription,
}

impl NameField {
    fn new(id: ProjectRef, name: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .text(name.clone())
                .max_length(100)
        });
        let _events = cx.subscribe(&input, |this, _, event: &TextInputEvent, cx| match event {
            TextInputEvent::Submitted | TextInputEvent::Blurred => this.save(cx),
            TextInputEvent::Cancelled => this.show(this.saved.clone(), cx),
            _ => {}
        });
        // Going to another page drops the input without a blur.
        cx.on_release(|this, cx| {
            if let Some(name) = this.unsaved(cx) {
                let renamed = rename(this.id, name, cx);
                cx.spawn(async move |_| {
                    if let Err(error) = renamed.await {
                        tracing::warn!("couldn't rename the project: {error}");
                    }
                })
                .detach();
            }
        })
        .detach();
        Self {
            id,
            input,
            saved: name,
            sending: None,
            error: None,
            disabled: false,
            _events,
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    fn unsaved(&self, cx: &App) -> Option<String> {
        let typed = self.typed(cx);
        (typed != self.saved && self.sending.as_ref() != Some(&typed)).then_some(typed)
    }

    fn show(&mut self, name: String, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.set_text(name, cx));
    }

    fn follow(&mut self, name: &str, offline: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saved != name {
            self.saved = name.to_owned();
            if self.sending.is_none() {
                self.show(name.to_owned(), cx);
            }
        }
        if self.disabled != offline {
            self.disabled = offline;
            self.input
                .update(cx, |input, cx| input.set_disabled(offline, window, cx));
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.unsaved(cx) else {
            return;
        };
        self.sending = Some(name.clone());
        self.error = None;
        let renamed = rename(self.id, name.clone(), cx);
        cx.spawn(async move |this, cx| {
            let result = renamed.await;
            this.update(cx, |this, cx| {
                if this.sending.as_ref() != Some(&name) {
                    return;
                }
                this.sending = None;
                match result {
                    Ok(project) => this.saved = project.name,
                    Err(error) => this.error = Some(failure(error)),
                }
                // Unless it's being typed in again. An empty one becomes the folder's name.
                if this.typed(cx) == name {
                    this.show(this.saved.clone(), cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[derive(IntoElement)]
struct NameRow {
    id: ProjectRef,
}

impl RenderOnce for NameRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let Some(project) = record(id, cx) else {
            return div().into_any_element();
        };
        let offline = offline(id, cx);
        let field = window.use_keyed_state(element_id("name", id), cx, |window, cx| {
            NameField::new(id, project.name.clone(), window, cx)
        });
        field.update(cx, |field, cx| {
            field.follow(&project.name, offline, window, cx)
        });
        let folder = last_segment(&project.root).unwrap_or(project.root.as_str());
        let NameField { input, error, .. } = field.read(cx);
        let control = div().w(CONTROL_WIDTH).child(input.clone());
        project_setting(
            id,
            "Name",
            (
                "The name shown in the sidebar and project picker",
                error.clone(),
            ),
            project.name != folder,
            {
                let field = field.clone();
                move |cx| {
                    field.update(cx, |field, cx| {
                        field.show(String::new(), cx);
                        field.save(cx);
                    })
                }
            },
            control,
            cx,
        )
    }
}

#[derive(Default)]
struct IconChange {
    saving: bool,
    error: Option<SharedString>,
}

impl IconChange {
    // Without a file, back to the one found in the folder.
    fn start(&mut self, id: ProjectRef, file: Option<PathBuf>, cx: &mut Context<Self>) {
        self.saving = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = set_icon(id, file, cx).await;
            this.update(cx, |this, cx| {
                this.saving = false;
                this.error = result.err();
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

async fn set_icon(
    id: ProjectRef,
    file: Option<PathBuf>,
    cx: &mut AsyncApp,
) -> Result<(), SharedString> {
    let png = match file {
        Some(file) => {
            let read = cx.update(|cx| project_icon::read(file, cx)).await;
            Some(read.map_err(|error| {
                tracing::warn!("couldn't read the chosen icon: {error:#}");
                SharedString::from("Couldn't read that image")
            })?)
        }
        None => None,
    };
    let saved = cx.update(|cx| match Client::for_host(id.host, cx) {
        Some(client) => client.set_project_icon(id.project, png, cx),
        None => Task::ready(Err(ClientError::Disconnected)),
    });
    saved.await.map(drop).map_err(failure)
}

#[derive(IntoElement)]
struct IconRow {
    id: ProjectRef,
}

impl RenderOnce for IconRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let Some(project) = record(id, cx) else {
            return div().into_any_element();
        };
        let change =
            window.use_keyed_state(element_id("icon", id), cx, |_, _| IconChange::default());
        let IconChange { saving, error } = change.read(cx);
        let description = match cx.settings().show_project_icons {
            true => "The image shown next to the name",
            false => "Project icons are turned off in Appearance",
        };
        let reset = change.clone();
        let control = div()
            .flex()
            .items_center()
            .gap(MARK_GAP)
            .child(ProjectIcon::new(id))
            .child(
                Button::new(element_id("icon-choose", id))
                    .label("Choose image")
                    .loading(*saving)
                    .disabled(offline(id, cx))
                    .on_click({
                        let change = change.clone();
                        move |_, _, cx| {
                            let change = change.clone();
                            choose_file(cx, move |file, cx| {
                                change.update(cx, |change, cx| change.start(id, Some(file), cx))
                            })
                        }
                    }),
            );
        project_setting(
            id,
            "Icon",
            (description, error.clone()),
            project.custom_icon,
            move |cx| reset.update(cx, |change, cx| change.start(id, None, cx)),
            control,
            cx,
        )
    }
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
        let offline = offline(id, cx);

        if state != Removal::Confirming {
            let description = if offline {
                "Its device is offline"
            } else if cx.settings().delete_threads_with_project {
                "Removes the project and its threads from Kune. The project folder is kept"
            } else {
                "Removes the project from Kune. Your threads and files are kept"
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
        let note = match cx.settings().delete_threads_with_project {
            true => "Its threads and worktrees are deleted too. This can't be undone",
            false => "You can add it back anytime",
        };
        row_with_reset(
            format!("Remove “{name}”?").into(),
            (note.into(), Color::Muted),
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
