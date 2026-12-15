use std::collections::{HashMap, HashSet};

use client::{Client, HostId, HostStore, HostStoreEvent, Hosts, HostsEvent};
use gpui::{
    App, AppContext, Context, Entity, EntityId, EventEmitter, FocusHandle, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Styled, Subscription, Window, div, px,
};
use protocol::{HarnessId, ProjectId, ThreadId};
use settings::{SavedTab, Settings, TabsState};
use thread_view::{ThreadTarget, ThreadView, ThreadViewEvent};
use ui::{Color, Text, TextSize};

const HISTORY_LIMIT: usize = 50;

/// What a tab shows, and on which host.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Location {
    Thread(HostId, ThreadId),
    Draft(HostId, ProjectId),
}

impl Location {
    pub fn host_id(self) -> HostId {
        match self {
            Self::Thread(host, _) | Self::Draft(host, _) => host,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TabId(pub(crate) u64);

pub struct Tab {
    id: TabId,
    view: Entity<ThreadView>,
    /// Kept while the tab shows something else, so going back to it keeps what you typed.
    draft: Option<Entity<ThreadView>>,
    back: Vec<Location>,
    forward: Vec<Location>,
    // Its place among the saved tabs, for slotting in ones whose host loads later.
    saved: Option<usize>,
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
    let view = view.read(cx);
    let host = view.client().host_id();
    match view.target() {
        ThreadTarget::Thread(id) => Location::Thread(host, id),
        ThreadTarget::Draft(id) => Location::Draft(host, id),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorkspaceEvent {
    /// The active tab, or what it shows, changed.
    ActiveTabChanged,
}

struct Watched {
    store: Entity<HostStore>,
    _subscriptions: [Subscription; 2],
}

pub struct Workspace {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_id: u64,
    hosts: Entity<Hosts>,
    watched: HashMap<HostId, Watched>,
    focus_handle: FocusHandle,
    /// Hosts whose saved tabs have come back. Until the first one, nothing is saved, so a
    /// slow start doesn't wipe the tabs.
    restored: HashSet<HostId>,
    // Saved tabs waiting for their host to load, with their place among the saved tabs.
    pending: Vec<(usize, Location)>,
    saved_active: Option<Location>,
    view_subscriptions: HashMap<EntityId, Subscription>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

struct GlobalWorkspace(Entity<Workspace>);

impl Global for GlobalWorkspace {}

impl Workspace {
    /// Creates the workspace and sets it as the global. Call once, while building the main
    /// window's root view, after the hosts are added.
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
        let _subscriptions = [
            cx.subscribe_in(&hosts, window, Self::on_hosts_event),
            cx.observe(&hosts, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            tabs: Vec::new(),
            active: None,
            next_id: 0,
            hosts: hosts.clone(),
            watched: HashMap::new(),
            focus_handle: cx.focus_handle(),
            restored: HashSet::new(),
            pending: Vec::new(),
            saved_active: None,
            view_subscriptions: HashMap::new(),
            _subscriptions,
        };
        this.load_saved(cx);
        let clients: Vec<Client> = hosts.read(cx).clients().cloned().collect();
        for client in clients {
            this.watch(&client, window, cx);
        }
        this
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

    pub fn active_location(&self, cx: &App) -> Option<Location> {
        Some(self.active_tab()?.location(cx))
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
                .is_some_and(|tab| matches!(tab.location(cx), Location::Thread(..)))
    }

    pub fn host_store(&self, host: HostId) -> Option<&Entity<HostStore>> {
        self.watched.get(&host).map(|watched| &watched.store)
    }

    /// Activates the thread's tab if one is open; otherwise shows it in the active tab, or in
    /// a new tab with `new_tab`.
    pub fn open_thread(
        &mut self,
        host: HostId,
        thread_id: ThreadId,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = Location::Thread(host, thread_id);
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
        host: HostId,
        project_id: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = Location::Draft(host, project_id);
        let is_draft = |tab: &Tab| matches!(tab.location(cx), Location::Draft(..));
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
        let watched = &self.watched;
        let tab = &mut self.tabs[ix];
        let (source, target) = if back {
            (&mut tab.back, &mut tab.forward)
        } else {
            (&mut tab.forward, &mut tab.back)
        };
        let mut to = None;
        while let Some(location) = source.pop() {
            if location != here && exists(watched, location, cx) {
                to = Some(location);
                break;
            }
        }
        let moved = match to {
            Some(to) => {
                push_limited(target, here);
                self.show(ix, to, window, cx)
            }
            None => false,
        };
        self.changed(moved, cx);
    }

    /// Shows `to` in the active tab, recording where it was.
    fn navigate(&mut self, to: Location, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active_index() else {
            return;
        };
        let from = self.tabs[ix].location(cx);
        if from == to || !self.show(ix, to, window, cx) {
            return;
        }
        let tab = &mut self.tabs[ix];
        push_limited(&mut tab.back, from);
        tab.forward.clear();
        self.changed(true, cx);
    }

    fn open_tab(&mut self, location: Location, window: &mut Window, cx: &mut Context<Self>) {
        let follow = self.focus_handle.contains_focused(window, cx);
        let Some(view) = self.create_view(location, window, cx) else {
            return;
        };
        let id = self.push_tab(view, None);
        self.active = Some(id);
        if follow {
            self.focus_active(window, cx);
        }
        self.changed(true, cx);
    }

    fn new_tab(&mut self, view: Entity<ThreadView>, saved: Option<usize>) -> Tab {
        let id = TabId(self.next_id);
        self.next_id += 1;
        Tab {
            id,
            view,
            draft: None,
            back: Vec::new(),
            forward: Vec::new(),
            saved,
        }
    }

    fn push_tab(&mut self, view: Entity<ThreadView>, saved: Option<usize>) -> TabId {
        let tab = self.new_tab(view, saved);
        let id = tab.id;
        self.tabs.push(tab);
        id
    }

    /// Swaps the tab's view for one showing `to`, keeping a draft it leaves. False if `to`'s
    /// host is gone.
    fn show(
        &mut self,
        ix: usize,
        to: Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let follow = self.tabs[ix].has_focus(window, cx);
        let draft = &mut self.tabs[ix].draft;
        let kept = draft
            .as_ref()
            .is_some_and(|draft| location_of(draft, cx) == to);
        let view = match draft.take_if(|_| kept) {
            Some(view) => view,
            None => match self.create_view(to, window, cx) {
                Some(view) => view,
                None => return false,
            },
        };
        let old = std::mem::replace(&mut self.tabs[ix].view, view);
        match location_of(&old, cx) {
            Location::Draft(..) => {
                if let Some(stale) = self.tabs[ix].draft.replace(old) {
                    self.release(&stale);
                }
            }
            Location::Thread(..) => self.release(&old),
        }
        if follow {
            self.tabs[ix].focus(window, cx);
        }
        true
    }

    fn create_view(
        &mut self,
        location: Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ThreadView>> {
        let client = self.hosts.read(cx).get(location.host_id())?;
        let view = match location {
            Location::Thread(_, id) => cx.new(|cx| ThreadView::new(client, id, window, cx)),
            Location::Draft(_, project_id) => {
                let settings = cx.settings();
                let harness = HarnessId::new(settings.default_harness.clone());
                let worktree = settings.default_worktree;
                cx.new(|cx| ThreadView::draft(client, project_id, harness, worktree, window, cx))
            }
        };
        let subscription = cx.subscribe(&view, Self::on_view_event);
        self.view_subscriptions
            .insert(view.entity_id(), subscription);
        Some(view)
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
        let ThreadViewEvent::Created { .. } = event;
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
    /// first project of the first host that has one. With no projects there's nothing to open.
    fn ensure_tab(
        &mut self,
        project: Option<(HostId, ProjectId)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs.is_empty() || self.restored.is_empty() {
            return;
        }
        let watched = &self.watched;
        let first = || {
            self.hosts.read(cx).clients().find_map(|client| {
                let store = watched.get(&client.host_id())?.store.read(cx);
                let project = store.projects().first()?;
                Some((client.host_id(), project.id))
            })
        };
        let Some((host, project_id)) = project
            .filter(|(host, id)| exists(watched, Location::Draft(*host, *id), cx))
            .or_else(first)
        else {
            return;
        };
        let Some(view) = self.create_view(Location::Draft(host, project_id), window, cx) else {
            return;
        };
        self.active = Some(self.push_tab(view, None));
        self.changed(true, cx);
    }

    fn project_of(&self, tab: &Tab, cx: &App) -> Option<(HostId, ProjectId)> {
        match tab.location(cx) {
            Location::Draft(host, id) => Some((host, id)),
            Location::Thread(host, id) => {
                let store = self.host_store(host)?.read(cx);
                Some((host, store.thread(id)?.project_id))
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

    fn watch(&mut self, client: &Client, window: &mut Window, cx: &mut Context<Self>) {
        let host = client.host_id();
        let store = client.host_store();
        let _subscriptions = [
            cx.subscribe_in(&store, window, move |this, _, event, window, cx| {
                this.on_host_event(host, event, window, cx)
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
        ];
        let loaded = store.read(cx).is_loaded();
        self.watched.insert(
            host,
            Watched {
                store,
                _subscriptions,
            },
        );
        if loaded {
            self.restore(host, window, cx);
        }
    }

    fn on_hosts_event(
        &mut self,
        hosts: &Entity<Hosts>,
        event: &HostsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match *event {
            HostsEvent::Added(host) => {
                if let Some(client) = hosts.read(cx).get(host) {
                    self.watch(&client, window, cx);
                }
            }
            HostsEvent::Removed(host) => {
                self.watched.remove(&host);
                self.restored.remove(&host);
                self.pending
                    .retain(|(_, location)| location.host_id() != host);
                let gone = self
                    .tabs
                    .iter()
                    .filter(|tab| tab.location(cx).host_id() == host)
                    .map(Tab::id)
                    .collect::<HashSet<_>>();
                self.remove_tabs(&gone, window, cx);
                self.ensure_tab(None, window, cx);
            }
        }
    }

    fn on_host_event(
        &mut self,
        host: HostId,
        event: &HostStoreEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.restored.contains(&host) {
            let loaded = self
                .host_store(host)
                .is_some_and(|store| store.read(cx).is_loaded());
            if loaded {
                self.restore(host, window, cx);
            }
            return;
        }
        if matches!(
            event,
            HostStoreEvent::Snapshot
                | HostStoreEvent::ThreadRemoved(_)
                | HostStoreEvent::ProjectRemoved(_)
        ) {
            self.close_missing(host, window, cx);
        }
        self.ensure_tab(None, window, cx);
    }

    /// Closes the tabs of threads, and the drafts of projects, the host no longer has.
    fn close_missing(&mut self, host: HostId, window: &mut Window, cx: &mut Context<Self>) {
        let missing = self
            .tabs
            .iter()
            .filter(|tab| {
                let location = tab.location(cx);
                location.host_id() == host && !exists(&self.watched, location, cx)
            })
            .map(Tab::id)
            .collect::<HashSet<_>>();
        self.remove_tabs(&missing, window, cx);
    }

    /// Reads the tabs saved in the device settings; each comes back once its host loads.
    /// Tabs saved before there were remote hosts belong to the local one.
    fn load_saved(&mut self, cx: &App) {
        let saved = cx.device_settings().tabs.clone();
        let local = self.hosts.read(cx).local().map(|client| client.host_id());
        let host_of = |host_id: &Option<String>| match host_id {
            Some(id) => id.parse().ok(),
            None => local,
        };
        let mut seen = HashSet::new();
        for (ix, tab) in saved.open.iter().enumerate() {
            let location = match tab {
                SavedTab::Thread { host_id, thread_id } => host_of(host_id)
                    .zip(thread_id.parse().ok())
                    .map(|(host, id)| Location::Thread(host, id)),
                SavedTab::Draft {
                    host_id,
                    project_id,
                } => host_of(host_id)
                    .zip(project_id.parse().ok())
                    .map(|(host, id)| Location::Draft(host, id)),
                SavedTab::Unknown => None,
            };
            let Some(location) = location.filter(|location| seen.insert(*location)) else {
                continue;
            };
            if saved.active == Some(ix) {
                self.saved_active = Some(location);
            }
            self.pending.push((ix, location));
        }
    }

    /// Reopens the host's saved tabs, skipping threads and projects that are gone, each in its
    /// saved place among the tabs already back. Tabs opened in the meantime stay after them.
    fn restore(&mut self, host: HostId, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.restored.is_empty();
        self.restored.insert(host);
        let (ready, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(_, location)| location.host_id() == host);
        self.pending = rest;
        let mut seen: HashSet<Location> = self.tabs.iter().map(|tab| tab.location(cx)).collect();
        for (order, location) in ready {
            if !exists(&self.watched, location, cx) || !seen.insert(location) {
                continue;
            }
            let Some(view) = self.create_view(location, window, cx) else {
                continue;
            };
            let tab = self.new_tab(view, Some(order));
            let id = tab.id;
            let at = self
                .tabs
                .iter()
                .rposition(|tab| tab.saved.is_some_and(|saved| saved < order))
                .map_or(0, |ix| ix + 1);
            self.tabs.insert(at, tab);
            if self.active.is_none() && self.saved_active == Some(location) {
                self.active = Some(id);
            }
        }
        if first && self.active.is_none() {
            self.active = self.tabs.first().map(Tab::id);
        }
        self.ensure_tab(None, window, cx);
        self.changed(true, cx);
    }

    fn save(&self, cx: &mut Context<Self>) {
        if self.restored.is_empty() {
            return;
        }
        let saved_tab = |location: Location| {
            let host_id = Some(location.host_id().to_string());
            match location {
                Location::Thread(_, id) => SavedTab::Thread {
                    host_id,
                    thread_id: id.to_string(),
                },
                Location::Draft(_, id) => SavedTab::Draft {
                    host_id,
                    project_id: id.to_string(),
                },
            }
        };
        let mut open: Vec<(Option<usize>, SavedTab)> = self
            .tabs
            .iter()
            .map(|tab| (tab.saved, saved_tab(tab.location(cx))))
            .collect();
        let active = self.active_index();
        let mut active_tab = active.map(|ix| open[ix].1.clone());
        // Tabs whose host hasn't loaded yet keep their place, so an offline host keeps them.
        for (order, location) in &self.pending {
            let at = open
                .iter()
                .rposition(|(saved, _)| saved.is_some_and(|saved| saved < *order))
                .map_or(0, |ix| ix + 1);
            open.insert(at, (Some(*order), saved_tab(*location)));
            if active_tab.is_none() && self.saved_active == Some(*location) {
                active_tab = Some(saved_tab(*location));
            }
        }
        let open: Vec<SavedTab> = open.into_iter().map(|(_, tab)| tab).collect();
        let active = active_tab.and_then(|tab| open.iter().position(|t| *t == tab));
        cx.update_device_settings(|settings| settings.tabs = TabsState { open, active });
    }
}

fn exists(watched: &HashMap<HostId, Watched>, location: Location, cx: &App) -> bool {
    let Some(watched) = watched.get(&location.host_id()) else {
        return false;
    };
    let store = watched.store.read(cx);
    match location {
        Location::Thread(_, id) => store.thread(id).is_some(),
        Location::Draft(_, id) => store.project(id).is_some(),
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
            None if self.restored.is_empty() => div().into_any_element(),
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
