mod cleanup;
mod menus;
#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    time::Duration,
};

use client::{Client, ClientError, ConnectionStatus, HostStoreEvent, Hosts, ProjectRef, ThreadRef};
use gpui::{
    Action, AnyElement, App, AppContext, ClickEvent, Context, DismissEvent, Div, DragMoveEvent,
    ElementId, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, div, point,
    prelude::FluentBuilder, px,
};
use project_icon::ProjectIcons;
use protocol::{DeviceId, Hidden, Project, Thread, ThreadStatus, Timestamp};
use settings::{Settings, SidebarGroupBy, SidebarSection, SyncedSettings};
use settings_ui::{FolderBrowser, folder_browser_modal};
use theme::{ActiveTheme, ThemeColors};
use thread_view::{DraftId, DraftKey, Drafts, Titling};
use ui::{
    Align, Button, ButtonSize, ButtonVariant, Color, ContextMenu, DropdownMenu, Glide,
    HoverCardExt, Icon, IconName, IconSize, InputSize, Menu, Modal, ModalWidth, Scrollbar, Side,
    Text, TextInput, TextInputEvent, TextSize, Tooltip, TooltipExt, Wipe, inert, keys_text,
    relative_time,
};
use workspace::{Location, Workspace, WorkspaceEvent};

use crate::{
    CONTEXT, Collapse, Confirm, Expand, SelectNext, SelectPrev,
    list::{Entry, Key, ListState, MOTION, Slot, progress},
    model::{
        Fold, Group, HostInfo, Item, Model, Place, Row, Rows, Section, SectionId, Signal, Target,
        ThreadInfo, Toggled, View,
    },
    row::{
        self, DragPreview, GroupView, HostView, ProjectView, RowView, ThreadView, chevron, icon_box,
    },
    thread_card::thread_card,
};

const TICK: Duration = Duration::from_secs(30);
const LIST_PAD: Pixels = px(6.);
// Less than this and it was a click by an unsteady hand.
const DRAG_MIN: Pixels = px(5.);
// How near the list's edge a dragged row scrolls it.
const SCROLL_EDGE: Pixels = px(28.);
const PREVIEW_ROWS: usize = 8;
const ROW_GROUP: &str = "sidebar-row";

// A subagent is its thread's. A blank draft has no row.
fn active_row(workspace: &Entity<Workspace>, cx: &App) -> Option<Row> {
    let workspace = workspace.read(cx);
    match workspace.active_location(cx)? {
        Location::Thread(thread) | Location::Subagent(thread, _) => Some(Row::Thread(thread)),
        Location::Draft(..) => workspace.active_draft(cx).map(Row::Draft),
        Location::NoProject(..) => None,
    }
}

fn active_project(workspace: &Entity<Workspace>, cx: &App) -> Option<ProjectRef> {
    match workspace.read(cx).active_location(cx)? {
        Location::Draft(project, _) => Some(project),
        Location::NoProject(..) => None,
        Location::Thread(thread) | Location::Subagent(thread, _) => {
            let client = Client::for_host(thread.host, cx)?;
            let project = client
                .host_store()
                .read(cx)
                .thread(thread.thread)?
                .project_id;
            Some(client.project_ref(project))
        }
    }
}

fn clients(cx: &App) -> Vec<Client> {
    Hosts::global(cx).read(cx).clients().cloned().collect()
}

// Another device's host can go offline; this device's own is always there to reconnect to.
fn online(client: &Client, cx: &App) -> bool {
    client.is_local() || matches!(client.status().read(cx), ConnectionStatus::Connected { .. })
}

fn host_of(row: Row) -> Option<DeviceId> {
    match row {
        Row::Host(host) => Some(host),
        Row::Project(id) | Row::More(Place::Project(id)) => Some(id.host),
        Row::Thread(id) => Some(id.host),
        Row::Group(_) | Row::Draft(_) | Row::More(_) => None,
    }
}

fn refs<T: std::str::FromStr>(texts: &[String]) -> Vec<T> {
    texts.iter().filter_map(|text| text.parse().ok()).collect()
}

fn texts<T: ToString>(refs: &[T]) -> Vec<String> {
    refs.iter().map(T::to_string).collect()
}

fn warn_on_error<T: 'static>(
    thread: ThreadRef,
    what: &'static str,
    task: Task<Result<T, ClientError>>,
    cx: &App,
) {
    cx.spawn(async move |_| {
        if let Err(err) = task.await {
            tracing::warn!(%thread, "couldn't {what} the thread: {err}");
        }
    })
    .detach();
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    Thread(ThreadRef),
    Section(SectionId),
}

struct Rename {
    what: Named,
    input: Entity<TextInput>,
    _events: Subscription,
}

// A section that has no name yet; it's saved once it does.
struct NewSection {
    id: SectionId,
    thread: Option<ThreadRef>,
}

struct Dragged(Row);

#[derive(Clone, Copy)]
enum DropTarget {
    Thread(ThreadRef, Target),
    Project(ProjectRef, usize),
}

impl DropTarget {
    fn apply(self, model: &mut Model) {
        match self {
            DropTarget::Thread(id, target) => model.move_thread(id, target),
            DropTarget::Project(id, ix) => model.move_project(id, ix),
        }
    }
}

struct Drag {
    row: Row,
    // From the top of what's dragged to where it was grabbed.
    grab: Pixels,
    height: f32,
    from: Pixels,
    mouse: Pixels,
    moved: bool,
    // `None` until it moves.
    target: Option<DropTarget>,
}

// A dropped row going from where it was let go to its place.
struct Settle {
    row: Row,
    from: f32,
    since: Duration,
}

pub struct Sidebar {
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    nav: Vec<NavItem>,
    list: ListState<RowView>,
    drafts: Entity<Drafts>,
    // What the list was last drawn by: another grouping is another list, with nothing to animate.
    group_by: SidebarGroupBy,
    open: HashMap<Row, bool>,
    folds: HashMap<ThreadRef, Toggled>,
    expanded: HashSet<Place>,
    selected: Option<Row>,
    reveal: Option<Row>,
    hovered: Option<Key>,
    lingering: Option<ThreadRef>,
    // What each thread last showed, and since when if it changed on screen.
    signals: HashMap<ThreadRef, (Option<Signal>, Option<Duration>)>,
    // Asked of the host and not back yet.
    pending_pins: HashMap<ThreadRef, bool>,
    drag: Option<Drag>,
    settle: Option<Settle>,
    renaming: Option<Rename>,
    new_section: Option<NewSection>,
    /// The project the remove dialog asks about; kept after it closes so it can animate out.
    removing: Option<(DeviceId, Project)>,
    remove_open: bool,
    browser: Option<(DeviceId, Entity<FolderBrowser>, Subscription)>,
    // The setting as the last tick saw it.
    cleanup_after: Option<Duration>,
    host_subscriptions: HashMap<DeviceId, [Subscription; 3]>,
    _tick: Task<()>,
    _subscriptions: [Subscription; 6],
}

