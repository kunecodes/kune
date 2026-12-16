use std::{
    collections::{HashMap, HashSet},
    f32::consts::FRAC_PI_2,
    time::Duration,
};

use client::{Client, ConnectionStatus, HostStoreEvent, Hosts};
use gpui::{
    Action, AnyElement, App, AppContext, ClickEvent, ClipboardItem, Context, ElementId, Entity,
    FocusHandle, Focusable, FontWeight, ImageSource, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, Subscription, Task, Transformation, WeakEntity, Window, div, img,
    prelude::FluentBuilder, px, radians,
};
use protocol::{DeviceId, Project, ProjectId, Thread, ThreadId, ThreadStatus, Timestamp};
use settings::Settings;
use theme::{ActiveTheme, ThemeColors};
use thread_view::ThreadStatusIcon;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, HoverCardExt, Icon, IconName, IconSize,
    InputSize, Menu, MenuItem, Modal, ModalWidth, Scrollbar, Shimmer, Side, Text, TextInput,
    TextInputEvent, TextSize, Tooltip, TooltipExt, keys_text, relative_time,
};
use workspace::{Location, Workspace, WorkspaceEvent};

use crate::{
    CONTEXT, Collapse, Confirm, Expand, SelectNext, SelectPrev, project_icon::ProjectIcon,
    thread_card::thread_card,
};

const RECENT_THREADS: usize = 5;
const ROW_HEIGHT: gpui::Pixels = px(28.);
const PROJECT_ICON_SIZE: gpui::Pixels = px(14.);
const PROJECT_INDENT: gpui::Pixels = px(8.);
const THREAD_INDENT: gpui::Pixels = px(24.);
const TICK: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Row {
    // Another device's host, above its projects; this device's own projects come first, without one.
    Host(DeviceId),
    Project(ProjectId),
    Thread(ThreadId),
    More(ProjectId),
}

#[derive(Default)]
struct Rows {
    items: Vec<Row>,
    counts: HashMap<Row, usize>,
    first_hidden: Option<ThreadId>,
}

