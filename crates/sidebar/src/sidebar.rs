use std::{
    collections::{HashMap, HashSet},
    f32::consts::FRAC_PI_2,
    time::Duration,
};

use client::{Client, ConnectionStatus, HostStoreEvent, Hosts, ProjectRef, ThreadRef};
use gpui::{
    Action, AnyElement, App, AppContext, ClickEvent, ClipboardItem, Context, DismissEvent,
    ElementId, Entity, FocusHandle, Focusable, FontWeight, ImageSource, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Task, Transformation,
    WeakEntity, Window, div, img, prelude::FluentBuilder, px, radians,
};
use protocol::{DeviceId, Project, Thread, ThreadStatus, Timestamp};
use settings::Settings;
use theme::{ActiveTheme, ThemeColors};
use thread_view::ThreadStatusIcon;
use ui::{
    Align, Button, ButtonSize, ButtonVariant, Color, ContextMenu, DropdownMenu, HoverCardExt, Icon,
    IconName, IconSize, InputSize, Menu, MenuItem, Modal, ModalWidth, Scrollbar, Shimmer, Side,
    Text, TextInput, TextInputEvent, TextSize, Tooltip, TooltipExt, keys_text, relative_time,
};
use workspace::{Location, Workspace, WorkspaceEvent};

use crate::{
    CONTEXT, Collapse, Confirm, Expand, SelectNext, SelectPrev, folder_browser::FolderBrowser,
    project_icon::ProjectIcon, thread_card::thread_card,
};

const RECENT_THREADS: usize = 5;
const ROW_HEIGHT: gpui::Pixels = px(28.);
const PROJECT_ICON_SIZE: gpui::Pixels = px(14.);
const PROJECT_INDENT: gpui::Pixels = px(8.);
const THREAD_INDENT: gpui::Pixels = px(24.);
const TICK: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Row {
    // Only while there's more than one host.
    Host(DeviceId),
    Project(ProjectRef),
    Thread(ThreadRef),
    More(ProjectRef),
}

#[derive(Default)]
struct Rows {
    items: Vec<Row>,
    counts: HashMap<Row, usize>,
    first_hidden: Option<ThreadRef>,
}

impl Rows {
    fn active_threads(
        &mut self,
        project: ProjectRef,
        threads: &[&Thread],
        expanded: bool,
        active: Option<Row>,
        selected: Option<Row>,
    ) {
        let thread_ref = |thread: &Thread| ThreadRef {
            host: project.host,
            thread: thread.id,
        };
        let pinned = threads.partition_point(|thread| thread.pinned_at.is_some());
        let (pinned, threads) = threads.split_at(pinned);
        let (recent, older) = threads.split_at(threads.len().min(RECENT_THREADS));
        self.items
            .extend((pinned.iter().chain(recent)).map(|thread| Row::Thread(thread_ref(thread))));
        let mut more = 0;
        for thread in older {
            let row = Row::Thread(thread_ref(thread));
            let keep = Some(row) == active
                || (!expanded && Some(row) == selected)
                || matches!(
                    thread.status,
                    ThreadStatus::Running | ThreadStatus::AwaitingApproval
                );
            if !keep {
                if more == 0 && selected == Some(Row::More(project)) {
                    self.first_hidden = Some(thread_ref(thread));
                }
                more += 1;
            }
            if expanded || keep {
                self.items.push(row);
            }
        }
        if more > 0 {
            self.items.push(Row::More(project));
            self.counts.insert(Row::More(project), more);
        }
    }
}

// A draft selects its project.
fn active_row(workspace: &Entity<Workspace>, cx: &App) -> Option<Row> {
    match workspace.read(cx).active_location(cx)? {
        Location::Thread(thread) => Some(Row::Thread(thread)),
        Location::Draft(project) => Some(Row::Project(project)),
    }
}

fn open_thread(thread: ThreadRef, new_tab: bool, focus: bool, window: &mut Window, cx: &mut App) {
    Workspace::global(cx).update(cx, |workspace, cx| {
        workspace.open_thread(thread, new_tab, window, cx);
        if focus {
            workspace.focus_active(window, cx);
        }
    });
}

fn clients(cx: &App) -> Vec<Client> {
    Hosts::global(cx).read(cx).clients().cloned().collect()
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
    thread: ThreadRef,
    input: Entity<TextInput>,
    _events: Subscription,
}