impl Sidebar {
    /// Call after [`Workspace::init`].
    pub fn new(nav: Vec<NavItem>, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let icons = ProjectIcons::global(cx);
        let drafts = Drafts::global(cx);
        let _subscriptions = [
            cx.observe(&drafts, |this, _, cx| this.on_drafts_changed(cx)),
            cx.observe(&Hosts::global(cx), |this, _, cx| this.sync_hosts(cx)),
            cx.observe(&icons, |_, _, cx| cx.notify()),
            cx.observe_global::<SyncedSettings>(|_, cx| cx.notify()),
            cx.observe_global::<Titling>(|_, cx| cx.notify()),
            cx.subscribe(&workspace, |this, workspace, event, cx| match event {
                WorkspaceEvent::ActiveTabChanged => {
                    let active = active_row(&workspace, cx);
                    this.linger(active, cx);
                    this.selected = active;
                    this.reveal = active;
                    cx.notify();
                }
                WorkspaceEvent::OpenFile(_) | WorkspaceEvent::OpenPage(_) => {}
            }),
        ];
        // Relative times go stale, and threads hidden for a while come back.
        let _tick = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let ticked = this.update(cx, |this, cx| {
                    this.clean_up(Timestamp::now(), cx);
                    cx.notify();
                });
                if ticked.is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            focus_handle: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            nav,
            list: ListState::default(),
            drafts,
            group_by: cx.settings().sidebar_group_by,
            open: HashMap::new(),
            folds: HashMap::new(),
            expanded: HashSet::new(),
            selected: active_row(&workspace, cx),
            reveal: None,
            hovered: None,
            lingering: None,
            signals: HashMap::new(),
            pending_pins: HashMap::new(),
            drag: None,
            settle: None,
            renaming: None,
            new_section: None,
            removing: None,
            remove_open: false,
            browser: None,
            cleanup_after: None,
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
        if self.browser.as_ref().is_some_and(|(host, ..)| !known(host)) {
            self.browser = None;
        }
        self.open
            .retain(|row, _| host_of(*row).is_none_or(|host| known(&host)));
        self.expanded
            .retain(|place| host_of(Row::More(*place)).is_none_or(|host| known(&host)));
        self.pending_pins.retain(|thread, _| known(&thread.host));
        self.folds.retain(|thread, _| known(&thread.host));
        for client in &clients {
            let host = client.host_id();
            if self.host_subscriptions.contains_key(&host) {
                continue;
            }
            let store = client.host_store();
            let subscriptions = [
                cx.observe(&store, |this, _, cx| this.on_threads_changed(cx)),
                cx.subscribe(&store, move |this, _, event, _| {
                    if let HostStoreEvent::ProjectRemoved(id) = event {
                        let project = ProjectRef { host, project: *id };
                        this.expanded.remove(&Place::Project(project));
                    }
                }),
                cx.observe(&client.status(), |_, _, cx| cx.notify()),
            ];
            self.host_subscriptions.insert(host, subscriptions);
        }
        cx.notify();
    }

    fn on_threads_changed(&mut self, cx: &mut Context<Self>) {
        let mut pending = std::mem::take(&mut self.pending_pins);
        pending.retain(|id, pinned| {
            (self.thread(*id, cx)).is_some_and(|thread| thread.pinned_at.is_some() != *pinned)
        });
        self.pending_pins = pending;
        let worked =
            |id| (self.thread(id, cx)).is_none_or(|thread| thread.status == ThreadStatus::Running);
        if self.lingering.is_some_and(worked) {
            self.lingering = None;
        }
        if !self.folds.is_empty() {
            let model = self.saved_model(cx);
            let families = model.families();
            self.folds.retain(|id, toggled| {
                (families.get(id)).is_some_and(|family| family.working() == toggled.working)
            });
        }
        cx.notify();
    }

    // The draft on screen gets its row with its first words, and loses it with the last.
    fn on_drafts_changed(&mut self, cx: &mut Context<Self>) {
        let stale = match self.selected {
            None => true,
            Some(Row::Draft(id)) => !self.drafts.read(cx).has(DraftKey::New(id)),
            Some(_) => false,
        };
        if stale {
            self.selected = active_row(&Workspace::global(cx), cx);
        }
        cx.notify();
    }