impl Rows {
    fn active_threads(
        &mut self,
        project: ProjectId,
        threads: &[&Thread],
        expanded: bool,
        active: Option<Row>,
        selected: Option<Row>,
    ) {
        let pinned = threads.partition_point(|thread| thread.pinned_at.is_some());
        let (pinned, threads) = threads.split_at(pinned);
        let (recent, older) = threads.split_at(threads.len().min(RECENT_THREADS));
        self.items
            .extend((pinned.iter().chain(recent)).map(|thread| Row::Thread(thread.id)));
        let mut more = 0;
        for thread in older {
            let row = Row::Thread(thread.id);
            let keep = Some(row) == active
                || (!expanded && Some(row) == selected)
                || matches!(
                    thread.status,
                    ThreadStatus::Running | ThreadStatus::AwaitingApproval
                );
            if !keep {
                if more == 0 && selected == Some(Row::More(project)) {
                    self.first_hidden = Some(thread.id);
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
        Location::Thread(id) => Some(Row::Thread(id)),
        Location::Draft(id) => Some(Row::Project(id)),
    }
}

fn open_thread(thread_id: ThreadId, new_tab: bool, focus: bool, window: &mut Window, cx: &mut App) {
    Workspace::global(cx).update(cx, |workspace, cx| {
        workspace.open_thread(thread_id, new_tab, window, cx);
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
    thread_id: ThreadId,
    input: Entity<TextInput>,
    _events: Subscription,
}

pub struct Sidebar {
    hosts: Entity<Hosts>,
    status: Entity<ConnectionStatus>,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    nav: Vec<NavItem>,
    collapsed: HashSet<ProjectId>,
    expanded_threads: HashSet<ProjectId>,
    selected: Option<Row>,
    renaming: Option<Rename>,
    /// The project the remove dialog asks about; kept after it closes so it can animate out.
    removing: Option<Project>,
    remove_open: bool,
    icons: HashMap<ProjectId, ProjectIcon>,
    icon_tasks: HashMap<ProjectId, Task<()>>,
    titling: HashMap<ThreadId, Task<()>>,
    _tick: Task<()>,
    host_subscriptions: HashMap<DeviceId, [Subscription; 3]>,
    _subscriptions: [Subscription; 3],
}

impl Sidebar {
    /// Call after [`Workspace::init`].
    pub fn new(nav: Vec<NavItem>, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let hosts = Hosts::global(cx);
        let status = hosts.read(cx).local().status();
        let _subscriptions = [
            cx.observe(&hosts, |this, _, cx| {
                this.sync_hosts(cx);
                cx.notify();
            }),
            cx.observe(&status, |_, _, cx| cx.notify()),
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
            hosts,
            status,
            focus_handle: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            nav,
            collapsed: HashSet::new(),
            expanded_threads: HashSet::new(),
            selected,
            renaming: None,
            removing: None,
            remove_open: false,
            icons: HashMap::new(),
            icon_tasks: HashMap::new(),
            titling: HashMap::new(),
            _tick,
            host_subscriptions: HashMap::new(),
            _subscriptions,
        };
        this.sync_hosts(cx);
        this
    }

    // Follows each host's store and connection as hosts come and go.
    fn sync_hosts(&mut self, cx: &mut Context<Self>) {
        let clients: Vec<Client> = self.hosts.read(cx).clients().cloned().collect();
        (self.host_subscriptions).retain(|id, _| clients.iter().any(|c| c.host_id() == *id));
        for client in clients {
            if self.host_subscriptions.contains_key(&client.host_id()) {
                continue;
            }
            let store = client.host_store();
            let subscriptions = [
                cx.observe(&store, |_, _, cx| cx.notify()),
                cx.subscribe(&store, {
                    let client = client.clone();
                    move |this, _, event, cx| match event {
                        HostStoreEvent::Snapshot => this.load_icons(&client, cx),
                        HostStoreEvent::ProjectAdded(id) | HostStoreEvent::ProjectUpdated(id) => {
                            this.load_icon(&client, *id, cx)
                        }
                        HostStoreEvent::ProjectRemoved(id) => {
                            this.expanded_threads.remove(id);
                            this.icons.remove(id);
                            this.icon_tasks.remove(id);
                        }
                        _ => {}
                    }
                }),
                cx.observe(&client.status(), |_, _, cx| cx.notify()),
            ];
            self.host_subscriptions
                .insert(client.host_id(), subscriptions);
            if store.read(cx).is_loaded() {
                self.load_icons(&client, cx);
            }
        }
        let hosts = self.hosts.read(cx);
        let known = |id: &ProjectId| hosts.project(*id, cx).is_some();
        self.icons.retain(|id, _| known(id));
        self.icon_tasks.retain(|id, _| known(id));
    }

    // A snapshot comes with every (re)connect, so icons added since are picked up then.
    fn load_icons(&mut self, client: &Client, cx: &mut Context<Self>) {
        let ids: Vec<ProjectId> = (client.host_store().read(cx).projects().iter())
            .map(|project| project.id)
            .collect();
        for id in ids {
            self.load_icon(client, id, cx);
        }
    }

    fn load_icon(&mut self, client: &Client, project_id: ProjectId, cx: &mut Context<Self>) {
        let icon = client.project_icon(project_id, cx);
        let task = cx.spawn(async move |this, cx| {
            let icon = icon.await;
            this.update(cx, |this, cx| {
                match icon {
                    Ok(Some(icon)) => {
                        this.icons.insert(project_id, ProjectIcon::new(icon));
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
    pub fn selected_project(&self, cx: &App) -> Option<ProjectId> {
        let hosts = self.hosts.read(cx);
        let selected = match self.selected? {
            Row::Project(id) | Row::More(id) => Some(id),
            Row::Thread(id) => hosts.thread(id, cx).map(|thread| thread.project_id),
            Row::Host(_) => None,
        };
        selected
            .filter(|id| hosts.project(*id, cx).is_some())
            .or_else(|| {
                let local = hosts.local().host_store().read(cx);
                local.projects().first().map(|project| project.id)
            })
    }

    fn thread<'a>(&self, thread_id: ThreadId, cx: &'a App) -> Option<&'a Thread> {
        self.hosts.read(cx).thread(thread_id, cx)
    }

    fn rows(&self, cx: &App) -> Rows {
        let hosts = self.hosts.read(cx);
        let active = active_row(&Workspace::global(cx), cx);
        let mut rows = Rows::default();
        for client in hosts.clients() {
            if !hosts.is_local(client) {
                rows.items.push(Row::Host(client.host_id()));
            }
            self.host_rows(client, active, &mut rows, cx);
        }
        rows
    }

    fn host_rows(&self, client: &Client, active: Option<Row>, rows: &mut Rows, cx: &App) {
        let store = client.host_store().read(cx);
        for project in store.projects() {
            rows.items.push(Row::Project(project.id));
            if self.collapsed.contains(&project.id) {
                continue;
            }
            rows.active_threads(
                project.id,
                &store.threads(project.id).active,
                self.expanded_threads.contains(&project.id),
                active,
                self.selected,
            );
        }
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
        let rows: Vec<Row> = (self.rows(cx).items.into_iter())
            .filter(|row| !matches!(row, Row::Host(_)))
            .collect();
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
            Some(Row::More(id)) => {
                let expanded = self.expanded_threads.contains(&id);
                self.set_expanded(id, !expanded, cx);
            }
            Some(Row::Host(_)) | None => {}
        }
    }

    fn collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::Project(id)) => {
                if self.collapsed.insert(id) {
                    cx.notify();
                }
            }
            Some(Row::More(id)) if self.expanded_threads.contains(&id) => {
                self.set_expanded(id, false, cx)
            }
            Some(Row::More(id)) => self.select(Row::Project(id), cx),
            Some(Row::Thread(id)) => {
                let Some(thread) = self.thread(id, cx) else {
                    return;
                };
                self.select(Row::Project(thread.project_id), cx);
            }
            Some(Row::Host(_)) | None => {}
        }
    }

    fn expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::Project(id)) if self.collapsed.remove(&id) => cx.notify(),
            Some(Row::More(id)) if !self.expanded_threads.contains(&id) => {
                self.set_expanded(id, true, cx)
            }
            _ => {}
        }
    }

    fn toggle_project(&mut self, id: ProjectId, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
        }
        cx.notify();
    }

    fn set_expanded(&mut self, id: ProjectId, expanded: bool, cx: &mut Context<Self>) {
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

    fn new_thread(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        self.collapsed.remove(&project_id);
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.new_thread(project_id, window, cx)
        });
        cx.notify();
    }

    fn start_rename(&mut self, thread_id: ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self
            .thread(thread_id, cx)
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
        self.selected = Some(Row::Thread(thread_id));
        self.renaming = Some(Rename {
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
            .thread(thread_id, cx)
            .map(|thread| thread.title.clone());
        if commit && !title.is_empty() && current.as_ref() != Some(&title) {
            let renamed = Client::for_thread(thread_id, cx).rename_thread(thread_id, title, cx);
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

    fn generate_title(&mut self, thread_id: ThreadId, cx: &mut Context<Self>) {
        if self.titling.contains_key(&thread_id) {
            return;
        }
        let generated = thread_view::generate_title(thread_id, cx);
        let task = cx.spawn(async move |this, cx| {
            generated.await;
            this.update(cx, |this, cx| {
                this.titling.remove(&thread_id);
                cx.notify();
            })
            .ok();
        });
        self.titling.insert(thread_id, task);
        cx.notify();
    }

    fn rename_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.renaming
            .as_ref()
            .is_some_and(|rename| rename.input.focus_handle(cx).contains_focused(window, cx))
    }

    fn open_remove_dialog(&mut self, project_id: ProjectId, cx: &mut Context<Self>) {
        self.removing = self.hosts.read(cx).project(project_id, cx).cloned();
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
        let Some(project) = self.removing.as_ref() else {
            return;
        };
        let project_id = project.id;
        let removed = Client::for_project(project_id, cx).remove_project(project_id, cx);
        cx.spawn(async move |_, _| {
            if let Err(err) = removed.await {
                tracing::warn!(%project_id, "couldn't remove the project: {err}");
            }
        })
        .detach();
    }

    fn project_row(
        &self,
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
                    .item(MenuItem::new("New thread").icon(IconName::Plus).on_click(
                        move |window, cx| {
                            new_thread
                                .update(cx, |this, cx| this.new_thread(project_id, window, cx))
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
        project_id: ProjectId,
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

    fn found_icon(&self, project_id: ProjectId, cx: &App) -> Option<ImageSource> {
        if !cx.settings().show_project_icons {
            return None;
        }
        self.icons.get(&project_id).map(ProjectIcon::image)
    }

    fn thread_row(
        &self,
        thread: &Thread,
        selected: bool,
        now: Timestamp,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thread_id = thread.id;
        let pinned = thread.pinned_at.is_some();
        let renaming = self
            .renaming
            .as_ref()
            .filter(|rename| rename.thread_id == thread_id)
            .map(|rename| rename.input.clone());
        let this = cx.entity().downgrade();

        let row = row_base(row_id("thread", thread_id), selected, colors)
            .when(renaming.is_none(), |row| {
                let icon = self.found_icon(thread.project_id, cx);
                row.with_hover_card(thread_card(thread_id, icon))
            })
            .pl(THREAD_INDENT)
            .pr(px(8.))
            .child(ThreadStatusIcon::new(thread.status).harness(thread.harness.clone()))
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
                        false => Text::new(relative_time(thread.updated_at.0, now.0))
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
                    .item(MenuItem::new("Rename").icon(IconName::Pen).on_click(
                        move |window, cx| {
                            rename
                                .update(cx, |this, cx| this.start_rename(thread_id, window, cx))
                                .ok();
                        },
                    ))
                    .item(
                        MenuItem::new("Generate new title")
                            .icon(IconName::MagicStick)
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
                            .on_click(move |_, cx| pin(thread_id, !pinned, cx)),
                    )
                    .item(
                        MenuItem::new("Archive")
                            .icon(IconName::Archive)
                            .on_click(move |_, cx| archive(thread_id, cx)),
                    )
            })
            .into_any_element()
    }

    fn more_link(
        &self,
        id: ProjectId,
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
        let hosts = self.hosts.read(cx);
        let threads: HashMap<ThreadId, Thread> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Thread(id) => hosts.thread(*id, cx).map(|thread| (*id, thread.clone())),
                _ => None,
            })
            .collect();
        let projects: HashMap<ProjectId, Project> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Project(id) => hosts.project(*id, cx).map(|project| (*id, project.clone())),
                _ => None,
            })
            .collect();
        let now = Timestamp::now();

        let elements: Vec<AnyElement> = rows
            .iter()
            .filter_map(|row| {
                let selected = self.selected == Some(*row);
                Some(match row {
                    Row::Host(id) => self.host_row(*id, cx),
                    Row::Project(id) => self.project_row(projects.get(id)?, selected, colors, cx),
                    Row::Thread(id) => self.thread_row(threads.get(id)?, selected, now, colors, cx),
                    Row::More(id) => self.more_link(*id, counts[row], selected, colors, cx),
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

    fn host_row(&self, host_id: DeviceId, cx: &App) -> AnyElement {
        let hosts = self.hosts.read(cx);
        let name = hosts.name(host_id).unwrap_or("Another device").to_owned();
        let connected = (hosts.get(host_id)).is_some_and(|client| {
            matches!(client.status().read(cx), ConnectionStatus::Connected { .. })
        });
        let projects =
            (hosts.get(host_id)).map_or(0, |client| client.host_store().read(cx).projects().len());
        let (dot, note) = match (connected, projects) {
            (false, _) => (Color::Muted, Some("Offline")),
            (true, 0) => (Color::Success, Some("No projects")),
            (true, _) => (Color::Success, None),
        };
        div()
            .id(row_id("host", host_id))
            .h(ROW_HEIGHT)
            .mt(px(8.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(PROJECT_INDENT)
            .pr(px(8.))
            .child(
                div()
                    .flex_none()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(IconName::Monitor)
                            .icon_size(IconSize::Small)
                            .color(Color::Muted),
                    ),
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
            .children(note.map(|note| Text::new(note).size(TextSize::XSmall).color(Color::Muted)))
            .child(
                div()
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(dot.hsla(cx)),
            )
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
        let (dot, label) = match self.status.read(cx) {
            ConnectionStatus::Connected { .. } => return None,
            ConnectionStatus::Connecting => (Color::Warning, "Connecting…".to_owned()),
            ConnectionStatus::Reconnecting { attempt } => {
                (Color::Warning, format!("Reconnecting (attempt {attempt})…"))
            }
            ConnectionStatus::Disconnected { error } => (Color::Danger, error.to_string()),
        };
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

    fn remove_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self
            .removing
            .as_ref()
            .map(|project| project.name.clone())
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
        let hosts = self.hosts.read(cx);
        let loaded = hosts.local().host_store().read(cx).is_loaded();
        let anything = hosts.remote_ids().next().is_some()
            || !hosts.local().host_store().read(cx).projects().is_empty();
        let body = if loaded && anything {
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
fn copy_session_id(thread_id: ThreadId, cx: &mut App) {
    let loaded = Client::for_thread(thread_id, cx).load_thread(thread_id, cx);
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

fn pin(thread_id: ThreadId, pinned: bool, cx: &mut App) {
    let task = Client::for_thread(thread_id, cx).pin_thread(thread_id, pinned, cx);
    cx.spawn(async move |_| {
        if let Err(err) = task.await {
            tracing::warn!(%thread_id, "couldn't pin or unpin the thread: {err}");
        }
    })
    .detach();
}

fn archive(thread_id: ThreadId, cx: &mut App) {
    let task = Client::for_thread(thread_id, cx).archive_thread(thread_id, true, cx);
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

    fn threads(project_id: ProjectId, count: usize) -> Vec<Thread> {
        (0..count)
            .map(|_| Thread {
                id: ThreadId::generate(),
                project_id,
                title: String::new(),
                harness: protocol::HarnessId::CLAUDE_CODE,
                worktree: None,
                status: ThreadStatus::Idle,
                archived: false,
                pinned_at: None,
                config: Default::default(),
                created_at: Timestamp(1),
                updated_at: Timestamp(1),
            })
            .collect()
    }

    #[test]
    fn only_long_projects_get_a_toggle() {
        let project = ProjectId::generate();
        let threads = threads(project, RECENT_THREADS + 2);
        let refs: Vec<_> = threads.iter().collect();
        let mut rows = Rows::default();
        rows.active_threads(project, &refs[..RECENT_THREADS], false, None, None);
        let mut expected: Vec<_> = refs[..RECENT_THREADS]
            .iter()
            .map(|t| Row::Thread(t.id))
            .collect();
        assert_eq!(rows.items, expected);

        let mut rows = Rows::default();
        rows.active_threads(project, &refs, false, None, Some(Row::More(project)));
        assert_eq!(rows.first_hidden, Some(refs[RECENT_THREADS].id));
        assert_eq!(rows.counts[&Row::More(project)], 2);
        expected.push(Row::More(project));
        assert_eq!(rows.items, expected);

        let mut rows = Rows::default();
        rows.active_threads(project, &refs, true, None, None);
        expected.pop();
        expected.extend(refs[RECENT_THREADS..].iter().map(|t| Row::Thread(t.id)));
        expected.push(Row::More(project));
        assert_eq!(rows.items, expected);
    }

    #[test]
    fn keeps_open_and_busy_threads_visible_and_restores_date_order() {
        let project = ProjectId::generate();
        let mut threads = threads(project, RECENT_THREADS + 4);
        let older = &mut threads[RECENT_THREADS..];
        older[1].status = ThreadStatus::Running;
        older[2].status = ThreadStatus::AwaitingApproval;
        let active = Row::Thread(older[3].id);
        let hidden = Row::Thread(older[0].id);
        let refs: Vec<_> = threads.iter().collect();
        for expanded in [false, true] {
            let mut rows = Rows::default();
            rows.active_threads(project, &refs, expanded, Some(active), None);
            let mut expected: Vec<_> = refs
                .iter()
                .map(|t| Row::Thread(t.id))
                .filter(|row| expanded || *row != hidden)
                .collect();
            expected.push(Row::More(project));
            assert_eq!(rows.items, expected);
            assert_eq!(rows.counts[&Row::More(project)], 1);
        }
    }

    #[test]
    fn pinned_threads_dont_take_recent_slots() {
        let project = ProjectId::generate();
        let mut threads = threads(project, RECENT_THREADS + 3);
        threads[0].pinned_at = Some(Timestamp(2));
        threads[1].pinned_at = Some(Timestamp(1));
        let refs: Vec<_> = threads.iter().collect();
        let mut rows = Rows::default();
        rows.active_threads(project, &refs, false, None, None);
        let mut expected: Vec<_> = refs[..RECENT_THREADS + 2]
            .iter()
            .map(|t| Row::Thread(t.id))
            .collect();
        expected.push(Row::More(project));
        assert_eq!(rows.items, expected);
        assert_eq!(rows.counts[&Row::More(project)], 1);
    }
}
