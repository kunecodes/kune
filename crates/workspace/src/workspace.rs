use std::collections::{HashMap, HashSet};

use client::{Client, HostStore, HostStoreEvent, Hosts};
use gpui::{
    App, AppContext, Context, Entity, EntityId, EventEmitter, FocusHandle, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Styled, Subscription, Window, div, px,
};
use protocol::{DeviceId, FileRoot, HarnessId, ProjectId, ThreadId};
use settings::{SavedTab, Settings, TabsState};
use thread_view::{ThreadTarget, ThreadView, ThreadViewEvent};
use ui::{Color, Text, TextSize};

const HISTORY_LIMIT: usize = 50;

/// What a tab shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Location {
    Thread(ThreadId),
    Draft(ProjectId),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TabId(pub(crate) u64);

/// `root` is a path on the host's device. For another device's host, `host` is its client and
/// the root to ask it about, since the folder isn't on this device's disk.
#[derive(Clone)]
pub struct ActiveFiles {
    pub root: String,
    pub host: Option<(Client, FileRoot)>,
}

impl ActiveFiles {
    pub fn same(&self, other: &ActiveFiles) -> bool {
        self.root == other.root
            && match (&self.host, &other.host) {
                (None, None) => true,
                (Some((a, a_root)), Some((b, b_root))) => a.same(b) && a_root == b_root,
                _ => false,
            }
    }
}

pub struct Tab {
    id: TabId,
    view: Entity<ThreadView>,
    /// Kept while the tab shows something else, so going back to it keeps what you typed.
    draft: Option<Entity<ThreadView>>,
    back: Vec<Location>,
    forward: Vec<Location>,
}

impl Tab {
    pub fn id(&self) -> TabId {
        self.id
    }

    pub fn view(&self) -> &Entity<ThreadView> {
        &self.view
    }

    pub fn location(&self, cx: &App) -> Location {
        location_of(&self.view, cx)
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.view
            .update(cx, |view, cx| view.focus_composer(window, cx));
    }

    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        gpui::Focusable::focus_handle(self.view.read(cx), cx).contains_focused(window, cx)
    }
}

