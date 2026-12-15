use std::{
    collections::{HashMap, HashSet},
    f32::consts::FRAC_PI_2,
    sync::Arc,
    time::Duration,
};

use client::{Client, ConnectionStatus, HostId, HostStore, HostStoreEvent, Hosts, HostsEvent};
use gpui::{
    Action, AnyElement, App, AppContext, ClickEvent, Context, ElementId, Entity, FocusHandle,
    Focusable, FontWeight, Image, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, StyledImage,
    Subscription, Task, Transformation, WeakEntity, Window, div, img, prelude::FluentBuilder, px,
    radians,
};
use protocol::{Project, ProjectId, Thread, ThreadId, Timestamp};
use theme::{ActiveTheme, ThemeColors};
use thread_view::ThreadStatusIcon;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, Icon, IconName, IconSize, InputSize,
    Menu, MenuItem, Modal, ModalWidth, Scrollbar, Side, Text, TextInput, TextInputEvent, TextSize,
    Tooltip, TooltipExt, keys_text,
};
use workspace::{Location, Workspace, WorkspaceEvent};

use crate::{
    CONTEXT, Collapse, Confirm, Expand, SelectNext, SelectPrev,
    folder_picker::{FolderPicker, FolderPickerEvent},
    pick_local_folder,
    relative_time::relative_time,
};

const ROW_HEIGHT: gpui::Pixels = px(28.);
const PROJECT_ICON_SIZE: gpui::Pixels = px(14.);
const PROJECT_INDENT: gpui::Pixels = px(8.);
const THREAD_INDENT: gpui::Pixels = px(24.);
const ARCHIVED_THREAD_INDENT: gpui::Pixels = px(40.);
const TICK: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Row {
    Host(HostId),
    Project(HostId, ProjectId),
    Thread(HostId, ThreadId),
    /// The collapsible group of a project's archived threads.
    Archived(HostId, ProjectId),
}

impl Row {
    fn host_id(self) -> HostId {
        match self {
            Row::Host(host)
            | Row::Project(host, _)
            | Row::Thread(host, _)
            | Row::Archived(host, _) => host,
        }
    }
}

// A draft selects its project.
fn active_row(workspace: &Entity<Workspace>, cx: &App) -> Option<Row> {
    match workspace.read(cx).active_location(cx)? {
        Location::Thread(host, id) => Some(Row::Thread(host, id)),
        Location::Draft(host, id) => Some(Row::Project(host, id)),
    }
}

fn open_thread(
    host: HostId,
    thread_id: ThreadId,
    new_tab: bool,
    focus: bool,
    window: &mut Window,
    cx: &mut App,
) {
    Workspace::global(cx).update(cx, |workspace, cx| {
        workspace.open_thread(host, thread_id, new_tab, window, cx);
        if focus {
            workspace.focus_active(window, cx);
        }
    });
}

pub struct NavItem {
    label: SharedString,
    icon: IconName,
    action: Box<dyn Action>,
}

impl NavItem {
    pub fn new(label: impl Into<SharedString>, icon: IconName, action: impl Action) -> Self {
        Self {
            label: label.into(),
            icon,
            action: action.boxed_clone(),
        }
    }
}

struct Rename {
    host: HostId,
    thread_id: ThreadId,
    input: Entity<TextInput>,
    _events: Subscription,
}

struct Watched {
    client: Client,
    _subscriptions: [Subscription; 3],
}

pub struct Sidebar {
    hosts: Entity<Hosts>,
    watched: HashMap<HostId, Watched>,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    nav: Vec<NavItem>,
    collapsed_hosts: HashSet<HostId>,
    collapsed: HashSet<ProjectId>,
    archived_open: HashSet<ProjectId>,
    selected: Option<Row>,
    renaming: Option<Rename>,
    /// The project the remove dialog asks about; kept after it closes so it can animate out.
    removing: Option<(HostId, Project)>,
    remove_open: bool,
    // Likewise kept after it closes.
    adding: Option<(Entity<FolderPicker>, Subscription)>,
    add_open: bool,
    icons: HashMap<ProjectId, Arc<Image>>,
    icon_tasks: HashMap<ProjectId, Task<()>>,
    _tick: Task<()>,
    _subscriptions: [Subscription; 3],
}