    fn linger(&mut self, active: Option<Row>, cx: &App) {
        let active = match active {
            Some(Row::Thread(id)) => Some(id),
            _ => None,
        };
        let unread = |id: &ThreadRef| self.thread(*id, cx).is_some_and(|thread| thread.unread);
        let unread = active.filter(unread);
        if unread.is_some() || self.lingering != active {
            self.lingering = unread;
        }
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

    fn is_active(&self, thread: ThreadRef, cx: &App) -> bool {
        active_row(&Workspace::global(cx), cx) == Some(Row::Thread(thread))
    }

    fn is_hidden(&self, id: ThreadRef, cx: &App) -> bool {
        (self.thread(id, cx)).is_some_and(|thread| thread.is_hidden(Timestamp::now()))
    }

    // A pinned thread that's hidden isn't among the pins, so it can be pinned again.
    fn shows_pinned(&self, thread: &Thread, id: ThreadRef) -> bool {
        self.is_pinned(thread, id) && !thread.is_hidden(Timestamp::now())
    }

    fn is_pinned(&self, thread: &Thread, id: ThreadRef) -> bool {
        (self.pending_pins.get(&id).copied()).unwrap_or(thread.pinned_at.is_some())
    }

    fn project_at(&self, row: Row, cx: &App) -> Option<ProjectRef> {
        match row {
            Row::Project(project) | Row::More(Place::Project(project)) => Some(project),
            Row::Thread(id) => Some(ProjectRef {
                host: id.host,
                project: self.thread(id, cx)?.project_id,
            }),
            Row::Draft(id) => self.drafts.read(cx).project(id),
            Row::Host(_) | Row::Group(_) | Row::More(_) => None,
        }
    }

    /// Where a new thread goes: the selected row's project (the selection follows the active
    /// tab), the active tab's, or else the first, this device's first.
    pub fn selected_project(&self, cx: &App) -> Option<ProjectRef> {
        let workspace = Workspace::global(cx);
        let selected = self.selected.or_else(|| active_row(&workspace, cx));
        (selected
            .and_then(|row| self.project_at(row, cx))
            .into_iter())
        .chain(active_project(&workspace, cx))
        .find(|project| self.project(*project, cx).is_some())
        .or_else(|| {
            clients(cx).iter().find_map(|client| {
                let first = client.host_store().read(cx).projects().first()?.id;
                Some(client.project_ref(first))
            })
        })
    }

    // As saved: without a section that's still being named.
    fn saved_model(&self, cx: &App) -> Model {
        let now = Timestamp::now();
        let active = active_row(&Workspace::global(cx), cx);
        let settings = cx.settings();
        let mut model = Model {
            pins: refs(&settings.sidebar_pins),
            sections: (settings.sidebar_sections.iter())
                .map(|section| Section {
                    id: section.id,
                    name: section.name.clone(),
                    threads: refs(&section.threads),
                })
                .collect(),
            project_order: refs(&settings.sidebar_projects),
            ..Model::default()
        };
        let drafts = self.drafts.read(cx);
        model.drafts = (drafts.new_threads())
            .filter(|draft| self.project(draft.project, cx).is_some())
            .map(|draft| draft.id)
            .collect();
        for client in clients(cx) {
            let store = client.host_store();
            let store = store.read(cx);
            model.hosts.push(HostInfo {
                id: client.host_id(),
                projects: (store.projects().iter())
                    .map(|project| client.project_ref(project.id))
                    .collect(),
            });
            model
                .threads
                .extend(store.all_threads().iter().map(|thread| {
                    let id = client.thread_ref(thread.id);
                    let pinned = self.is_pinned(thread, id);
                    ThreadInfo {
                        id,
                        project: client.project_ref(thread.project_id),
                        parent: thread.parent.map(|parent| client.thread_ref(parent)),
                        status: store.status(thread),
                        // The one on screen is being read.
                        unread: thread.unread && active != Some(Row::Thread(id)),
                        lingers: self.lingering == Some(id),
                        pinned_at: pinned.then(|| thread.pinned_at.unwrap_or(now)),
                        hidden: thread.is_hidden(now) && !thread.archived,
                        done: thread.archived,
                        // The one on screen shows it itself.
                        draft: drafts.has(DraftKey::Thread(id)) && active != Some(Row::Thread(id)),
                        updated_at: thread.updated_at,
                    }
                }));
        }
        model
    }

    fn model(&self, cx: &App) -> Model {
        let mut model = self.saved_model(cx);
        if let Some(new) = &self.new_section {
            model.sections.push(Section {
                id: new.id,
                name: String::new(),
                threads: Vec::new(),
            });
            if let Some(thread) = new.thread {
                model.move_thread(thread, Target::Section(new.id, 0));
            }
        }
        model
    }

    fn with_view<R>(&self, cx: &App, f: impl FnOnce(&View) -> R) -> R {
        let offline = (clients(cx).iter())
            .filter(|client| !online(client, cx))
            .map(Client::host_id)
            .collect();
        f(&View {
            group_by: cx.settings().sidebar_group_by,
            open: &self.open,
            folds: &self.folds,
            offline: &offline,
            expanded: &self.expanded,
            active: active_row(&Workspace::global(cx), cx),
            selected: self.selected,
        })
    }

    fn rows(&self, cx: &App) -> Rows {
        let model = self.model(cx);
        self.with_view(cx, |view| model.rows(view))
    }

    fn is_open(&self, row: Row, cx: &App) -> bool {
        self.with_view(cx, |view| view.is_open(row))
    }

    // Makes a change the user asked for and saves what it did: the order and the sections in
    // the settings, pins on their hosts.
    fn apply(&mut self, change: impl FnOnce(&mut Model), cx: &mut Context<Self>) {
        let before = self.saved_model(cx);
        let mut after = before.clone();
        change(&mut after);
        for (old, new) in before.threads.iter().zip(&after.threads) {
            if old.pinned_at.is_some() != new.pinned_at.is_some() {
                self.pin(new.id, new.pinned_at.is_some(), cx);
            }
        }

        // Threads of a host that isn't here may still be there.
        let exists = |id: &ThreadRef| {
            Client::for_host(id.host, cx).is_none_or(|client| {
                let store = client.host_store();
                let store = store.read(cx);
                !store.is_loaded() || store.thread(id.thread).is_some()
            })
        };
        after.pins.retain(exists);
        for section in &mut after.sections {
            section.threads.retain(exists);
        }
        if after.pins != before.pins
            || after.sections != before.sections
            || after.project_order != before.project_order
        {
            cx.update_settings(|settings| {
                settings.sidebar_pins = texts(&after.pins);
                settings.sidebar_projects = texts(&after.project_order);
                settings.sidebar_sections = (after.sections.into_iter())
                    .map(|section| SidebarSection {
                        id: section.id,
                        name: section.name,
                        threads: texts(&section.threads),
                    })
                    .collect();
            });
        }
        cx.notify();
    }

    // Giving a hidden thread a place shows it again, or nothing would seem to happen.
    fn move_thread(&mut self, id: ThreadRef, target: Target, cx: &mut Context<Self>) {
        if target != Target::Home && self.is_hidden(id, cx) {
            self.hide(id, None, cx);
        }
        self.apply(|model| model.move_thread(id, target), cx);
    }

    fn pin(&mut self, id: ThreadRef, pinned: bool, cx: &mut Context<Self>) {
        let Some(client) = Client::for_host(id.host, cx) else {
            return;
        };
        self.pending_pins.insert(id, pinned);
        let task = client.pin_thread(id.thread, pinned, cx);
        cx.spawn(async move |this, cx| {
            if let Err(err) = task.await {
                tracing::warn!(thread = %id, "couldn't pin or unpin the thread: {err}");
                this.update(cx, |this, cx| {
                    this.pending_pins.remove(&id);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn mark(&self, id: ThreadRef, unread: bool, cx: &App) {
        if let Some(client) = Client::for_host(id.host, cx) {
            warn_on_error(id, "mark", client.mark_thread(id.thread, unread, cx), cx);
        }
    }

    fn mute(&self, id: ThreadRef, muted: bool, cx: &App) {
        if let Some(client) = Client::for_host(id.host, cx) {
            warn_on_error(id, "mute", client.mute_thread(id.thread, muted, cx), cx);
        }
    }

    fn hide(&self, id: ThreadRef, hidden: Option<Hidden>, cx: &App) {
        if let Some(client) = Client::for_host(id.host, cx) {
            let what = if hidden.is_some() { "hide" } else { "show" };
            warn_on_error(id, what, client.hide_thread(id.thread, hidden, cx), cx);
        }
    }

    fn select(&mut self, row: Row, cx: &mut Context<Self>) {
        self.selected = Some(row);
        self.reveal = Some(row);
        cx.notify();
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
            .and_then(|selected| rows.iter().position(|item| item.row == selected));
        let ix = match current {
            Some(ix) => (ix as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
            None if delta > 0 => 0,
            None => rows.len() - 1,
        };
        self.select(rows[ix].row, cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, cx);
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::Thread(id)) => self.open_thread(id, false, true, window, cx),
            Some(row) => self.press(row, window, cx),
            None => {}
        }
    }

    // Clicking a toggle leaves the selection on the active tab's row; only the keys select
    // toggles.
    fn click(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = match row {
            Row::Thread(_) | Row::Draft(_) => Some(row),
            _ => active_row(&Workspace::global(cx), cx),
        };
        self.press(row, window, cx);
    }

    fn press(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            Row::Thread(id) => self.open_thread(id, false, false, window, cx),
            Row::Draft(id) => self.open_draft(id, false, window, cx),
            Row::Group(_) | Row::Host(_) | Row::Project(_) => {
                let open = self.is_open(row, cx);
                self.set_open(row, !open, cx);
            }
            Row::More(place) => self.set_expanded(place, !self.expanded.contains(&place), cx),
        }
    }

    // Opening a hidden thread brings it back.
    fn open_thread(
        &mut self,
        id: ThreadRef,
        new_tab: bool,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(Row::Thread(id));
        if self.is_hidden(id, cx) {
            self.hide(id, None, cx);
        }
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.open_thread(id, new_tab, window, cx);
            if focus {
                workspace.focus_active(window, cx);
            }
        });
        cx.notify();
    }

    // Takes the focus along: a draft is opened to write on.
    fn open_draft(
        &mut self,
        id: DraftId,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(Row::Draft(id));
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.open_draft(id, new_tab, window, cx);
            workspace.focus_active(window, cx);
        });
        cx.notify();
    }

    fn discard_draft(&mut self, id: DraftId, cx: &mut Context<Self>) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.discard_draft(id, cx));
    }

    fn parent(&self, row: Row, cx: &App) -> Option<Row> {
        let rows = self.rows(cx).items;
        let Item { place, lead, .. } = *rows.iter().find(|item| item.row == row)?;
        if let Some(lead) = lead {
            return Some(Row::Thread(lead));
        }
        let projects = Row::Group(Group::Projects);
        match (row, place) {
            (Row::Thread(_) | Row::More(_), Place::Project(id)) => Some(Row::Project(id)),
            (Row::Thread(_) | Row::Draft(_) | Row::More(_), Place::Group(group)) => {
                Some(Row::Group(group))
            }
            (Row::Project(id), _) => {
                let host = Row::Host(id.host);
                let shown = rows.iter().any(|item| item.row == host);
                Some(if shown { host } else { projects })
            }
            (Row::Host(_), _) => Some(projects),
            _ => None,
        }
    }

    fn collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected else {
            return;
        };
        match row {
            Row::Group(_) | Row::Host(_) | Row::Project(_) if self.is_open(row, cx) => {
                self.set_open(row, false, cx)
            }
            Row::Thread(id) if self.fold(id, cx).is_some_and(|fold| fold.open) => {
                self.set_fold(id, false, cx)
            }
            Row::More(place) if self.expanded.contains(&place) => {
                self.set_expanded(place, false, cx)
            }
            _ => {
                if let Some(parent) = self.parent(row, cx) {
                    self.select(parent, cx);
                }
            }
        }
    }

    fn expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(row @ (Row::Group(_) | Row::Host(_) | Row::Project(_))) => {
                self.set_open(row, true, cx)
            }
            Some(Row::Thread(id)) => self.set_fold(id, true, cx),
            Some(Row::More(place)) if !self.expanded.contains(&place) => {
                self.set_expanded(place, true, cx)
            }
            _ => {}
        }
    }

    fn set_open(&mut self, row: Row, open: bool, cx: &mut Context<Self>) {
        self.open.insert(row, open);
        cx.notify();
    }

    fn fold(&self, id: ThreadRef, cx: &App) -> Option<Fold> {
        let rows = self.rows(cx).items;
        (rows.iter().find(|item| item.row == Row::Thread(id)))?.fold
    }

    fn set_fold(&mut self, id: ThreadRef, open: bool, cx: &mut Context<Self>) {
        if let Some(Fold { working, .. }) = self.fold(id, cx) {
            self.folds.insert(id, Toggled { open, working });
            cx.notify();
        }
    }

    fn set_expanded(&mut self, place: Place, expanded: bool, cx: &mut Context<Self>) {
        let link = Row::More(place);
        if expanded {
            let first = (self.selected == Some(link))
                .then(|| self.rows(cx).first_hidden)
                .flatten();
            self.expanded.insert(place);
            if let Some(first) = first {
                self.select(Row::Thread(first), cx);
            }
        } else {
            self.expanded.remove(&place);
            if self.selected == Some(link) {
                self.select(link, cx);
            }
        }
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
        let browser = cx.new(|cx| FolderBrowser::new(client, window, cx));
        let closed = cx.subscribe(&browser, |this, _, _: &DismissEvent, cx| {
            this.browser = None;
            cx.notify();
        });
        self.open.insert(Row::Host(host), true);
        self.browser = Some((host, browser, closed));
        cx.notify();
    }

    pub fn close_folder_browser(&mut self, cx: &mut Context<Self>) {
        if self.browser.take().is_some() {
            cx.notify();
        }
    }

    fn new_thread(&mut self, project: ProjectRef, window: &mut Window, cx: &mut Context<Self>) {
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.new_thread(project, window, cx)
        });
        cx.notify();
    }

    fn start_rename(&mut self, id: ThreadRef, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(thread) = self.thread(id, cx) {
            self.selected = Some(Row::Thread(id));
            self.name(Named::Thread(id), thread.title, window, cx);
        }
    }

    fn rename_section(&mut self, id: SectionId, window: &mut Window, cx: &mut Context<Self>) {
        let sections = &cx.settings().sidebar_sections;
        let name = (sections.iter())
            .find(|section| section.id == id)
            .map(|section| section.name.clone());
        if let Some(name) = name {
            self.name(Named::Section(id), name, window, cx);
        }
    }

    fn start_section(
        &mut self,
        thread: Option<ThreadRef>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = Timestamp::now().0;
        self.name(Named::Section(id), String::new(), window, cx);
        self.new_section = Some(NewSection { id, thread });
        self.reveal = Some(Row::Group(Group::Section(id)));
    }

    fn name(&mut self, what: Named, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(before) = self.renaming.as_ref().map(|rename| rename.what) {
            self.finish_rename(before, true, window, cx);
        }
        let input = cx.new(|cx| {
            let input = TextInput::new(window, cx)
                .text(text)
                .size(InputSize::XSmall);
            match what {
                Named::Thread(_) => input,
                Named::Section(_) => input.placeholder("Section name"),
            }
        });
        input.update(cx, |input, cx| input.select_all_text(cx));
        let _events = cx.subscribe_in(
            &input,
            window,
            move |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submitted | TextInputEvent::Blurred => {
                    this.finish_rename(what, true, window, cx)
                }
                TextInputEvent::Cancelled => this.finish_rename(what, false, window, cx),
                _ => {}
            },
        );
        window.focus(&input.focus_handle(cx), cx);
        self.renaming = Some(Rename {
            what,
            input,
            _events,
        });
        cx.notify();
    }

    fn finish_rename(
        &mut self,
        what: Named,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rename) = self.renaming.take_if(|rename| rename.what == what) else {
            return;
        };
        let name = rename.input.read(cx).value().trim().to_owned();
        let name = Some(name).filter(|name| commit && !name.is_empty());
        match what {
            Named::Thread(id) => {
                let current = self.thread(id, cx).map(|thread| thread.title);
                if let Some(title) = name.filter(|title| current.as_ref() != Some(title))
                    && let Some(client) = Client::for_host(id.host, cx)
                {
                    let task = client.rename_thread(id.thread, title, cx);
                    warn_on_error(id, "rename", task, cx);
                    Titling::stop(id, cx);
                }
            }
            Named::Section(id) => {
                let new = self.new_section.take_if(|new| new.id == id);
                if let Some(name) = name {
                    self.save_section(id, name, new, cx);
                }
            }
        }
        if rename.input.focus_handle(cx).contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn save_section(
        &mut self,
        id: SectionId,
        name: String,
        new: Option<NewSection>,
        cx: &mut Context<Self>,
    ) {
        cx.update_settings(|settings| {
            let sections = &mut settings.sidebar_sections;
            match sections.iter_mut().find(|section| section.id == id) {
                Some(section) => section.name = name,
                None if new.is_some() => sections.push(SidebarSection {
                    id,
                    name,
                    threads: Vec::new(),
                }),
                None => {}
            }
        });
        if let Some(thread) = new.and_then(|new| new.thread) {
            self.move_thread(thread, Target::Section(id, 0), cx);
        }
    }

    fn rename_input(&self, what: Named) -> Option<Entity<TextInput>> {
        (self.renaming.as_ref())
            .filter(|rename| rename.what == what)
            .map(|rename| rename.input.clone())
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
        let project = ProjectRef {
            host: *host,
            project: project.id,
        };
        settings_ui::remove_project(project, cx).detach();
    }

    fn start_drag(&mut self, row: Row, grab: Pixels, window: &Window) -> Vec<RowView> {
        let dragged = || (self.list.entries().iter()).filter(|entry| entry.moves_with(row));
        let height = dragged().map(|entry| entry.height).sum();
        let views: Vec<RowView> = (dragged().take(PREVIEW_ROWS))
            .map(|entry| entry.view.clone())
            .collect();
        let space = views.first().map_or(0., RowView::space_above);
        let mouse = window.mouse_position().y;
        self.hovered = None;
        self.settle = None;
        self.drag = Some(Drag {
            row,
            grab: grab + px(space),
            height,
            from: mouse,
            mouse,
            moved: false,
            target: None,
        });
        views
    }

    // The top of what's dragged, in the list.
    fn held_top(&self, drag: &Drag) -> f32 {
        f32::from(drag.mouse - drag.grab - self.scroll.bounds().top() - self.scroll.offset().y)
    }

    fn drag_to(&mut self, mouse: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.mouse = mouse;
        drag.moved |= (mouse - drag.from).abs() >= DRAG_MIN;
        self.retarget();
        cx.notify();
    }

    fn retarget(&mut self) {
        let Some(drag) = self.drag.as_ref().filter(|drag| drag.moved) else {
            return;
        };
        let top = self.held_top(drag);
        let bottom = top + drag.height;
        let target = match drag.row {
            Row::Thread(id) => DropTarget::Thread(id, self.list.thread_target(id, top, bottom)),
            Row::Project(id) => DropTarget::Project(id, self.list.project_target(id, top, bottom)),
            _ => return,
        };
        if let Some(drag) = &mut self.drag {
            drag.target = Some(target);
        }
    }

    fn scroll_at_edges(&mut self, window: &mut Window) {
        let Some(drag) = self.drag.as_ref().filter(|drag| drag.moved) else {
            return;
        };
        let bounds = self.scroll.bounds();
        let past = match drag.mouse {
            y if y < bounds.top() + SCROLL_EDGE => bounds.top() + SCROLL_EDGE - y,
            y if y > bounds.bottom() - SCROLL_EDGE => bounds.bottom() - SCROLL_EDGE - y,
            _ => return,
        };
        let offset = self.scroll.offset();
        let y = offset.y + (past / 4.).clamp(px(-10.), px(10.));
        let y = y.clamp(-self.scroll.max_offset().y, px(0.));
        if y != offset.y {
            self.scroll.set_offset(point(offset.x, y));
            self.retarget();
            window.request_animation_frame();
        }
    }

    fn drop_dragged(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if !drag.moved {
            self.click(drag.row, window, cx);
            return;
        }
        if !cx.reduce_motion() {
            self.settle = Some(Settle {
                row: drag.row,
                from: self.held_top(&drag),
                since: self.list.now(),
            });
        }
        if let Some(target) = drag.target {
            self.apply(|model| target.apply(model), cx);
        }
        cx.notify();
    }

    fn entries(&self, cx: &App) -> Vec<Entry<RowView>> {
        let mut model = self.model(cx);
        let drag = self.drag.as_ref();
        if let Some(target) = drag.and_then(|drag| drag.target) {
            target.apply(&mut model);
        }
        let threads = model.by_id();
        let rows = self.with_view(cx, |view| model.rows(view));
        (rows.items.iter())
            .filter_map(|item| {
                let key = (item.place, item.row);
                let view = self.row_view(item, &model, &threads, cx)?;
                let mut entry = Entry {
                    key,
                    lead: item.lead,
                    height: view.height(),
                    view,
                    held: false,
                };
                entry.held = drag.is_some_and(|drag| entry.moves_with(drag.row));
                Some(entry)
            })
            .collect()
    }

    fn row_view(
        &self,
        item: &Item,
        model: &Model,
        threads: &HashMap<ThreadRef, &ThreadInfo>,
        cx: &App,
    ) -> Option<RowView> {
        Some(match item.row {
            Row::Group(group) => {
                let title = match group {
                    Group::Pinned => "Pinned".into(),
                    Group::Section(id) => {
                        let section = model.sections.iter().find(|section| section.id == id)?;
                        section.name.clone().into()
                    }
                    Group::Drafts => "Drafts".into(),
                    Group::Unread => "Unread".into(),
                    Group::Running => "Running".into(),
                    Group::Recent => "Recent".into(),
                    Group::Projects => "Projects".into(),
                    Group::Hidden => "Hidden".into(),
                    Group::Done => "Done".into(),
                };
                let open = self.is_open(item.row, cx);
                let count = (!open && cx.settings().sidebar_show_count).then_some(item.count);
                RowView::Group(GroupView {
                    title,
                    open,
                    count,
                    signal: item.signal,
                    view_menu: item.menu,
                })
            }
            Row::Host(host) => {
                let client = Client::for_host(host, cx)?;
                let (dot, status) = connection_label(client.status().read(cx))
                    .unwrap_or((Color::Success, "Connected".to_owned()));
                RowView::Host(HostView {
                    name: match client.is_local() {
                        true => "This device".into(),
                        false => client.host().name.clone().into(),
                    },
                    open: self.is_open(item.row, cx),
                    dot,
                    status: status.into(),
                })
            }
            Row::Project(id) => RowView::Project(ProjectView {
                name: self.project(id, cx)?.name.into(),
                icon: project_icon::image(id, cx),
                open: self.is_open(item.row, cx),
                signal: item.signal,
                online: online(&Client::for_host(id.host, cx)?, cx),
            }),
            Row::Thread(id) => RowView::Thread(self.thread_view(threads.get(&id)?, item, cx)?),
            Row::Draft(id) => RowView::Thread(self.draft_view(id, cx)?),
            Row::More(place) => RowView::More {
                label: match self.expanded.contains(&place) {
                    true => "Show less".into(),
                    false => format!("Show {} more", item.count).into(),
                },
                nested: matches!(place, Place::Project(_)),
            },
        })
    }

    fn thread_view(&self, info: &ThreadInfo, item: &Item, cx: &App) -> Option<ThreadView> {
        let nested = matches!(item.place, Place::Project(_));
        let under = item.lead.is_some();
        let client = Client::for_host(info.id.host, cx)?;
        let thread = self.thread(info.id, cx)?;
        let project: SharedString = self.project(info.project, cx)?.name.into();
        let settings = cx.settings();
        let now = Timestamp::now();
        // Folded, it stands for the ones under it too.
        let updated_at = match item.fold {
            Some(fold) if !fold.open => fold.updated_at,
            _ => thread.updated_at,
        };
        let time = match &thread.hidden {
            Some(Hidden::Until { at }) if info.hidden => {
                Some(format!("{} left", relative_time(now.0, at.0)))
            }
            Some(_) if info.hidden => Some("until reply".to_owned()),
            _ => (settings.sidebar_show_time).then(|| relative_time(updated_at.0, now.0)),
        };
        Some(ThreadView {
            title: thread.title.into(),
            second_line: (settings.sidebar_show_project && !nested && !under)
                .then(|| project.clone()),
            project,
            icon: project_icon::image(info.project, cx),
            harness: thread.harness,
            nested,
            under,
            fold: item.fold,
            show_count: settings.sidebar_show_count,
            time: time.map(Into::into),
            signal: item.signal,
            signal_shown: 1.,
            muted: thread.muted,
            draft: info.draft,
            remote: !nested && !under && !client.is_local(),
            online: online(&client, cx),
        })
    }

    fn draft_view(&self, id: DraftId, cx: &App) -> Option<ThreadView> {
        let draft = self.drafts.read(cx).summary(id)?;
        let client = Client::for_host(draft.project.host, cx)?;
        let project: SharedString = self.project(draft.project, cx)?.name.into();
        Some(ThreadView {
            title: draft.title,
            second_line: (cx.settings().sidebar_show_project).then(|| project.clone()),
            project,
            icon: project_icon::image(draft.project, cx),
            harness: draft.harness,
            nested: false,
            under: false,
            fold: None,
            show_count: false,
            time: None,
            signal: None,
            signal_shown: 1.,
            muted: false,
            draft: false,
            remote: !client.is_local(),
            online: online(&client, cx),
        })
    }

    fn list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !cx.has_active_drag() {
            self.drag = None;
        }
        self.scroll_at_edges(window);
        let colors = cx.theme().colors.clone();
        let group_by = cx.settings().sidebar_group_by;
        let animate = !cx.reduce_motion() && self.group_by == group_by;
        self.group_by = group_by;

        let mut entries = self.entries(cx);
        let now = self.list.tick();
        let fading = self.fade_signals(&mut entries, now, animate);
        let (slots, moved) = self.list.sync(entries, now, animate);
        self.settle
            .take_if(|settle| now.saturating_sub(settle.since) >= MOTION);
        let settling = self.settle.as_ref().and_then(|settle| {
            let place = (self.list.entries().iter())
                .find(|entry| entry.moves_with(settle.row))
                .and_then(|entry| self.list.top_of(entry.key.1))?;
            let left = 1. - progress(now, settle.since);
            Some((settle.row, (settle.from - place) * left))
        });
        if self.list.animating() || settling.is_some() || fading {
            window.request_animation_frame();
        }
        if let Some(row) = self.reveal.take()
            && let Some(ix) = (slots.iter()).position(|slot| !slot.gone && slot.entry.key.1 == row)
        {
            self.scroll.scroll_to_item(ix);
        }

        let rows: Vec<AnyElement> = (slots.iter())
            .map(|slot| {
                let offset = settling
                    .filter(|(row, _)| !slot.gone && slot.entry.moves_with(*row))
                    .map(|(_, offset)| px(offset));
                let element = self.slot(slot, offset, &colors, cx);
                let mut hasher = DefaultHasher::new();
                slot.entry.key.hash(&mut hasher);
                Glide::new(("sidebar-slot", hasher.finish()), element)
                    .animate(moved && offset.is_none())
                    .duration(MOTION)
                    .into_any_element()
            })
            .collect();

        let this = cx.entity().downgrade();
        let on_drag_move = cx.listener(|this, event: &DragMoveEvent<Dragged>, _, cx| {
            this.drag_to(event.event.position.y, cx)
        });
        let on_drop = cx.listener(|this, _: &Dragged, window, cx| this.drop_dragged(window, cx));
        ContextMenu::new("sidebar-view-menu")
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                div()
                    .id("sidebar-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(LIST_PAD)
                    .pb(LIST_PAD)
                    .flex()
                    .flex_col()
                    .on_drag_move::<Dragged>(on_drag_move)
                    .on_drop::<Dragged>(on_drop)
                    // Rows only go up and down, so letting go beside the list counts too.
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.drop_dragged(window, cx)),
                    )
                    .children(rows),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .menu(move |_, cx| (this.update(cx, |this, cx| this.view_menu(cx))).unwrap_or_default())
            .into_any_element()
    }

    // Followed per thread and not by the row's element, which is another one wherever it moves.
    fn fade_signals(
        &mut self,
        entries: &mut [Entry<RowView>],
        now: Duration,
        animate: bool,
    ) -> bool {
        let mut fading = false;
        for entry in entries {
            let (Row::Thread(id), RowView::Thread(view)) = (entry.key.1, &mut entry.view) else {
                continue;
            };
            let seen = self.signals.entry(id).or_insert((view.signal, None));
            if seen.0 != view.signal {
                *seen = (view.signal, animate.then_some(now));
            }
            if let Some(since) = seen.1 {
                view.signal_shown = progress(now, since);
                match now.saturating_sub(since) < MOTION {
                    true => fading = true,
                    false => seen.1 = None,
                }
            }
        }
        fading
    }

    fn slot(
        &self,
        slot: &Slot<RowView>,
        offset: Option<Pixels>,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        let Entry {
            key,
            view,
            height,
            held,
            ..
        } = &slot.entry;
        let content = match (held, slot.gone) {
            (true, _) => None,
            (_, true) => Some(inert(row::still(view, cx), true)),
            _ => Some(self.row(*key, view, offset.is_some(), colors, cx)),
        };
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(height * slot.shown))
            .when(slot.shown < 1., |this| {
                this.overflow_hidden().opacity(slot.shown)
            })
            .when_some(offset, |this, offset| this.top(offset))
            .child(row::slot(view, content, colors))
    }

    fn row(
        &self,
        key: Key,
        view: &RowView,
        settling: bool,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = key.1;
        let selected = self.selected == Some(row);
        let hover = colors.hover;
        let quiet = matches!(row, Row::Group(_) | Row::More(_));
        let base = row::lay_out(div().id(row_id("row", row)), view)
            .debug_selector(|| format!("{row:?}"))
            .group(ROW_GROUP)
            .cursor_pointer()
            .map(|this| match selected || settling {
                true => this.bg(hover),
                false if quiet => this,
                false => this.hover(move |style| style.bg(hover.opacity(0.6))),
            });
        let element = match view {
            RowView::Group(view) => self.group_row(base, row, view, cx),
            RowView::Host(view) => self.host_row(base, row, view, selected, cx),
            RowView::Project(view) => self.project_row(base, row, view, selected, cx),
            RowView::Thread(view) => match row {
                Row::Draft(id) => self.draft_row(base, key, id, view, selected, cx),
                _ => self.thread_row(base, key, view, selected, cx),
            },
            RowView::More { label, nested } => self
                .clickable(base, row, cx)
                .child(row::more_content(label.clone(), *nested, selected)),
        };
        ContextMenu::new(row_id("menu", row))
            .child(element)
            .menu(self.menu_of(row, cx))
            .into_any_element()
    }

    fn menu_of(
        &self,
        row: Row,
        cx: &Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) -> Menu + use<> + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| (this.update(cx, |this, cx| this.row_menu(row, cx))).unwrap_or_default()
    }

    fn clickable(&self, base: Stateful<Div>, row: Row, cx: &Context<Self>) -> Stateful<Div> {
        base.on_click(cx.listener(move |this, _, window, cx| this.click(row, window, cx)))
    }

    fn draggable(&self, base: Stateful<Div>, row: Row, cx: &Context<Self>) -> Stateful<Div> {
        let this = cx.entity().downgrade();
        base.on_drag(
            Dragged(row),
            move |dragged, grab: Point<Pixels>, window, cx| {
                let started = this.update(cx, |this, _| {
                    let rows = this.start_drag(dragged.0, grab.y, window);
                    (rows, this.scroll.bounds())
                });
                let (rows, bounds) = started.unwrap_or_default();
                cx.new(|_| DragPreview {
                    rows,
                    left: bounds.left() + LIST_PAD,
                    width: bounds.size.width - LIST_PAD * 2.,
                    grab,
                })
            },
        )
    }

    // A row's own buttons, shown while it's hovered or with `shown`.
    fn controls(&self, shown: bool, child: impl IntoElement) -> Div {
        div()
            .flex_none()
            .when(!shown, |this| {
                this.invisible()
                    .group_hover(ROW_GROUP, |style| style.visible())
            })
            // The row would take the press as its own.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(child)
    }

    fn menu_button(&self, row: Row, icon: IconName, cx: &Context<Self>) -> DropdownMenu {
        DropdownMenu::new(row_id("menu-button", row))
            .align(Align::End)
            .trigger(
                Button::new(row_id("menu-trigger", row))
                    .icon(icon)
                    .size(ButtonSize::XSmall)
                    .variant(ButtonVariant::Ghost),
            )
            .menu(self.menu_of(row, cx))
    }

    fn group_row(
        &self,
        base: Stateful<Div>,
        row: Row,
        view: &GroupView,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let section = match row {
            Row::Group(Group::Section(id)) => Some(id),
            _ => None,
        };
        if let Some(input) = section.and_then(|id| self.rename_input(Named::Section(id))) {
            return base.child(div().flex_1().min_w_0().child(input));
        }
        let on_hover = |this: Div| {
            this.invisible()
                .group_hover(ROW_GROUP, |style| style.visible())
        };
        let title = row::header_label(view.title.clone());
        self.clickable(base, row, cx)
            .children(row::group_content(view, title, on_hover, cx))
            .when(section.is_some(), |this| {
                let button = self.menu_button(row, IconName::MenuDots, cx);
                this.child(self.controls(false, button))
            })
            .when(view.view_menu, |this| {
                let button = self.menu_button(row, IconName::Tuning, cx);
                this.child(self.controls(true, button))
            })
    }

    // A header for a host's projects: this device's, then the others', with each one's
    // connection as a dot and a menu for the host.
    fn host_row(
        &self,
        base: Stateful<Div>,
        row: Row,
        view: &HostView,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let button = self.menu_button(row, IconName::MenuDots, cx);
        let name = row::header_label(view.name.clone());
        self.clickable(base, row, cx)
            .child(icon_box(chevron(view.open)))
            .child(div().flex_1().min_w_0().child(name))
            .child(self.controls(selected, button))
            .child(
                row::dot(view.dot, cx)
                    .id(row_id("status", row))
                    .with_tooltip(Tooltip::new(view.status.clone()).side(Side::Bottom)),
            )
    }

    fn project_row(
        &self,
        base: Stateful<Div>,
        row: Row,
        view: &ProjectView,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Row::Project(id) = row else {
            return base;
        };
        // The chevron takes the icon's place while the row is hovered.
        let icon = div()
            .flex_none()
            .relative()
            .child(
                div()
                    .group_hover(ROW_GROUP, |style| style.invisible())
                    .child(row::project_mark(view.icon.clone(), &view.name, cx)),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .invisible()
                    .group_hover(ROW_GROUP, |style| style.visible())
                    .child(icon_box(chevron(view.open))),
            );
        let new_thread = Button::new(row_id("new-thread", row))
            .icon(IconName::Plus)
            .size(ButtonSize::XSmall)
            .variant(ButtonVariant::Ghost)
            .disabled(!view.online)
            .with_tooltip(Tooltip::new("New thread").side(Side::Bottom))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.new_thread(id, window, cx);
            }));
        let base = self.clickable(base, row, cx);
        let base = match view.online {
            true => self.draggable(base, row, cx),
            false => base,
        };
        base.children(row::project_content(view, icon.into_any_element(), cx))
            .child(self.controls(selected, new_thread))
    }

    fn thread_row(
        &self,
        base: Stateful<Div>,
        key: Key,
        view: &ThreadView,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (place, row @ Row::Thread(id)) = key else {
            return base;
        };
        if let Some(input) = self.rename_input(Named::Thread(id)) {
            let input = div().flex_1().min_w_0().child(input).into_any_element();
            return base.children(row::thread_content(view, input, None, None, cx));
        }
        let title = Wipe::new(row_id("title", row), view.title.clone())
            .size(TextSize::Small)
            .color(row::title_color(view, selected))
            .live(Titling::contains(id, cx));
        let title = div().min_w_0().child(title).into_any_element();
        let hovered = self.hovered == Some(key) && self.drag.is_none() && view.online;
        let actions = hovered.then(|| self.quick_actions(id, view, cx)).flatten();
        let fold = row::thread_fold(view, hovered).map(|fold| {
            let open = view.fold.is_some_and(|fold| fold.open);
            let fold = (fold.id(row_id("fold", row)).h_full())
                .debug_selector(|| format!("fold {id:?}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_fold(id, !open, cx);
                }));
            self.controls(true, fold).into_any_element()
        });
        let put_away = matches!(place, Place::Group(Group::Hidden | Group::Done));
        let base = base
            .with_hover_card(thread_card(id, view.icon.clone()))
            .on_hover(Self::track_hover(key, cx))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                match event.modifiers().secondary(cx) {
                    true => this.open_thread(id, true, false, window, cx),
                    false => this.click(row, window, cx),
                }
            }))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_middle_click() {
                    this.open_thread(id, true, false, window, cx);
                }
            }))
            .children(row::thread_content(view, title, fold, actions, cx));
        match view.online && !put_away {
            true => self.draggable(base, row, cx),
            false => base,
        }
    }

    fn track_hover(
        key: Key,
        cx: &Context<Self>,
    ) -> impl Fn(&bool, &mut Window, &mut App) + use<> + 'static {
        let this = cx.entity().downgrade();
        move |hovered, _, cx| {
            this.update(cx, |this, cx| {
                match hovered {
                    true => this.hovered = Some(key),
                    false if this.hovered == Some(key) => this.hovered = None,
                    false => return,
                }
                cx.notify();
            })
            .ok();
        }
    }

    fn draft_row(
        &self,
        base: Stateful<Div>,
        key: Key,
        id: DraftId,
        view: &ThreadView,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let row = key.1;
        let hovered = self.hovered == Some(key) && self.drag.is_none();
        let discard = hovered.then(|| {
            let button = Button::new(row_id("discard", row))
                .icon(IconName::Trash)
                .size(ButtonSize::XSmall)
                .variant(ButtonVariant::Ghost)
                .with_tooltip(Tooltip::new("Discard draft").side(Side::Bottom))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.discard_draft(id, cx);
                }));
            self.controls(true, button).into_any_element()
        });
        let title = row::thread_title(view, selected);
        base.on_hover(Self::track_hover(key, cx))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let new_tab = event.modifiers().secondary(cx);
                this.open_draft(id, new_tab, window, cx);
            }))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_middle_click() {
                    this.open_draft(id, true, window, cx);
                }
            }))
            .children(row::thread_content(view, title, None, discard, cx))
    }

    fn quick_actions(
        &self,
        id: ThreadRef,
        view: &ThreadView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let thread = self.thread(id, cx)?;
        let is_done = thread.archived;
        let settings = cx.settings();
        let working = matches!(view.signal, Some(Signal::Running | Signal::Waiting));
        let (pin, read, done) = (
            settings.sidebar_pin_action && !is_done,
            settings.sidebar_read_action && view.signal == Some(Signal::Unread) && thread.unread,
            // It would stop the agent.
            settings.sidebar_done_action && !working,
        );
        if !pin && !read && !done {
            return None;
        }
        let (pin_label, pin_to) = match self.shows_pinned(&thread, id) {
            true => ("Unpin", Target::Home),
            false => ("Pin", Target::Pinned(usize::MAX)),
        };
        let (done_label, done_icon) = match is_done {
            true => ("Reopen", IconName::Reset),
            false => ("Mark as done", IconName::Check),
        };
        type Act = Box<dyn Fn(&mut Sidebar, &mut Context<Sidebar>)>;
        let actions: [(bool, IconName, &'static str, Act); 3] = [
            (
                read,
                IconName::LetterOpened,
                "Mark as read",
                Box::new(move |this, cx| this.mark(id, false, cx)),
            ),
            (
                pin,
                IconName::Pin,
                pin_label,
                Box::new(move |this, cx| this.move_thread(id, pin_to, cx)),
            ),
            (
                done,
                done_icon,
                done_label,
                Box::new(move |this, cx| match is_done {
                    true => this.reopen(id, cx),
                    false => this.mark_done(id, cx),
                }),
            ),
        ];
        let buttons =
            (actions.into_iter())
                .filter(|(shown, ..)| *shown)
                .map(|(_, icon, label, act)| {
                    Button::new(row_id(label, Row::Thread(id)))
                        .debug_selector(|| format!("{label} {id:?}"))
                        .icon(icon)
                        .size(ButtonSize::XSmall)
                        .variant(ButtonVariant::Ghost)
                        .with_tooltip(Tooltip::new(label).side(Side::Bottom))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            act(this, cx);
                        }))
                });
        let buttons: Vec<Button> = buttons.collect();
        let buttons = div().flex().items_center().gap(px(1.)).children(buttons);
        Some(self.controls(true, buttons).into_any_element())
    }

    fn nav(&self, colors: &ThemeColors, cx: &App) -> impl IntoElement {
        let (hover, text) = (colors.hover, colors.text);
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(1.))
            .px(LIST_PAD)
            .pt(px(6.))
            .pb(px(2.))
            .children(self.nav.iter().enumerate().map(|(ix, item)| {
                let action = item.action.boxed_clone();
                div()
                    .id(ElementId::NamedInteger("sidebar-nav".into(), ix as u64))
                    .group(ROW_GROUP)
                    .h(px(row::ROW))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover.opacity(0.6)))
                    .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
                    .child(icon_box(
                        Icon::new(item.icon)
                            .icon_size(IconSize::Small)
                            .color(Color::Muted)
                            .group_hover(ROW_GROUP, move |style| style.text_color(text)),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(TextSize::Small.px())
                            .text_color(colors.muted)
                            .group_hover(ROW_GROUP, move |style| style.text_color(text))
                            .child(item.label.clone()),
                    )
                    .children(keymap::keys_for(item.action.as_ref(), cx).map(|keys| {
                        div()
                            .flex_none()
                            .invisible()
                            .group_hover(ROW_GROUP, |style| style.visible())
                            .child(
                                Text::new(keys_text(&keys))
                                    .size(TextSize::XSmall)
                                    .color(Color::Muted),
                            )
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
        let (_, browser, _) = self.browser.as_ref()?;
        let this = cx.entity().downgrade();
        Some(folder_browser_modal(
            "sidebar-folder-browser",
            browser.clone(),
            move |_, cx| {
                this.update(cx, |this, cx| {
                    this.browser = None;
                    cx.notify();
                })
                .ok();
            },
            cx,
        ))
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
            .description(settings_ui::removal_note(cx))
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
        project_icon::prepare(window, cx);
        let colors = cx.theme().colors.clone();
        let local = Client::local(cx);
        let store = local.host_store().read(cx);
        let loaded = store.is_loaded();
        let grouped = Hosts::global(cx).read(cx).clients().count() > 1;
        let body = if grouped || (loaded && !store.projects().is_empty()) {
            self.list(window, cx)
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

fn row_id(kind: &str, row: Row) -> ElementId {
    ElementId::Name(format!("sidebar-{kind}-{row:?}").into())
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