pub struct Sidebar {
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    nav: Vec<NavItem>,
    // Hosts the user opened or closed; the rest are open while online.
    host_open: HashMap<DeviceId, bool>,
    collapsed: HashSet<ProjectRef>,
    expanded_threads: HashSet<ProjectRef>,
    selected: Option<Row>,
    renaming: Option<Rename>,
    /// The project the remove dialog asks about; kept after it closes so it can animate out.
    removing: Option<(DeviceId, Project)>,
    remove_open: bool,
    browser: Option<(DeviceId, Entity<FolderBrowser>, Subscription)>,
    icons: HashMap<ProjectRef, ProjectIcon>,
    icon_tasks: HashMap<ProjectRef, Task<()>>,
    titling: HashMap<ThreadRef, Task<()>>,
    host_subscriptions: HashMap<DeviceId, [Subscription; 3]>,
    _tick: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl Sidebar {
    /// Call after [`Workspace::init`].
    pub fn new(nav: Vec<NavItem>, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let _subscriptions = [
            cx.observe(&Hosts::global(cx), |this, _, cx| this.sync_hosts(cx)),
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
            focus_handle: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            nav,
            host_open: HashMap::new(),
            collapsed: HashSet::new(),
            expanded_threads: HashSet::new(),
            selected,
            renaming: None,
            removing: None,
            remove_open: false,
            browser: None,
            icons: HashMap::new(),
            icon_tasks: HashMap::new(),
            titling: HashMap::new(),
            host_subscriptions: HashMap::new(),
            _tick,
            _subscriptions,
        };
        this.sync_hosts(cx);
        this
    }

    fn sync_hosts(&mut self, cx: &mut Context<Self>) {
        let clients = clients(cx);
        let known = |host: &DeviceId| clients.iter().any(|client| client.host_id() == *host);
        self.host_subscriptions.retain(|host, _| known(host));
        self.host_open.retain(|host, _| known(host));
        if self.browser.as_ref().is_some_and(|(host, ..)| !known(host)) {
            self.browser = None;
        }
        self.collapsed.retain(|project| known(&project.host));
        self.expanded_threads.retain(|project| known(&project.host));
        self.icons.retain(|project, _| known(&project.host));
        self.icon_tasks.retain(|project, _| known(&project.host));
        for client in &clients {
            let host = client.host_id();
            if self.host_subscriptions.contains_key(&host) {
                continue;
            }
            let store = client.host_store();
            let subscriptions = [
                cx.observe(&store, |_, _, cx| cx.notify()),
                cx.subscribe(&store, move |this, _, event, cx| {
                    let project = |id| ProjectRef { host, project: id };
                    match event {
                        HostStoreEvent::Snapshot => this.load_icons(host, cx),
                        HostStoreEvent::ProjectAdded(id) | HostStoreEvent::ProjectUpdated(id) => {
                            this.load_icon(project(*id), cx)
                        }
                        HostStoreEvent::ProjectRemoved(id) => {
                            this.expanded_threads.remove(&project(*id));
                            this.icons.remove(&project(*id));
                            this.icon_tasks.remove(&project(*id));
                        }
                        _ => {}
                    }
                }),
                cx.observe(&client.status(), |_, _, cx| cx.notify()),
            ];
            self.host_subscriptions.insert(host, subscriptions);
            if store.read(cx).is_loaded() {
                self.load_icons(host, cx);
            }
        }
        cx.notify();
    }

    // A snapshot comes with every (re)connect, so icons added since are picked up then.
    fn load_icons(&mut self, host: DeviceId, cx: &mut Context<Self>) {
        let Some(client) = Client::for_host(host, cx) else {
            return;
        };
        let projects: Vec<ProjectRef> = (client.host_store().read(cx).projects().iter())
            .map(|project| client.project_ref(project.id))
            .collect();
        let keep = |project: &ProjectRef| project.host != host || projects.contains(project);
        self.icons.retain(|project, _| keep(project));
        self.icon_tasks.retain(|project, _| keep(project));
        for project in projects {
            self.load_icon(project, cx);
        }
    }

    fn load_icon(&mut self, project: ProjectRef, cx: &mut Context<Self>) {
        let Some(client) = Client::for_host(project.host, cx) else {
            return;
        };
        let icon = client.project_icon(project.project, cx);
        let task = cx.spawn(async move |this, cx| {
            let icon = icon.await;
            this.update(cx, |this, cx| {
                match icon {
                    Ok(Some(icon)) => {
                        this.icons.insert(project, ProjectIcon::new(icon));
                    }
                    Ok(None) => {
                        this.icons.remove(&project);
                    }
                    Err(error) => {
                        tracing::debug!(%project, %error, "couldn't load the project icon");
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.icon_tasks.insert(project, task);
    }

    fn thread(&self, thread: ThreadRef, cx: &App) -> Option<Thread> {
        let client = Client::for_host(thread.host, cx)?;
        client.host_store().read(cx).thread(thread.thread).cloned()
    }

    fn project(&self, project: ProjectRef, cx: &App) -> Option<Project> {
        let client = Client::for_host(project.host, cx)?;
        client
            .host_store()
            .read(cx)
            .project(project.project)
            .cloned()
    }

    fn project_of(&self, thread: ThreadRef, cx: &App) -> Option<ProjectRef> {
        Some(ProjectRef {
            host: thread.host,
            project: self.thread(thread, cx)?.project_id,
        })
    }

    /// Where a new thread goes: the selected row's project (the selection follows the active
    /// tab), or else the first project, this device's first.
    pub fn selected_project(&self, cx: &App) -> Option<ProjectRef> {
        let selected = match self.selected? {
            Row::Project(project) | Row::More(project) => Some(project),
            Row::Thread(thread) => self.project_of(thread, cx),
            Row::Host(_) => None,
        };
        selected
            .filter(|project| self.project(*project, cx).is_some())
            .or_else(|| {
                clients(cx).iter().find_map(|client| {
                    let first = client.host_store().read(cx).projects().first()?.id;
                    Some(client.project_ref(first))
                })
            })
    }

    fn rows(&self, cx: &App) -> Rows {
        let active = active_row(&Workspace::global(cx), cx);
        let clients = clients(cx);
        let grouped = clients.len() > 1;
        let mut rows = Rows::default();
        for client in &clients {
            let host = client.host_id();
            if grouped {
                rows.items.push(Row::Host(host));
                if self.host_collapsed(host, cx) {
                    continue;
                }
            }
            let store = client.host_store().read(cx);
            for project in store.projects() {
                let project_ref = client.project_ref(project.id);
                rows.items.push(Row::Project(project_ref));
                if self.collapsed.contains(&project_ref) {
                    continue;
                }
                rows.active_threads(
                    project_ref,
                    &store.threads(project.id).active,
                    self.expanded_threads.contains(&project_ref),
                    active,
                    self.selected,
                );
            }
        }
        rows
    }

    fn select(&mut self, row: Row, cx: &mut Context<Self>) {
        self.selected = Some(row);
        if let Some(ix) = self.rows(cx).items.iter().position(|r| *r == row) {
            self.scroll.scroll_to_item(ix);
        }
        cx.notify();
    }

    // Clicking a toggle row leaves the selection on the active tab's row; only keyboard
    // navigation selects toggle rows.
    fn reset_selection(&mut self, cx: &App) {
        self.selected = active_row(&Workspace::global(cx), cx);
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            return;
        }
        let rows = self.rows(cx).items;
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
            Some(Row::Thread(id)) => open_thread(id, false, true, window, cx),
            Some(Row::Project(id)) => self.toggle_project(id, cx),
            Some(Row::Host(id)) => self.toggle_host(id, cx),
            Some(Row::More(id)) => {
                let expanded = self.expanded_threads.contains(&id);
                self.set_expanded(id, !expanded, cx);
            }
            None => {}
        }
    }

    fn collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::Host(id)) => {
                if !self.host_collapsed(id, cx) {
                    self.set_host_open(id, false, cx);
                }
            }
            Some(Row::Project(id)) => {
                if self.collapsed.insert(id) {
                    cx.notify();
                } else if self.rows(cx).items.contains(&Row::Host(id.host)) {
                    self.select(Row::Host(id.host), cx);
                }
            }
            Some(Row::More(id)) if self.expanded_threads.contains(&id) => {
                self.set_expanded(id, false, cx)
            }
            Some(Row::More(id)) => self.select(Row::Project(id), cx),
            Some(Row::Thread(id)) => {
                let Some(project) = self.project_of(id, cx) else {
                    return;
                };
                self.select(Row::Project(project), cx);
            }
            None => {}
        }
    }

    fn expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::Host(id)) if self.host_collapsed(id, cx) => self.set_host_open(id, true, cx),
            Some(Row::Project(id)) if self.collapsed.remove(&id) => cx.notify(),
            Some(Row::More(id)) if !self.expanded_threads.contains(&id) => {
                self.set_expanded(id, true, cx)
            }
            _ => {}
        }
    }

    fn toggle_project(&mut self, id: ProjectRef, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
        }
        cx.notify();
    }

    fn toggle_host(&mut self, id: DeviceId, cx: &mut Context<Self>) {
        let collapsed = self.host_collapsed(id, cx);
        self.set_host_open(id, collapsed, cx);
    }

    fn host_collapsed(&self, host: DeviceId, cx: &App) -> bool {
        match self.host_open.get(&host) {
            Some(open) => !open,
            None => Client::for_host(host, cx).is_some_and(|client| !online(&client, cx)),
        }
    }

    fn set_host_open(&mut self, host: DeviceId, open: bool, cx: &mut Context<Self>) {
        self.host_open.insert(host, open);
        cx.notify();
    }

    // The selected project if it's on `host`, else the host's first.
    fn new_thread_on(&mut self, host: DeviceId, window: &mut Window, cx: &mut Context<Self>) {
        let project = (self.selected_project(cx))
            .filter(|project| project.host == host)
            .or_else(|| {
                let client = Client::for_host(host, cx)?;
                let first = client.host_store().read(cx).projects().first()?.id;
                Some(client.project_ref(first))
            });
        if let Some(project) = project {
            self.new_thread(project, window, cx);
        }
    }

    fn add_project_on(&mut self, host: DeviceId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = Client::for_host(host, cx) else {
            return;
        };
        if client.is_local() {
            crate::add_project(cx);
            return;
        }
        let browser = cx.new(|cx| FolderBrowser::new(client, window, cx));
        let closed = cx.subscribe(&browser, |this, _, _: &DismissEvent, cx| {
            this.browser = None;
            cx.notify();
        });
        self.host_open.insert(host, true);
        self.browser = Some((host, browser, closed));
        cx.notify();
    }

    fn set_expanded(&mut self, id: ProjectRef, expanded: bool, cx: &mut Context<Self>) {
        let link = Row::More(id);
        if expanded {
            let first = (self.selected == Some(link))
                .then(|| self.rows(cx).first_hidden)
                .flatten();
            self.expanded_threads.insert(id);
            if let Some(first) = first {
                self.select(Row::Thread(first), cx);
                return;
            }
        } else {
            self.expanded_threads.remove(&id);
            if self.selected == Some(link) {
                self.select(link, cx);
                return;
            }
        }
        cx.notify();
    }

    fn new_thread(&mut self, project: ProjectRef, window: &mut Window, cx: &mut Context<Self>) {
        self.collapsed.remove(&project);
        self.host_open.insert(project.host, true);
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.new_thread(project, window, cx)
        });
        cx.notify();
    }

    fn start_rename(&mut self, thread: ThreadRef, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.thread(thread, cx).map(|thread| thread.title) else {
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
                    this.finish_rename(thread, true, window, cx)
                }
                TextInputEvent::Cancelled => this.finish_rename(thread, false, window, cx),
                _ => {}
            },
        );
        window.focus(&input.focus_handle(cx), cx);
        self.selected = Some(Row::Thread(thread));
        self.renaming = Some(Rename {
            thread,
            input,
            _events,
        });
        cx.notify();
    }

    fn finish_rename(
        &mut self,
        thread: ThreadRef,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .renaming
            .as_ref()
            .is_none_or(|rename| rename.thread != thread)
        {
            return;
        }
        let Some(rename) = self.renaming.take() else {
            return;
        };
        let title = rename.input.read(cx).value().trim().to_owned();
        let current = self.thread(thread, cx).map(|thread| thread.title);
        if commit
            && !title.is_empty()
            && current.as_ref() != Some(&title)
            && let Some(client) = Client::for_host(thread.host, cx)
        {
            let renamed = client.rename_thread(thread.thread, title, cx);
            cx.spawn(async move |_, _| {
                if let Err(err) = renamed.await {
                    tracing::warn!(%thread, "couldn't rename the thread: {err}");
                }
            })
            .detach();
        }
        if rename.input.focus_handle(cx).contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn generate_title(&mut self, thread: ThreadRef, cx: &mut Context<Self>) {
        if self.titling.contains_key(&thread) {
            return;
        }
        let generated = thread_view::generate_title(thread, cx);
        let task = cx.spawn(async move |this, cx| {
            generated.await;
            this.update(cx, |this, cx| {
                this.titling.remove(&thread);
                cx.notify();
            })
            .ok();
        });
        self.titling.insert(thread, task);
        cx.notify();
    }

    fn rename_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.renaming
            .as_ref()
            .is_some_and(|rename| rename.input.focus_handle(cx).contains_focused(window, cx))
    }

    fn open_remove_dialog(&mut self, project: ProjectRef, cx: &mut Context<Self>) {
        self.removing = (self.project(project, cx)).map(|found| (project.host, found));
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
        let Some(client) = Client::for_host(*host, cx) else {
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

    fn project_row(
        &self,
        project_ref: ProjectRef,
        project: &Project,
        selected: bool,
        online: bool,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let project_id = project_ref;
        let expanded = !self.collapsed.contains(&project_id);
        let group = SharedString::from(format!("project-{project_id}"));
        let this = cx.entity().downgrade();

        let row = row_base(row_id("project", project_id), selected, colors)
            .group(group.clone())
            .pl(PROJECT_INDENT)
            .pr(px(4.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.reset_selection(cx);
                this.toggle_project(project_id, cx);
            }))
            .child(self.project_icon(project_id, expanded, group.clone(), cx))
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
                    .disabled(!online)
                    .with_tooltip(Tooltip::new("New thread").side(Side::Bottom))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.new_thread(project_id, window, cx);
                    })),
            );

        ContextMenu::new(row_id("project-menu", project_id))
            .child(row)
            .menu(move |_, _| {
                let new_thread = this.clone();
                let remove = this.clone();
                Menu::new()
                    .item(
                        MenuItem::new("New thread")
                            .icon(IconName::Plus)
                            .disabled(!online)
                            .on_click(move |window, cx| {
                                new_thread
                                    .update(cx, |this, cx| this.new_thread(project_id, window, cx))
                                    .ok();
                            }),
                    )
                    .separator()
                    .item(
                        MenuItem::new("Remove project…")
                            .icon(IconName::Trash)
                            .destructive(true)
                            .disabled(!online)
                            .on_click(move |_, cx| {
                                remove
                                    .update(cx, |this, cx| this.open_remove_dialog(project_id, cx))
                                    .ok();
                            }),
                    )
            })
            .into_any_element()
    }

    // The project's icon, or a folder; the chevron takes its place while the row is hovered.
    fn project_icon(
        &self,
        project_id: ProjectRef,
        expanded: bool,
        group: SharedString,
        cx: &App,
    ) -> impl IntoElement {
        let icon = match self.found_icon(project_id, cx) {
            Some(icon) => img(icon)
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

    fn found_icon(&self, project_id: ProjectRef, cx: &App) -> Option<ImageSource> {
        if !cx.settings().show_project_icons {
            return None;
        }
        self.icons.get(&project_id).map(ProjectIcon::image)
    }

    fn thread_row(
        &self,
        thread_ref: ThreadRef,
        thread: &Thread,
        selected: bool,
        online: bool,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thread_id = thread_ref;
        let pinned = thread.pinned_at.is_some();
        let status = (Client::for_host(thread_ref.host, cx)).map_or(thread.status, |client| {
            client.host_store().read(cx).status(thread)
        });
        let renaming = self
            .renaming
            .as_ref()
            .filter(|rename| rename.thread == thread_id)
            .map(|rename| rename.input.clone());
        let this = cx.entity().downgrade();

        let row = row_base(row_id("thread", thread_id), selected, colors)
            .when(renaming.is_none(), |row| {
                let project = ProjectRef {
                    host: thread_ref.host,
                    project: thread.project_id,
                };
                let icon = self.found_icon(project, cx);
                row.with_hover_card(thread_card(thread_id, icon))
            })
            .pl(THREAD_INDENT)
            .pr(px(8.))
            .child(ThreadStatusIcon::new(status).harness(thread.harness.clone()))
            .map(|row| match renaming {
                Some(input) => row.child(div().flex_1().min_w_0().child(input)),
                None => row
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.selected = Some(Row::Thread(thread_id));
                        let new_tab = event.modifiers().secondary(cx);
                        open_thread(thread_id, new_tab, false, window, cx);
                        cx.notify();
                    }))
                    .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.is_middle_click() {
                            this.selected = Some(Row::Thread(thread_id));
                            open_thread(thread_id, true, false, window, cx);
                            cx.notify();
                        }
                    }))
                    .child(div().flex_1().min_w_0().overflow_hidden().map(|title| {
                        if self.titling.contains_key(&thread_id) {
                            title.child(
                                Shimmer::new(row_id("titling", thread_id), thread.title.clone())
                                    .size(TextSize::Small),
                            )
                        } else {
                            title.child(
                                Text::new(thread.title.clone())
                                    .size(TextSize::Small)
                                    .color(if selected {
                                        Color::Default
                                    } else {
                                        Color::Muted
                                    })
                                    .truncate(true),
                            )
                        }
                    }))
                    .child(match pinned {
                        true => Icon::new(IconName::Pin)
                            .icon_size(IconSize::XSmall)
                            .color(Color::Muted)
                            .into_any_element(),
                        false => Text::new(relative_time(thread.updated_at.0, Timestamp::now().0))
                            .size(TextSize::XSmall)
                            .color(Color::Muted)
                            .into_any_element(),
                    }),
            });

        ContextMenu::new(row_id("thread-menu", thread_id))
            .child(row)
            .menu(move |_, _| {
                let rename = this.clone();
                let generate = this.clone();
                Menu::new()
                    .item(
                        MenuItem::new("Open in new tab")
                            .icon(IconName::OpenNewTab)
                            .on_click(move |window, cx| {
                                open_thread(thread_id, true, true, window, cx)
                            }),
                    )
                    .separator()
                    .item(
                        MenuItem::new("Rename")
                            .icon(IconName::Pen)
                            .disabled(!online)
                            .on_click(move |window, cx| {
                                rename
                                    .update(cx, |this, cx| this.start_rename(thread_id, window, cx))
                                    .ok();
                            }),
                    )
                    .item(
                        MenuItem::new("Generate new title")
                            .icon(IconName::MagicStick)
                            .disabled(!online)
                            .on_click(move |_, cx| {
                                generate
                                    .update(cx, |this, cx| this.generate_title(thread_id, cx))
                                    .ok();
                            }),
                    )
                    .separator()
                    .item(
                        MenuItem::new("Copy session ID")
                            .icon(IconName::Copy)
                            .on_click(move |_, cx| copy_session_id(thread_id, cx)),
                    )
                    .separator()
                    .item(
                        MenuItem::new(if pinned { "Unpin" } else { "Pin" })
                            .icon(IconName::Pin)
                            .disabled(!online)
                            .on_click(move |_, cx| pin(thread_id, !pinned, cx)),
                    )
                    .item(
                        MenuItem::new("Archive")
                            .icon(IconName::Archive)
                            .disabled(!online)
                            .on_click(move |_, cx| archive(thread_id, cx)),
                    )
            })
            .into_any_element()
    }

    fn more_link(
        &self,
        id: ProjectRef,
        count: usize,
        selected: bool,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self.expanded_threads.contains(&id);
        let text = colors.text;
        div()
            .flex_none()
            .flex()
            .pl(THREAD_INDENT + IconSize::Small.px() + px(6.))
            .child(
                div()
                    .id(row_id("more", id))
                    .py(px(4.))
                    .text_size(TextSize::Small.px())
                    .text_color(if selected { text } else { colors.muted })
                    .cursor_pointer()
                    .hover(move |style| style.text_color(text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reset_selection(cx);
                        this.set_expanded(id, !expanded, cx)
                    }))
                    .child(if expanded {
                        "Show less".to_owned()
                    } else {
                        format!("Show {count} more")
                    }),
            )
            .into_any_element()
    }

    fn list(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let Rows {
            items: rows,
            counts,
            ..
        } = self.rows(cx);
        let threads: HashMap<ThreadRef, Thread> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Thread(id) => self.thread(*id, cx).map(|thread| (*id, thread)),
                _ => None,
            })
            .collect();
        let projects: HashMap<ProjectRef, Project> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Project(id) => self.project(*id, cx).map(|project| (*id, project)),
                _ => None,
            })
            .collect();
        let offline: HashSet<DeviceId> = (clients(cx).iter())
            .filter(|client| !online(client, cx))
            .map(Client::host_id)
            .collect();

        let elements: Vec<AnyElement> = rows
            .iter()
            .filter_map(|row| {
                let selected = self.selected == Some(*row);
                let host = match row {
                    Row::Host(_) => None,
                    Row::Project(id) | Row::More(id) => Some(id.host),
                    Row::Thread(id) => Some(id.host),
                };
                let online = host.is_none_or(|host| !offline.contains(&host));
                let element = match row {
                    Row::Host(id) => self.host_row(*id, selected, colors, cx)?,
                    Row::Project(id) => {
                        self.project_row(*id, projects.get(id)?, selected, online, colors, cx)
                    }
                    Row::Thread(id) => {
                        self.thread_row(*id, threads.get(id)?, selected, online, colors, cx)
                    }
                    Row::More(id) => self.more_link(*id, counts[row], selected, colors, cx),
                };
                // An offline host's rows stay readable, muted.
                Some(match online {
                    true => element,
                    false => div().opacity(0.5).child(element).into_any_element(),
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

    // A group header for a host's projects: this device's, then the others', with each one's
    // connection as a dot and a menu for the host.
    fn host_row(
        &self,
        host: DeviceId,
        selected: bool,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let client = Client::for_host(host, cx)?;
        let expanded = !self.host_collapsed(host, cx);
        let (dot, label) = connection_label(client.status().read(cx))
            .unwrap_or((Color::Success, "Connected".to_owned()));
        let local = client.is_local();
        let name: SharedString = match local {
            true => "This device".into(),
            false => client.host().name.clone().into(),
        };
        let online = online(&client, cx);
        let has_project = !client.host_store().read(cx).projects().is_empty();
        let group = SharedString::from(format!("host-{host}"));
        let this = cx.entity().downgrade();
        let menu = move |_: &mut Window, _: &mut App| {
            host_menu(this.clone(), host, local, online, has_project)
        };

        let row = row_base(row_id("host", host), selected, colors)
            .group(group.clone())
            .pl(PROJECT_INDENT)
            .pr(px(4.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.reset_selection(cx);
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
                    Text::new(name)
                        .size(TextSize::XSmall)
                        .weight(FontWeight::MEDIUM)
                        .color(Color::Muted)
                        .truncate(true),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .when(!selected, |this| {
                        this.invisible().group_hover(group, |style| style.visible())
                    })
                    // The row would toggle under the menu's click.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        DropdownMenu::new(row_id("host-menu-button", host))
                            .align(Align::End)
                            .trigger(
                                Button::new(row_id("host-menu-trigger", host))
                                    .icon(IconName::MenuDots)
                                    .size(ButtonSize::XSmall)
                                    .variant(ButtonVariant::Ghost),
                            )
                            .menu(menu.clone()),
                    ),
            )
            .child(
                div()
                    .id(row_id("host-status", host))
                    .flex_none()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(7.)).rounded_full().bg(dot.hsla(cx)))
                    .with_tooltip(Tooltip::new(label).side(Side::Bottom)),
            );
        Some(
            ContextMenu::new(row_id("host-menu", host))
                .child(row)
                .menu(menu)
                .into_any_element(),
        )
    }

    /// Only shown while this device's own host isn't connected; other hosts show theirs on
    /// their headers.
    fn connection_status(&self, cx: &App) -> Option<impl IntoElement> {
        let (dot, label) = connection_label(Client::local(cx).status().read(cx))?;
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
                .child(
                    div()
                        .flex_none()
                        .size(px(7.))
                        .rounded_full()
                        .bg(dot.hsla(cx)),
                )
                .child(
                    Text::new(label)
                        .size(TextSize::Small)
                        .color(Color::Muted)
                        .truncate(true),
                ),
        )
    }

    fn folder_browser(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (host, browser, _) = self.browser.as_ref()?;
        let name = Client::for_host(*host, cx)?.host().name.clone();
        let this = cx.entity().downgrade();
        Some(
            Modal::new("sidebar-folder-browser")
                .width(ModalWidth::Medium)
                .title(format!("Add a project on {name}"))
                .description("Pick a folder on that device.")
                .content(browser.clone())
                .on_dismiss(move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.browser = None;
                        cx.notify();
                    })
                    .ok();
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for icon in self.icons.values_mut() {
            icon.prepare(PROJECT_ICON_SIZE, window, cx);
        }
        let colors = cx.theme().colors.clone();
        let local = Client::local(cx);
        let store = local.host_store().read(cx);
        let loaded = store.is_loaded();
        let grouped = Hosts::global(cx).read(cx).clients().count() > 1;
        let body = if grouped || (loaded && !store.projects().is_empty()) {
            self.list(&colors, cx)
        } else {
            self.empty_state(loaded)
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
                    if !this.rename_has_focus(window, cx) {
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
            .children(self.folder_browser(cx))
    }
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

// None while connected.
fn connection_label(status: &ConnectionStatus) -> Option<(Color, String)> {
    Some(match status {
        ConnectionStatus::Connected { .. } => return None,
        ConnectionStatus::Connecting => (Color::Warning, "Connecting…".to_owned()),
        ConnectionStatus::Reconnecting { attempt, .. } => {
            (Color::Warning, format!("Reconnecting (attempt {attempt})…"))
        }
        ConnectionStatus::Disconnected { error } => (Color::Danger, error.to_string()),
    })
}

// Another device's host can go offline; this device's own is always there to reconnect to.
fn online(client: &Client, cx: &App) -> bool {
    client.is_local() || matches!(client.status().read(cx), ConnectionStatus::Connected { .. })
}

fn host_menu(
    this: WeakEntity<Sidebar>,
    host: DeviceId,
    local: bool,
    online: bool,
    has_project: bool,
) -> Menu {
    let new_thread = this.clone();
    let add_project = this;
    let menu = Menu::new()
        .item(
            MenuItem::new("New thread")
                .icon(IconName::Plus)
                .disabled(!online || !has_project)
                .on_click(move |window, cx| {
                    new_thread
                        .update(cx, |this, cx| this.new_thread_on(host, window, cx))
                        .ok();
                }),
        )
        .item(
            MenuItem::new("Add project…")
                .icon(IconName::AddFolder)
                .disabled(!online)
                .on_click(move |window, cx| {
                    add_project
                        .update(cx, |this, cx| this.add_project_on(host, window, cx))
                        .ok();
                }),
        )
        .separator()
        .item(
            MenuItem::new("Device settings")
                .icon(IconName::Devices)
                .on_click(|window, cx| {
                    window.dispatch_action(Box::new(settings_ui::ShowDeviceSettings), cx)
                }),
        );
    if local {
        return menu;
    }
    menu.item(
        MenuItem::new("Disconnect")
            .icon(IconName::Logout)
            .destructive(true)
            .on_click(move |_, cx| {
                if let Some(devices) = devices::Devices::try_global(cx) {
                    devices.update(cx, |devices, cx| devices.forget(host, cx));
                }
            }),
    )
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

// The harness's own ID for the latest session, what its CLI takes to resume it.
fn copy_session_id(thread_id: ThreadRef, cx: &mut App) {
    let Some(client) = Client::for_host(thread_id.host, cx) else {
        return;
    };
    let loaded = client.load_thread(thread_id.thread, cx);
    cx.spawn(async move |cx| {
        let store = match loaded.await {
            Ok(store) => store,
            Err(err) => {
                tracing::warn!(%thread_id, "couldn't load the thread's sessions: {err}");
                return;
            }
        };
        cx.update(|cx| {
            let session_id = (store.read(cx).sessions().iter().rev())
                .find_map(|session| session.harness_session_id.clone());
            match session_id {
                Some(id) => cx.write_to_clipboard(ClipboardItem::new_string(id)),
                None => tracing::info!(%thread_id, "the thread has no session yet"),
            }
        });
    })
    .detach();
}

fn pin(thread_id: ThreadRef, pinned: bool, cx: &mut App) {
    let Some(client) = Client::for_host(thread_id.host, cx) else {
        return;
    };
    let task = client.pin_thread(thread_id.thread, pinned, cx);
    cx.spawn(async move |_| {
        if let Err(err) = task.await {
            tracing::warn!(%thread_id, "couldn't pin or unpin the thread: {err}");
        }
    })
    .detach();
}

fn archive(thread_id: ThreadRef, cx: &mut App) {
    let Some(client) = Client::for_host(thread_id.host, cx) else {
        return;
    };
    let task = client.archive_thread(thread_id.thread, true, cx);
    cx.spawn(async move |_| {
        if let Err(err) = task.await {
            tracing::warn!(%thread_id, "couldn't archive the thread: {err}");
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    use protocol::{ProjectId, ThreadId};

    fn project() -> ProjectRef {
        ProjectRef {
            host: DeviceId::generate(),
            project: ProjectId::generate(),
        }
    }

    fn row(project: ProjectRef, thread: &Thread) -> Row {
        Row::Thread(ThreadRef {
            host: project.host,
            thread: thread.id,
        })
    }

    fn threads(project: ProjectRef, count: usize) -> Vec<Thread> {
        (0..count)
            .map(|_| Thread {
                id: ThreadId::generate(),
                project_id: project.project,
                title: String::new(),
                harness: protocol::HarnessId::CLAUDE_CODE,
                worktree: None,
                status: ThreadStatus::Idle,
                archived: false,
                pinned_at: None,
                parent: None,
                config: Default::default(),
                created_at: Timestamp(1),
                updated_at: Timestamp(1),
            })
            .collect()
    }

    #[test]
    fn only_long_projects_get_a_toggle() {
        let project = project();
        let threads = threads(project, RECENT_THREADS + 2);
        let refs: Vec<_> = threads.iter().collect();
        let mut rows = Rows::default();
        rows.active_threads(project, &refs[..RECENT_THREADS], false, None, None);
        let mut expected: Vec<_> = refs[..RECENT_THREADS]
            .iter()
            .map(|t| row(project, t))
            .collect();
        assert_eq!(rows.items, expected);

        let mut rows = Rows::default();
        rows.active_threads(project, &refs, false, None, Some(Row::More(project)));
        assert_eq!(
            rows.first_hidden,
            Some(ThreadRef {
                host: project.host,
                thread: refs[RECENT_THREADS].id
            })
        );
        assert_eq!(rows.counts[&Row::More(project)], 2);
        expected.push(Row::More(project));
        assert_eq!(rows.items, expected);

        let mut rows = Rows::default();
        rows.active_threads(project, &refs, true, None, None);
        expected.pop();
        expected.extend(refs[RECENT_THREADS..].iter().map(|t| row(project, t)));
        expected.push(Row::More(project));
        assert_eq!(rows.items, expected);
    }

    #[test]
    fn keeps_open_and_busy_threads_visible_and_restores_date_order() {
        let project = project();
        let mut threads = threads(project, RECENT_THREADS + 4);
        let older = &mut threads[RECENT_THREADS..];
        older[1].status = ThreadStatus::Running;
        older[2].status = ThreadStatus::AwaitingApproval;
        let active = row(project, &older[3]);
        let hidden = row(project, &older[0]);
        let refs: Vec<_> = threads.iter().collect();
        for expanded in [false, true] {
            let mut rows = Rows::default();
            rows.active_threads(project, &refs, expanded, Some(active), None);
            let mut expected: Vec<_> = refs
                .iter()
                .map(|t| row(project, t))
                .filter(|row| expanded || *row != hidden)
                .collect();
            expected.push(Row::More(project));
            assert_eq!(rows.items, expected);
            assert_eq!(rows.counts[&Row::More(project)], 1);
        }
    }

    #[test]
    fn pinned_threads_dont_take_recent_slots() {
        let project = project();
        let mut threads = threads(project, RECENT_THREADS + 3);
        threads[0].pinned_at = Some(Timestamp(2));
        threads[1].pinned_at = Some(Timestamp(1));
        let refs: Vec<_> = threads.iter().collect();
        let mut rows = Rows::default();
        rows.active_threads(project, &refs, false, None, None);
        let mut expected: Vec<_> = refs[..RECENT_THREADS + 2]
            .iter()
            .map(|t| row(project, t))
            .collect();
        expected.push(Row::More(project));
        assert_eq!(rows.items, expected);
        assert_eq!(rows.counts[&Row::More(project)], 1);
    }
}