impl Sidebar {
    /// Call after [`Workspace::init`].
    pub fn new(nav: Vec<NavItem>, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let hosts = Hosts::global(cx);
        let _subscriptions = [
            cx.observe(&hosts, |_, _, cx| cx.notify()),
            cx.subscribe(&hosts, |this, hosts, event, cx| match *event {
                HostsEvent::Added(host) => {
                    if let Some(client) = hosts.read(cx).get(host) {
                        this.watch(client, cx);
                    }
                }
                HostsEvent::Removed(host) => this.unwatch(host, cx),
            }),
            cx.subscribe(&workspace, |this, workspace, event, cx| match event {
                WorkspaceEvent::ActiveTabChanged => {
                    if let Some(row) = active_row(&workspace, cx) {
                        this.select(row, cx);
                    }
                }
            }),
        ];
        // Relative times go stale; re-render now and then to keep them current.
        let _tick = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let selected = active_row(&workspace, cx);
        let mut this = Self {
            hosts: hosts.clone(),
            watched: HashMap::new(),
            focus_handle: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            nav,
            collapsed_hosts: HashSet::new(),
            collapsed: HashSet::new(),
            archived_open: HashSet::new(),
            selected,
            renaming: None,
            removing: None,
            remove_open: false,
            adding: None,
            add_open: false,
            icons: HashMap::new(),
            icon_tasks: HashMap::new(),
            _tick,
            _subscriptions,
        };
        let clients: Vec<Client> = hosts.read(cx).clients().cloned().collect();
        for client in clients {
            this.watch(client, cx);
        }
        this
    }