fn location_of(view: &Entity<ThreadView>, cx: &App) -> Location {
    match view.read(cx).target() {
        ThreadTarget::Thread(id) => Location::Thread(id),
        ThreadTarget::Draft(id) => Location::Draft(id),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorkspaceEvent {
    /// The active tab, or what it shows, changed.
    ActiveTabChanged,
}

pub struct Workspace {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_id: u64,
    hosts: Entity<Hosts>,
    focus_handle: FocusHandle,
    /// Saved tabs come back once the host's threads are known; until then nothing is saved,
    /// so a slow start doesn't wipe them.
    restored: bool,
    view_subscriptions: HashMap<EntityId, Subscription>,
    store_subscriptions: HashMap<DeviceId, [Subscription; 2]>,
    _hosts: Subscription,
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

struct GlobalWorkspace(Entity<Workspace>);

impl Global for GlobalWorkspace {}

impl Workspace {
    /// Creates the workspace and sets it as the global. Call once, while building the main
    /// window's root view.
    pub fn init(window: &mut Window, cx: &mut App) -> Entity<Self> {
        let workspace = cx.new(|cx| Self::new(window, cx));
        cx.set_global(GlobalWorkspace(workspace.clone()));
        workspace
    }

    /// The workspace set by [`Workspace::init`]. Panics before that.
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalWorkspace>().0.clone()
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hosts = Hosts::global(cx);
        let _hosts = cx.observe_in(&hosts, window, |this, _, window, cx| {
            this.sync_stores(window, cx);
            if this.restored {
                this.close_missing(window, cx);
                this.ensure_tab(None, window, cx);
            }
        });
        let mut this = Self {
            tabs: Vec::new(),
            active: None,
            next_id: 0,
            hosts,
            focus_handle: cx.focus_handle(),
            restored: false,
            view_subscriptions: HashMap::new(),
            store_subscriptions: HashMap::new(),
            _hosts,
        };
        this.sync_stores(window, cx);
        if this.local_store(cx).read(cx).is_loaded() {
            this.restore(window, cx);
        }
        this
    }

    // Follows every host's store, as hosts come and go.
    fn sync_stores(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stores: Vec<(DeviceId, Entity<HostStore>)> = (self.hosts.read(cx).clients())
            .map(|client| (client.host_id(), client.host_store()))
            .collect();
        (self.store_subscriptions).retain(|id, _| stores.iter().any(|(host, _)| host == id));
        for (host_id, store) in stores {
            self.store_subscriptions.entry(host_id).or_insert_with(|| {
                [
                    cx.subscribe_in(&store, window, Self::on_host_event),
                    cx.observe(&store, |_, _, cx| cx.notify()),
                ]
            });
        }
    }

    fn local_store(&self, cx: &App) -> Entity<HostStore> {
        self.hosts.read(cx).local().host_store()
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_index(&self) -> Option<usize> {
        self.index(self.active?)
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active_index()?)
    }

    /// The active tab's folder: its thread's worktree, or else its project's.
    pub fn active_files(&self, cx: &App) -> Option<ActiveFiles> {
        let tab = self.active_tab()?;
        let client = tab.view.read(cx).client();
        let store = client.host_store().read(cx);
        let (root, file_root) = match self.active_location(cx)? {
            Location::Draft(project_id) => (
                store.project(project_id)?.root.to_string(),
                FileRoot::Project { project_id },
            ),
            Location::Thread(thread_id) => {
                let thread = store.thread(thread_id)?;
                let root = match &thread.worktree {
                    Some(tree) => tree.path.to_string(),
                    None => store.project(thread.project_id)?.root.to_string(),
                };
                (root, FileRoot::Thread { thread_id })
            }
        };
        let remote = !self.hosts.read(cx).is_local(client);
        Some(ActiveFiles {
            root,
            host: remote.then(|| (client.clone(), file_root)),
        })
    }

    pub fn active_location(&self, cx: &App) -> Option<Location> {
        Some(self.active_tab()?.location(cx))
    }

    pub fn active_thread_id(&self, cx: &App) -> Option<ThreadId> {
        match self.active_location(cx)? {
            Location::Thread(id) => Some(id),
            Location::Draft(_) => None,
        }
    }

    pub fn can_go_back(&self) -> bool {
        self.active_tab().is_some_and(|tab| !tab.back.is_empty())
    }

    pub fn can_go_forward(&self) -> bool {
        self.active_tab().is_some_and(|tab| !tab.forward.is_empty())
    }

    /// The last tab can't close while it's a draft; that's already the empty state.
    pub fn can_close(&self, id: TabId, cx: &App) -> bool {
        self.tabs.len() > 1
            || self
                .tab(id)
                .is_some_and(|tab| matches!(tab.location(cx), Location::Thread(_)))
    }

    /// Activates the thread's tab if one is open; otherwise shows it in the active tab, or in
    /// a new tab with `new_tab`.
    pub fn open_thread(
        &mut self,
        thread_id: ThreadId,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = Location::Thread(thread_id);
        if let Some(ix) = self.index_of(to, cx) {
            self.activate(ix, window, cx);
        } else if new_tab || self.active.is_none() {
            self.open_tab(to, window, cx);
        } else {
            self.navigate(to, window, cx);
        }
    }

    /// Shows a draft for the project, reusing the active tab if it's a draft, or else any
    /// draft tab, and focuses its composer. Nothing exists on the host until the draft's first
    /// message is sent.
    pub fn new_thread(
        &mut self,
        project_id: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = Location::Draft(project_id);
        let is_draft = |tab: &Tab| matches!(tab.location(cx), Location::Draft(_));
        let reuse = self
            .active_index()
            .filter(|ix| is_draft(&self.tabs[*ix]))
            .or_else(|| self.tabs.iter().position(is_draft));
        match reuse {
            Some(ix) => {
                self.activate(ix, window, cx);
                self.navigate(to, window, cx);
            }
            None => self.open_tab(to, window, cx),
        }
        self.focus_active(window, cx);
    }

    /// Makes the tab at `ix` active. Focus follows if it was in the workspace, since the old
    /// tab is leaving the tree; anywhere else (the sidebar) it stays.
    pub fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.get(ix).map(Tab::id) else {
            return;
        };
        if self.active == Some(id) {
            return;
        }
        let follow = self.focus_handle.contains_focused(window, cx);
        self.active = Some(id);
        if follow {
            self.tabs[ix].focus(window, cx);
        }
        self.changed(true, cx);
    }

    /// Activates the tab at `ix`, or the last one when there are fewer.
    pub fn activate_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(last) = self.tabs.len().checked_sub(1) {
            self.activate(ix.min(last), window, cx);
        }
    }

    pub fn activate_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_at(usize::MAX, window, cx);
    }

    /// Moves focus to the active tab: a thread's composer.
    pub fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if let Some(tab) = self.active_tab() {
            tab.focus(window, cx);
        }
    }

    pub fn next_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle(1, window, cx);
    }

    pub fn previous_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle(-1, window, cx);
    }

    fn cycle(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(active), len) = (self.active_index(), self.tabs.len() as isize) else {
            return;
        };
        let ix = (active as isize + delta).rem_euclid(len) as usize;
        self.activate(ix, window, cx);
    }

    /// Moves the tab to `to`, among the tabs without it.
    pub fn move_tab(&mut self, id: TabId, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.index(id) else {
            return;
        };
        let tab = self.tabs.remove(from);
        self.tabs.insert(to.min(self.tabs.len()), tab);
        self.save(cx);
        cx.notify();
    }

    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.travel(true, window, cx);
    }

    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.travel(false, window, cx);
    }

    /// Steps through the active tab's history, dropping entries that no longer exist.
    fn travel(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active_index() else {
            return;
        };
        let here = self.tabs[ix].location(cx);
        let hosts = self.hosts.read(cx);
        let tab = &mut self.tabs[ix];
        let (source, target) = if back {
            (&mut tab.back, &mut tab.forward)
        } else {
            (&mut tab.forward, &mut tab.back)
        };
        let mut to = None;
        while let Some(location) = source.pop() {
            if location != here && exists(hosts, location, cx) {
                to = Some(location);
                break;
            }
        }
        if let Some(to) = to {
            push_limited(target, here);
            self.show(ix, to, window, cx);
        }
        self.changed(to.is_some(), cx);
    }

    /// Shows `to` in the active tab, recording where it was.
    fn navigate(&mut self, to: Location, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active_index() else {
            return;
        };
        let from = self.tabs[ix].location(cx);
        if from == to {
            return;
        }
        let tab = &mut self.tabs[ix];
        push_limited(&mut tab.back, from);
        tab.forward.clear();
        self.show(ix, to, window, cx);
        self.changed(true, cx);
    }

    fn open_tab(&mut self, location: Location, window: &mut Window, cx: &mut Context<Self>) {
        let follow = self.focus_handle.contains_focused(window, cx);
        let view = self.create_view(location, window, cx);
        let id = self.push_tab(view);
        self.active = Some(id);
        if follow {
            self.focus_active(window, cx);
        }
        self.changed(true, cx);
    }

    fn push_tab(&mut self, view: Entity<ThreadView>) -> TabId {
        let id = TabId(self.next_id);
        self.next_id += 1;
        self.tabs.push(Tab {
            id,
            view,
            draft: None,
            back: Vec::new(),
            forward: Vec::new(),
        });
        id
    }

    /// Swaps the tab's view for one showing `to`, keeping a draft it leaves.
    fn show(&mut self, ix: usize, to: Location, window: &mut Window, cx: &mut Context<Self>) {
        let follow = self.tabs[ix].has_focus(window, cx);
        let draft = &mut self.tabs[ix].draft;
        let kept = draft
            .as_ref()
            .is_some_and(|draft| location_of(draft, cx) == to);
        let view = match draft.take_if(|_| kept) {
            Some(view) => view,
            None => self.create_view(to, window, cx),
        };
        let old = std::mem::replace(&mut self.tabs[ix].view, view);
        match location_of(&old, cx) {
            Location::Draft(_) => {
                if let Some(stale) = self.tabs[ix].draft.replace(old) {
                    self.release(&stale);
                }
            }
            Location::Thread(_) => self.release(&old),
        }
        if follow {
            self.tabs[ix].focus(window, cx);
        }
    }

    fn create_view(
        &mut self,
        location: Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ThreadView> {
        let view = match location {
            Location::Thread(id) => cx.new(|cx| ThreadView::new(id, window, cx)),
            Location::Draft(project_id) => {
                let settings = cx.settings();
                let harness = HarnessId::new(settings.default_harness.clone());
                let worktree = settings.default_worktree;
                cx.new(|cx| ThreadView::draft(project_id, harness, worktree, window, cx))
            }
        };
        let subscription = cx.subscribe(&view, Self::on_view_event);
        self.view_subscriptions
            .insert(view.entity_id(), subscription);
        view
    }

    fn release(&mut self, view: &Entity<ThreadView>) {
        self.view_subscriptions.remove(&view.entity_id());
    }

    fn on_view_event(
        &mut self,
        view: Entity<ThreadView>,
        event: &ThreadViewEvent,
        cx: &mut Context<Self>,
    ) {
        let (ThreadViewEvent::Created { .. } | ThreadViewEvent::Moved) = event;
        let active = self
            .active_tab()
            .is_some_and(|tab| tab.view.entity_id() == view.entity_id());
        self.changed(active, cx);
    }

    pub fn close_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tabs(vec![id], window, cx);
    }

    pub fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active {
            self.close_tab(id, window, cx);
        }
    }

    pub fn close_other_tabs(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let others = self.tabs.iter().map(Tab::id).filter(|t| *t != id).collect();
        self.close_tabs(others, window, cx);
    }

    pub fn close_tabs_to_right(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index(id) else {
            return;
        };
        let right = self.tabs[ix + 1..].iter().map(Tab::id).collect();
        self.close_tabs(right, window, cx);
    }

    fn close_tabs(&mut self, ids: Vec<TabId>, window: &mut Window, cx: &mut Context<Self>) {
        let closing = ids
            .into_iter()
            .filter(|id| self.can_close(*id, cx))
            .collect::<HashSet<_>>();
        self.remove_tabs(&closing, window, cx);
    }

    /// Removes the tabs, dropping their views and with them the threads' subscriptions. When
    /// the active one goes, the tab that slides into its place takes over, or the one before
    /// it at the end, like a browser.
    fn remove_tabs(&mut self, ids: &HashSet<TabId>, window: &mut Window, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let had_focus = self
            .tabs
            .iter()
            .any(|tab| ids.contains(&tab.id) && tab.has_focus(window, cx));
        let active_ix = self.active_index();
        let fallback_project = self.active_tab().and_then(|tab| self.project_of(tab, cx));

        let next = active_ix.and_then(|ix| {
            if !ids.contains(&self.tabs[ix].id) {
                return Some(self.tabs[ix].id);
            }
            let rest = |tab: &&Tab| !ids.contains(&tab.id);
            self.tabs[ix + 1..]
                .iter()
                .find(rest)
                .or_else(|| self.tabs[..ix].iter().rev().find(rest))
                .map(Tab::id)
        });
        let (closed, kept): (Vec<Tab>, Vec<Tab>) = std::mem::take(&mut self.tabs)
            .into_iter()
            .partition(|tab| ids.contains(&tab.id));
        self.tabs = kept;
        for tab in closed {
            self.release(&tab.view);
            if let Some(draft) = &tab.draft {
                self.release(draft);
            }
        }
        let changed = next != self.active;
        self.active = next;
        if self.tabs.is_empty() {
            self.ensure_tab(fallback_project, window, cx);
        }
        // A focused view that leaves the tree leaves nothing focused, and actions then
        // dispatch above the shell's handlers.
        if had_focus {
            match self.active_tab() {
                Some(tab) => tab.focus(window, cx),
                None => window.focus(&self.focus_handle, cx),
            }
        }
        self.changed(changed, cx);
    }

    /// Opens a draft when there are no tabs, for `project` if it still exists or else the
    /// first project. With no projects there's nothing to open.
    fn ensure_tab(
        &mut self,
        project: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs.is_empty() || !self.restored {
            return;
        }
        let hosts = self.hosts.read(cx);
        let Some(project_id) = project
            .filter(|id| hosts.project(*id, cx).is_some())
            .or_else(|| {
                hosts
                    .clients()
                    .find_map(|client| client.host_store().read(cx).projects().first())
                    .map(|project| project.id)
            })
        else {
            return;
        };
        let view = self.create_view(Location::Draft(project_id), window, cx);
        self.active = Some(self.push_tab(view));
        self.changed(true, cx);
    }

    fn project_of(&self, tab: &Tab, cx: &App) -> Option<ProjectId> {
        match tab.location(cx) {
            Location::Draft(id) => Some(id),
            Location::Thread(id) => {
                (self.hosts.read(cx).thread(id, cx)).map(|thread| thread.project_id)
            }
        }
    }

    fn changed(&mut self, active_changed: bool, cx: &mut Context<Self>) {
        if active_changed {
            cx.emit(WorkspaceEvent::ActiveTabChanged);
        }
        self.save(cx);
        cx.notify();
    }

    fn index(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    fn index_of(&self, location: Location, cx: &App) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.location(cx) == location)
    }

    fn on_host_event(
        &mut self,
        _: &Entity<HostStore>,
        event: &HostStoreEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.restored {
            if self.local_store(cx).read(cx).is_loaded() {
                self.restore(window, cx);
            }
            return;
        }
        if matches!(
            event,
            HostStoreEvent::Snapshot
                | HostStoreEvent::ThreadRemoved(_)
                | HostStoreEvent::ProjectRemoved(_)
        ) {
            self.close_missing(window, cx);
        }
        self.ensure_tab(None, window, cx);
    }

    /// Closes the tabs of threads, and the drafts of projects, the host no longer has, and
    /// the tabs of hosts that are gone.
    fn close_missing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.hosts.read(cx);
        let missing = self
            .tabs
            .iter()
            .filter(|tab| {
                let client = tab.view.read(cx).client();
                let store = client.host_store().read(cx);
                hosts.get(client.host_id()).is_none() || !exists_in(store, tab.location(cx))
            })
            .map(Tab::id)
            .collect::<HashSet<_>>();
        self.remove_tabs(&missing, window, cx);
    }

    /// Reopens the tabs saved in the device settings, skipping threads and projects that are
    /// gone. Tabs opened in the meantime stay, after the restored ones.
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restored = true;
        let saved = cx.device_settings().tabs.clone();
        let hosts = self.hosts.read(cx);
        let mut seen: HashSet<Location> = self.tabs.iter().map(|tab| tab.location(cx)).collect();
        let mut locations = Vec::new();
        let mut saved_active = None;
        for (ix, tab) in saved.open.iter().enumerate() {
            let location = match tab {
                SavedTab::Thread { thread_id } => thread_id.parse().ok().map(Location::Thread),
                SavedTab::Draft { project_id } => project_id.parse().ok().map(Location::Draft),
                SavedTab::Unknown => None,
            };
            let Some(location) = location else {
                continue;
            };
            if !exists(hosts, location, cx) || !seen.insert(location) {
                continue;
            }
            if saved.active == Some(ix) {
                saved_active = Some(locations.len());
            }
            locations.push(location);
        }

        let mut restored = Vec::new();
        for location in locations {
            let view = self.create_view(location, window, cx);
            restored.push(self.push_tab(view));
        }
        let tabs = std::mem::take(&mut self.tabs);
        let (front, rest): (Vec<Tab>, Vec<Tab>) =
            tabs.into_iter().partition(|tab| restored.contains(&tab.id));
        self.tabs = front.into_iter().chain(rest).collect();
        if self.active.is_none() {
            self.active = saved_active
                .or((!restored.is_empty()).then_some(0))
                .map(|ix| restored[ix]);
        }
        self.ensure_tab(None, window, cx);
        self.changed(true, cx);
    }

    fn save(&self, cx: &mut Context<Self>) {
        if !self.restored {
            return;
        }
        let open = self
            .tabs
            .iter()
            .map(|tab| match tab.location(cx) {
                Location::Thread(id) => SavedTab::Thread {
                    thread_id: id.to_string(),
                },
                Location::Draft(id) => SavedTab::Draft {
                    project_id: id.to_string(),
                },
            })
            .collect();
        let state = TabsState {
            open,
            active: self.active_index(),
        };
        cx.update_device_settings(|settings| settings.tabs = state);
    }
}

fn exists(hosts: &Hosts, location: Location, cx: &App) -> bool {
    match location {
        Location::Thread(id) => hosts.thread(id, cx).is_some(),
        Location::Draft(id) => hosts.project(id, cx).is_some(),
    }
}

fn exists_in(store: &HostStore, location: Location) -> bool {
    match location {
        Location::Thread(id) => store.thread(id).is_some(),
        Location::Draft(id) => store.project(id).is_some(),
    }
}

fn push_limited(stack: &mut Vec<Location>, location: Location) {
    stack.push(location);
    if stack.len() > HISTORY_LIMIT {
        stack.remove(0);
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let content = match self.active_tab() {
            Some(tab) => tab.view.clone().into_any_element(),
            None if !self.restored => div().into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px(px(24.))
                .child(
                    Text::new("Add a project to start a thread")
                        .size(TextSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element(),
        };
        div()
            .track_focus(&self.focus_handle)
            .size_full()
            .child(content)
    }
}