    fn watch(&mut self, client: Client, cx: &mut Context<Self>) {
        let host = client.host_id();
        let store = client.host_store();
        let _subscriptions = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&store, move |this, _, event, cx| match event {
                HostStoreEvent::Snapshot => this.load_icons(host, cx),
                HostStoreEvent::ProjectAdded(id) | HostStoreEvent::ProjectUpdated(id) => {
                    this.load_icon(host, *id, cx)
                }
                HostStoreEvent::ProjectRemoved(id) => {
                    this.icons.remove(id);
                    this.icon_tasks.remove(id);
                }
                _ => {}
            }),
            cx.observe(&client.status(), |_, _, cx| cx.notify()),
        ];
        let loaded = store.read(cx).is_loaded();
        self.watched.insert(
            host,
            Watched {
                client,
                _subscriptions,
            },
        );
        if loaded {
            self.load_icons(host, cx);
        }
    }

    fn unwatch(&mut self, host: HostId, cx: &mut Context<Self>) {
        let Some(watched) = self.watched.remove(&host) else {
            return;
        };
        for project in watched.client.host_store().read(cx).projects() {
            self.icons.remove(&project.id);
            self.icon_tasks.remove(&project.id);
        }
        if self.selected.is_some_and(|row| row.host_id() == host) {
            self.selected = None;
        }
        cx.notify();
    }

    fn client(&self, host: HostId) -> Option<&Client> {
        self.watched.get(&host).map(|watched| &watched.client)
    }

    fn store<'a>(&self, host: HostId, cx: &'a App) -> Option<&'a HostStore> {
        let store = self.client(host)?.host_store();
        Some(store.read(cx))
    }

    fn clients(&self, cx: &App) -> Vec<Client> {
        self.hosts.read(cx).clients().cloned().collect()
    }

    fn shows_hosts(&self, cx: &App) -> bool {
        self.hosts.read(cx).len() > 1
    }

    // A snapshot comes with every (re)connect, so icons added since are picked up then.
    fn load_icons(&mut self, host: HostId, cx: &mut Context<Self>) {
        let Some(store) = self.store(host, cx) else {
            return;
        };
        let ids: Vec<ProjectId> = store.projects().iter().map(|project| project.id).collect();
        let others: HashSet<ProjectId> = (self.watched.iter())
            .filter(|(id, _)| **id != host)
            .flat_map(|(_, watched)| {
                let store = watched.client.host_store().read(cx);
                store
                    .projects()
                    .iter()
                    .map(|project| project.id)
                    .collect::<Vec<_>>()
            })
            .collect();
        let keep = |id: &ProjectId| ids.contains(id) || others.contains(id);
        self.icons.retain(|id, _| keep(id));
        self.icon_tasks.retain(|id, _| keep(id));
        for id in ids {
            self.load_icon(host, id, cx);
        }
    }

    fn load_icon(&mut self, host: HostId, project_id: ProjectId, cx: &mut Context<Self>) {
        let Some(client) = self.client(host) else {
            return;
        };
        let icon = client.project_icon(project_id, cx);
        let task = cx.spawn(async move |this, cx| {
            let icon = icon.await;
            this.update(cx, |this, cx| {
                match icon {
                    Ok(Some(icon)) => {
                        this.icons.insert(project_id, icon);
                    }
                    Ok(None) => {
                        this.icons.remove(&project_id);
                    }
                    Err(error) => {
                        tracing::debug!(%project_id, %error, "couldn't load the project icon");
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.icon_tasks.insert(project_id, task);
    }

    /// Where a new thread goes: the selected row's project (the selection follows the active
    /// tab), or else the first project.
    pub fn selected_project(&self, cx: &App) -> Option<(HostId, ProjectId)> {
        let selected = self.selected.and_then(|row| match row {
            Row::Host(_) => None,
            Row::Project(host, id) | Row::Archived(host, id) => Some((host, id)),
            Row::Thread(host, id) => {
                let thread = self.store(host, cx)?.thread(id)?;
                Some((host, thread.project_id))
            }
        });
        if let Some((host, id)) = selected
            && self
                .store(host, cx)
                .is_some_and(|store| store.project(id).is_some())
        {
            return Some((host, id));
        }
        let first = |host: HostId| {
            let project = self.store(host, cx)?.projects().first()?;
            Some((host, project.id))
        };
        self.selected
            .and_then(|row| first(row.host_id()))
            .or_else(|| (self.clients(cx).iter()).find_map(|client| first(client.host_id())))
    }

    pub fn selected_host(&self, cx: &App) -> Option<HostId> {
        self.selected
            .map(Row::host_id)
            .filter(|host| self.watched.contains_key(host))
            .or_else(|| self.clients(cx).first().map(Client::host_id))
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let shows_hosts = self.shows_hosts(cx);
        let mut rows = Vec::new();
        for client in self.clients(cx) {
            let host = client.host_id();
            if shows_hosts {
                rows.push(Row::Host(host));
                if self.collapsed_hosts.contains(&host) {
                    continue;
                }
            }
            let store = client.host_store().read(cx);
            for project in store.projects() {
                rows.push(Row::Project(host, project.id));
                if self.collapsed.contains(&project.id) {
                    continue;
                }
                let threads = store.threads(project.id);
                let thread = |thread: &&Thread| Row::Thread(host, thread.id);
                rows.extend(threads.active.iter().map(thread));
                if threads.archived.is_empty() {
                    continue;
                }
                rows.push(Row::Archived(host, project.id));
                if self.archived_open.contains(&project.id) {
                    rows.extend(threads.archived.iter().map(thread));
                }
            }
        }
        rows
    }

    fn select(&mut self, row: Row, cx: &mut Context<Self>) {
        self.selected = Some(row);
        if let Some(ix) = self.rows(cx).iter().position(|r| *r == row) {
            self.scroll.scroll_to_item(ix);
        }
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            return;
        }
        let rows = self.rows(cx);
        if rows.is_empty() {
            return;
        }
        let current = self
            .selected
            .and_then(|selected| rows.iter().position(|row| *row == selected));
        let ix = match current {
            Some(ix) => (ix as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
            None if delta > 0 => 0,
            None => rows.len() - 1,
        };
        self.select(rows[ix], cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, cx);
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::Thread(host, id)) => open_thread(host, id, false, true, window, cx),
            Some(Row::Host(host)) => self.toggle_host(host, cx),
            Some(Row::Project(_, id)) => self.toggle_project(id, cx),
            Some(Row::Archived(_, id)) => self.toggle_archived(id, cx),
            None => {}
        }
    }

    fn collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::Host(host)) => {
                if self.collapsed_hosts.insert(host) {
                    cx.notify();
                }
            }
            Some(Row::Project(host, id)) => {
                if self.collapsed.insert(id) {
                    cx.notify();
                } else if self.shows_hosts(cx) {
                    self.select(Row::Host(host), cx);
                }
            }
            Some(Row::Archived(_, id)) if self.archived_open.remove(&id) => cx.notify(),
            Some(Row::Archived(host, id)) => self.select(Row::Project(host, id), cx),
            Some(Row::Thread(host, id)) => {
                let Some(thread) = self.store(host, cx).and_then(|store| store.thread(id)) else {
                    return;
                };
                let parent = if thread.archived {
                    Row::Archived(host, thread.project_id)
                } else {
                    Row::Project(host, thread.project_id)
                };
                self.select(parent, cx);
            }
            None => {}
        }
    }

    fn expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::Host(host)) if self.collapsed_hosts.remove(&host) => cx.notify(),
            Some(Row::Project(_, id)) if self.collapsed.remove(&id) => cx.notify(),
            Some(Row::Archived(_, id)) if self.archived_open.insert(id) => cx.notify(),
            _ => {}
        }
    }

    fn toggle_host(&mut self, host: HostId, cx: &mut Context<Self>) {
        if !self.collapsed_hosts.remove(&host) {
            self.collapsed_hosts.insert(host);
        }
        cx.notify();
    }

    fn toggle_project(&mut self, id: ProjectId, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
        }
        cx.notify();
    }

    fn toggle_archived(&mut self, id: ProjectId, cx: &mut Context<Self>) {
        if !self.archived_open.remove(&id) {
            self.archived_open.insert(id);
        }
        cx.notify();
    }

    fn new_thread(
        &mut self,
        host: HostId,
        project_id: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.collapsed_hosts.remove(&host);
        self.collapsed.remove(&project_id);
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.new_thread(host, project_id, window, cx)
        });
        cx.notify();
    }

    fn start_rename(
        &mut self,
        host: HostId,
        thread_id: ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(title) = self
            .store(host, cx)
            .and_then(|store| store.thread(thread_id))
            .map(|thread| thread.title.clone())
        else {
            return;
        };
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .text(title)
                .size(InputSize::XSmall)
        });
        input.update(cx, |input, cx| input.select_all_text(cx));
        let _events = cx.subscribe_in(
            &input,
            window,
            move |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submitted | TextInputEvent::Blurred => {
                    this.finish_rename(thread_id, true, window, cx)
                }
                TextInputEvent::Cancelled => this.finish_rename(thread_id, false, window, cx),
                _ => {}
            },
        );
        window.focus(&input.focus_handle(cx), cx);
        self.selected = Some(Row::Thread(host, thread_id));
        self.renaming = Some(Rename {
            host,
            thread_id,
            input,
            _events,
        });
        cx.notify();
    }

    fn finish_rename(
        &mut self,
        thread_id: ThreadId,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .renaming
            .as_ref()
            .is_none_or(|rename| rename.thread_id != thread_id)
        {
            return;
        }
        let Some(rename) = self.renaming.take() else {
            return;
        };
        let title = rename.input.read(cx).value().trim().to_owned();
        let current = self
            .store(rename.host, cx)
            .and_then(|store| store.thread(thread_id))
            .map(|thread| thread.title.clone());
        if commit
            && !title.is_empty()
            && current.as_ref() != Some(&title)
            && let Some(client) = self.client(rename.host)
        {
            let renamed = client.rename_thread(thread_id, title, cx);
            cx.spawn(async move |_, _| {
                if let Err(err) = renamed.await {
                    tracing::warn!(%thread_id, "couldn't rename the thread: {err}");
                }
            })
            .detach();
        }
        if rename.input.focus_handle(cx).contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn rename_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.renaming
            .as_ref()
            .is_some_and(|rename| rename.input.focus_handle(cx).contains_focused(window, cx))
    }

    fn open_remove_dialog(&mut self, host: HostId, project_id: ProjectId, cx: &mut Context<Self>) {
        self.removing = self
            .store(host, cx)
            .and_then(|store| store.project(project_id))
            .map(|project| (host, project.clone()));
        self.remove_open = self.removing.is_some();
        cx.notify();
    }

    fn close_remove_dialog(&mut self, cx: &mut Context<Self>) {
        self.remove_open = false;
        cx.notify();
    }

    fn remove_project(&mut self, cx: &mut Context<Self>) {
        self.remove_open = false;
        cx.notify();
        let Some((host, project)) = self.removing.as_ref() else {
            return;
        };
        let project_id = project.id;
        let Some(client) = self.client(*host) else {
            return;
        };
        let removed = client.remove_project(project_id, cx);
        cx.spawn(async move |_, _| {
            if let Err(err) = removed.await {
                tracing::warn!(%project_id, "couldn't remove the project: {err}");
            }
        })
        .detach();
    }

    pub fn add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.selected_host(cx) {
            self.add_project_on(host, window, cx);
        }
    }

    fn add_project_on(&mut self, host: HostId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client(host).cloned() else {
            return;
        };
        if client.is_local() {
            pick_local_folder(client, cx);
            return;
        }
        let picker = cx.new(|cx| FolderPicker::new(client, window, cx));
        let events = cx.subscribe(&picker, |this, _, event, cx| match event {
            FolderPickerEvent::Added => this.close_add_dialog(cx),
        });
        // The modal focuses its panel on the first frame; take focus after that.
        let focus = picker.read(cx).input().focus_handle(cx);
        window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        self.collapsed_hosts.remove(&host);
        self.adding = Some((picker, events));
        self.add_open = true;
        cx.notify();
    }

    fn close_add_dialog(&mut self, cx: &mut Context<Self>) {
        self.add_open = false;
        cx.notify();
    }

    fn host_row(
        &self,
        client: &Client,
        selected: bool,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = client.host_id();
        let expanded = !self.collapsed_hosts.contains(&host);
        let store = client.host_store().read(cx);
        let empty = store.is_loaded() && store.projects().is_empty();
        let note = status_label(client.status().read(cx))
            .map(|(dot, label)| (Some(dot), label))
            .or_else(|| empty.then(|| (None, "No projects".to_owned())));

        let group = SharedString::from(format!("host-{host}"));

        row_base(row_id("host", host), selected, colors)
            .group(group.clone())
            .pl(PROJECT_INDENT)
            .pr(px(4.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(Row::Host(host));
                this.toggle_host(host, cx);
            }))
            .child(
                div()
                    .flex_none()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(chevron(expanded)),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Text::new(client.name())
                        .size(TextSize::XSmall)
                        .weight(FontWeight::MEDIUM)
                        .color(Color::Muted)
                        .truncate(true),
                ),
            )
            .children(note.map(|(dot, label)| {
                div()
                    .flex_none()
                    .max_w(px(140.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(dot.map(|dot| status_dot(dot, cx)))
                    .child(
                        Text::new(label)
                            .size(TextSize::XSmall)
                            .color(Color::Muted)
                            .truncate(true),
                    )
            }))
            .child(
                Button::new(row_id("add-project", host))
                    .icon(IconName::AddFolder)
                    .size(ButtonSize::XSmall)
                    .variant(ButtonVariant::Ghost)
                    .when(!selected, |this| {
                        this.invisible().group_hover(group, |style| style.visible())
                    })
                    .with_tooltip(Tooltip::new("Add project").side(Side::Bottom))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.selected = Some(Row::Host(host));
                        this.add_project_on(host, window, cx);
                    })),
            )
            .into_any_element()
    }

    fn project_row(
        &self,
        host: HostId,
        project: &Project,
        selected: bool,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let project_id = project.id;
        let expanded = !self.collapsed.contains(&project_id);
        let group = SharedString::from(format!("project-{project_id}"));
        let this = cx.entity().downgrade();

        let row = row_base(row_id("project", project_id), selected, colors)
            .group(group.clone())
            .pl(PROJECT_INDENT)
            .pr(px(4.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(Row::Project(host, project_id));
                this.toggle_project(project_id, cx);
            }))
            .child(self.project_icon(project_id, expanded, group.clone()))
            .child(
                div().flex_1().min_w_0().child(
                    Text::new(project.name.clone())
                        .size(TextSize::Small)
                        .weight(FontWeight::MEDIUM)
                        .truncate(true),
                ),
            )
            .child(
                Button::new(row_id("new-thread", project_id))
                    .icon(IconName::Plus)
                    .size(ButtonSize::XSmall)
                    .variant(ButtonVariant::Ghost)
                    .when(!selected, |this| {
                        this.invisible().group_hover(group, |style| style.visible())
                    })
                    .with_tooltip(Tooltip::new("New thread").side(Side::Bottom))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.new_thread(host, project_id, window, cx);
                    })),
            );

        ContextMenu::new(row_id("project-menu", project_id))
            .child(row)
            .menu(move |_, _| {
                let new_thread = this.clone();
                let remove = this.clone();
                Menu::new()
                    .item(MenuItem::new("New thread").icon(IconName::Plus).on_click(
                        move |window, cx| {
                            new_thread
                                .update(cx, |this, cx| {
                                    this.new_thread(host, project_id, window, cx)
                                })
                                .ok();
                        },
                    ))
                    .separator()
                    .item(
                        MenuItem::new("Remove project…")
                            .icon(IconName::Trash)
                            .destructive(true)
                            .on_click(move |_, cx| {
                                remove
                                    .update(cx, |this, cx| {
                                        this.open_remove_dialog(host, project_id, cx)
                                    })
                                    .ok();
                            }),
                    )
            })
            .into_any_element()
    }

    // The project's icon, or a folder; the chevron takes its place while the row is hovered.
    fn project_icon(
        &self,
        project_id: ProjectId,
        expanded: bool,
        group: SharedString,
    ) -> impl IntoElement {
        let icon = match self.icons.get(&project_id) {
            Some(image) => img(image.clone())
                .size(PROJECT_ICON_SIZE)
                .rounded(px(3.))
                .with_fallback(|| folder_icon().into_any_element())
                .into_any_element(),
            None => folder_icon().into_any_element(),
        };
        let layer = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
        };
        div()
            .flex_none()
            .relative()
            .size(px(16.))
            .child(
                layer()
                    .group_hover(group.clone(), |style| style.invisible())
                    .child(icon),
            )
            .child(
                layer()
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(chevron(expanded)),
            )
    }

    fn thread_row(
        &self,
        host: HostId,
        thread: &Thread,
        selected: bool,
        now: Timestamp,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thread_id = thread.id;
        let archived = thread.archived;
        let indent = if archived {
            ARCHIVED_THREAD_INDENT
        } else {
            THREAD_INDENT
        };
        let renaming = self
            .renaming
            .as_ref()
            .filter(|rename| rename.thread_id == thread_id)
            .map(|rename| rename.input.clone());
        let this = cx.entity().downgrade();

        let row = row_base(row_id("thread", thread_id), selected, colors)
            .pl(indent)
            .pr(px(8.))
            .child(ThreadStatusIcon::new(thread.status).harness(thread.harness.clone()))
            .map(|row| match renaming {
                Some(input) => row.child(div().flex_1().min_w_0().child(input)),
                None => row
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.selected = Some(Row::Thread(host, thread_id));
                        let new_tab = event.modifiers().secondary(cx);
                        open_thread(host, thread_id, new_tab, false, window, cx);
                        cx.notify();
                    }))
                    .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.is_middle_click() {
                            this.selected = Some(Row::Thread(host, thread_id));
                            open_thread(host, thread_id, true, false, window, cx);
                            cx.notify();
                        }
                    }))
                    .child(
                        div().flex_1().min_w_0().child(
                            Text::new(thread.title.clone())
                                .size(TextSize::Small)
                                .color(if selected {
                                    Color::Default
                                } else {
                                    Color::Muted
                                })
                                .truncate(true),
                        ),
                    )
                    .child(
                        Text::new(relative_time(thread.updated_at, now))
                            .size(TextSize::XSmall)
                            .color(Color::Muted),
                    ),
            });

        ContextMenu::new(row_id("thread-menu", thread_id))
            .child(row)
            .menu(move |_, _| {
                let rename = this.clone();
                Menu::new()
                    .item(
                        MenuItem::new("Open in new tab")
                            .icon(IconName::OpenNewTab)
                            .on_click(move |window, cx| {
                                open_thread(host, thread_id, true, true, window, cx)
                            }),
                    )
                    .separator()
                    .item(MenuItem::new("Rename").icon(IconName::Pen).on_click(
                        move |window, cx| {
                            rename
                                .update(cx, |this, cx| {
                                    this.start_rename(host, thread_id, window, cx)
                                })
                                .ok();
                        },
                    ))
                    .item(
                        MenuItem::new(if archived { "Unarchive" } else { "Archive" })
                            .icon(if archived {
                                IconName::Unarchive
                            } else {
                                IconName::Archive
                            })
                            .on_click(move |_, cx| archive(host, thread_id, !archived, cx)),
                    )
            })
            .into_any_element()
    }

    fn archived_row(
        &self,
        host: HostId,
        project_id: ProjectId,
        count: usize,
        selected: bool,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.archived_open.contains(&project_id);
        row_base(row_id("archived", project_id), selected, colors)
            .pl(THREAD_INDENT)
            .pr(px(8.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(Row::Archived(host, project_id));
                this.toggle_archived(project_id, cx);
            }))
            .child(chevron(open))
            .child(
                div().flex_1().min_w_0().child(
                    Text::new("Archived")
                        .size(TextSize::Small)
                        .color(Color::Muted)
                        .truncate(true),
                ),
            )
            .child(
                Text::new(count.to_string())
                    .size(TextSize::XSmall)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn list(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.rows(cx);
        let clients: HashMap<HostId, Client> = (self.clients(cx).into_iter())
            .map(|client| (client.host_id(), client))
            .collect();
        let mut projects: HashMap<ProjectId, (Project, usize)> = HashMap::new();
        for client in clients.values() {
            let store = client.host_store().read(cx);
            for project in store.projects() {
                let archived = store.threads(project.id).archived.len();
                projects.insert(project.id, (project.clone(), archived));
            }
        }
        let threads: HashMap<ThreadId, Thread> = rows
            .iter()
            .filter_map(|row| match *row {
                Row::Thread(host, id) => {
                    let thread = self.store(host, cx)?.thread(id)?;
                    Some((id, thread.clone()))
                }
                _ => None,
            })
            .collect();
        let now = Timestamp::now();

        let elements: Vec<AnyElement> = rows
            .iter()
            .filter_map(|row| {
                let selected = self.selected == Some(*row);
                Some(match *row {
                    Row::Host(host) => self.host_row(clients.get(&host)?, selected, colors, cx),
                    Row::Project(host, id) => {
                        self.project_row(host, &projects.get(&id)?.0, selected, colors, cx)
                    }
                    Row::Thread(host, id) => {
                        self.thread_row(host, threads.get(&id)?, selected, now, colors, cx)
                    }
                    Row::Archived(host, id) => {
                        let count = projects.get(&id)?.1;
                        self.archived_row(host, id, count, selected, colors, cx)
                    }
                })
            })
            .collect();

        div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                div()
                    .id("sidebar-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(6.))
                    .pb(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .children(elements),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }

    fn nav(&self, colors: &ThemeColors, cx: &App) -> impl IntoElement {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(1.))
            .px(px(6.))
            .pt(px(6.))
            .pb(px(10.))
            .children(self.nav.iter().enumerate().map(|(ix, item)| {
                let action = item.action.boxed_clone();
                row_base(
                    ElementId::NamedInteger("sidebar-nav".into(), ix as u64),
                    false,
                    colors,
                )
                .pl(PROJECT_INDENT)
                .pr(px(8.))
                .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
                .child(
                    div()
                        .flex_none()
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(item.icon)
                                .icon_size(IconSize::Small)
                                .color(Color::Muted),
                        ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Text::new(item.label.clone())
                            .size(TextSize::Small)
                            .truncate(true),
                    ),
                )
                .children(keymap::keys_for(item.action.as_ref(), cx).map(|keys| {
                    Text::new(keys_text(&keys))
                        .size(TextSize::XSmall)
                        .color(Color::Muted)
                }))
            }))
    }

    fn empty_state(&self, loaded: bool) -> AnyElement {
        let content = Text::new(if loaded {
            "No projects yet"
        } else {
            "Loading…"
        })
        .size(TextSize::Small)
        .color(Color::Muted);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.))
            .child(content)
            .into_any_element()
    }

    /// Only shown while not connected.
    fn connection_status(&self, cx: &App) -> Option<impl IntoElement> {
        if self.shows_hosts(cx) {
            return None;
        }
        let client = self.clients(cx).into_iter().next()?;
        let (dot, label) = status_label(client.status().read(cx))?;
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(10.))
                .border_t_1()
                .border_color(cx.theme().colors.border)
                .child(status_dot(dot, cx))
                .child(
                    Text::new(label)
                        .size(TextSize::Small)
                        .color(Color::Muted)
                        .truncate(true),
                ),
        )
    }

    fn add_dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (picker, _) = self.adding.as_ref()?;
        let name = picker.read(cx).client().name();
        let busy = picker.read(cx).is_busy();
        let cancel = cx.listener(|this, _, _, cx| this.close_add_dialog(cx));
        let add = {
            let picker = picker.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                picker.update(cx, |picker, cx| picker.add(cx));
            }
        };
        let this = cx.entity().downgrade();

        Some(
            Modal::new("sidebar-add-project")
                .open(self.add_open)
                .title(format!("Add project on {name}"))
                .description(format!(
                    "Pick a folder on {name}, or type its path and press enter."
                ))
                .content(picker.clone())
                .footer(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            Button::new("sidebar-add-cancel")
                                .label("Cancel")
                                .on_click(cancel),
                        )
                        .child(
                            Button::new("sidebar-add-confirm")
                                .label("Add project")
                                .variant(ButtonVariant::Accent)
                                .disabled(busy)
                                .on_click(add),
                        ),
                )
                .on_dismiss(move |_, cx| {
                    this.update(cx, |this, cx| this.close_add_dialog(cx)).ok();
                }),
        )
    }

    fn remove_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self
            .removing
            .as_ref()
            .map(|(_, project)| project.name.clone())
            .unwrap_or_default();
        let cancel = cx.listener(|this, _, _, cx| this.close_remove_dialog(cx));
        let remove = cx.listener(|this, _, _, cx| this.remove_project(cx));
        let this = cx.entity().downgrade();

        Modal::new("sidebar-remove-project")
            .open(self.remove_open)
            .width(ModalWidth::Small)
            .title(format!("Remove “{name}”?"))
            .description(
                "Its threads are deleted, along with their worktrees. The project folder \
                 itself isn't touched.",
            )
            .footer(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        Button::new("sidebar-remove-cancel")
                            .label("Cancel")
                            .on_click(cancel),
                    )
                    .child(
                        Button::new("sidebar-remove-confirm")
                            .label("Remove")
                            .variant(ButtonVariant::Destructive)
                            .on_click(remove),
                    ),
            )
            .on_dismiss(move |_, cx| {
                this.update(cx, |this, cx| this.close_remove_dialog(cx))
                    .ok();
            })
    }
}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let body = if self.shows_hosts(cx) {
            self.list(&colors, cx)
        } else {
            let client = self.clients(cx).into_iter().next();
            let store = client.as_ref().map(|client| client.host_store().read(cx));
            let loaded = store.is_some_and(HostStore::is_loaded);
            if loaded && store.is_some_and(|store| !store.projects().is_empty()) {
                self.list(&colors, cx)
            } else {
                self.empty_state(loaded)
            }
        };

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::collapse))
            .on_action(cx.listener(Self::expand))
            // Clicking the rename input focuses it first; taking focus here would end the rename.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.add_open && !this.rename_has_focus(window, cx) {
                        window.focus(&this.focus_handle, cx);
                    }
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .child(self.nav(&colors, cx))
            .child(body)
            .children(self.connection_status(cx))
            .child(self.remove_dialog(cx))
            .children(self.add_dialog(cx))
    }
}

fn status_label(status: &ConnectionStatus) -> Option<(Color, String)> {
    Some(match status {
        ConnectionStatus::Connected { .. } => return None,
        ConnectionStatus::Connecting => (Color::Warning, "Connecting…".to_owned()),
        ConnectionStatus::Reconnecting { attempt } => {
            (Color::Warning, format!("Reconnecting (attempt {attempt})…"))
        }
        ConnectionStatus::Disconnected { error } => (Color::Danger, error.to_string()),
    })
}

fn status_dot(color: Color, cx: &App) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(7.))
        .rounded_full()
        .bg(color.hsla(cx))
}

fn row_id(kind: &str, id: impl std::fmt::Display) -> ElementId {
    ElementId::Name(format!("sidebar-{kind}-{id}").into())
}

fn row_base(id: ElementId, selected: bool, colors: &ThemeColors) -> gpui::Stateful<gpui::Div> {
    let hover = colors.hover;
    div()
        .id(id)
        .h(ROW_HEIGHT)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .map(|row| {
            if selected {
                row.bg(hover)
            } else {
                row.hover(move |style| style.bg(hover.opacity(0.6)))
            }
        })
}

fn folder_icon() -> Icon {
    Icon::new(IconName::Folder)
        .icon_size(IconSize::Small)
        .color(Color::Muted)
}

fn chevron(expanded: bool) -> Icon {
    let icon = Icon::new(IconName::ChevronRight)
        .icon_size(IconSize::XSmall)
        .color(Color::Muted);
    if expanded {
        icon.transform(Transformation::rotate(radians(FRAC_PI_2)))
    } else {
        icon
    }
}

fn archive(host: HostId, thread_id: ThreadId, archived: bool, cx: &mut App) {
    let Some(client) = Hosts::client(host, cx) else {
        return;
    };
    let task = client.archive_thread(thread_id, archived, cx);
    cx.spawn(async move |_| {
        if let Err(err) = task.await {
            tracing::warn!(%thread_id, "couldn't archive the thread: {err}");
        }
    })
    .detach();
}
