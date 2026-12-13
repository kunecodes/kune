use std::collections::{HashMap, HashSet};

use client::{Client, HostStore, HostStoreEvent};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EntityId, EventEmitter, FocusHandle, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Styled, Subscription, Window, div, px,
};
use protocol::{HarnessId, ProjectId, ThreadId};
use settings::{SavedTab, Settings, TabsState};
use thread_view::{ThreadTarget, ThreadView, ThreadViewEvent};
use ui::{Color, Text, TextSize};

const HISTORY_LIMIT: usize = 100;

/// A thread tab starts as a draft when it's a new thread; its first message creates it.
pub enum Tab {
    Thread(Entity<ThreadView>),
}

/// The same thread never gets two tabs, nor a project two drafts.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TabId {
    Thread(ThreadId),
    Draft(ProjectId),
}

impl Tab {
    pub fn id(&self, cx: &App) -> TabId {
        match self {
            Tab::Thread(view) => match view.read(cx).target() {
                ThreadTarget::Thread(id) => TabId::Thread(id),
                ThreadTarget::Draft(project_id) => TabId::Draft(project_id),
            },
        }
    }

    fn entity_id(&self) -> EntityId {
        match self {
            Tab::Thread(view) => view.entity_id(),
        }
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Tab::Thread(view) => gpui::Focusable::focus_handle(view.read(cx), cx),
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        match self {
            Tab::Thread(view) => view.update(cx, |view, cx| view.focus_composer(window, cx)),
        }
    }

    fn element(&self) -> AnyElement {
        match self {
            Tab::Thread(view) => view.clone().into_any_element(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorkspaceEvent {
    /// A different tab is active, or none is.
    ActiveTabChanged,
}

pub struct Workspace {
    tabs: Vec<Tab>,
    active: Option<usize>,
    back: Vec<TabId>,
    forward: Vec<TabId>,
    host_store: Entity<HostStore>,
    focus_handle: FocusHandle,
    /// Saved tabs come back once the host's threads are known; until then nothing is saved,
    /// so a slow start doesn't wipe them.
    restored: bool,
    tab_subscriptions: HashMap<EntityId, Subscription>,
    _subscriptions: [Subscription; 2],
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
        let host_store = Client::global(cx).host_store();
        let _subscriptions = [
            cx.subscribe_in(&host_store, window, Self::on_host_event),
            cx.observe(&host_store, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            tabs: Vec::new(),
            active: None,
            back: Vec::new(),
            forward: Vec::new(),
            host_store,
            focus_handle: cx.focus_handle(),
            restored: false,
            tab_subscriptions: HashMap::new(),
            _subscriptions,
        };
        if this.host_store.read(cx).is_loaded() {
            this.restore(window, cx);
        }
        this
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active?)
    }

    pub fn active_tab_id(&self, cx: &App) -> Option<TabId> {
        Some(self.active_tab()?.id(cx))
    }

    pub fn active_thread_id(&self, cx: &App) -> Option<ThreadId> {
        match self.active_tab_id(cx)? {
            TabId::Thread(id) => Some(id),
            TabId::Draft(_) => None,
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Activates the thread's tab, opening it at the end if it isn't open.
    pub fn open_thread(
        &mut self,
        thread_id: ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ThreadView> {
        if let Some(ix) = self.index_of(TabId::Thread(thread_id), cx) {
            self.activate(ix, window, cx);
            let Tab::Thread(view) = &self.tabs[ix];
            return view.clone();
        }
        let view = cx.new(|cx| ThreadView::new(thread_id, window, cx));
        self.push_tab(view.clone(), cx);
        self.activate(self.tabs.len() - 1, window, cx);
        view
    }

    /// Opens a draft for the project, or activates the one already open, and focuses its
    /// composer. Nothing exists on the host until the draft's first message is sent.
    pub fn new_thread(
        &mut self,
        project_id: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ix = match self.index_of(TabId::Draft(project_id), cx) {
            Some(ix) => ix,
            None => {
                let settings = cx.settings();
                let harness = HarnessId::new(settings.default_harness.clone());
                let worktree = settings.default_worktree;
                let view =
                    cx.new(|cx| ThreadView::draft(project_id, harness, worktree, window, cx));
                self.push_tab(view, cx);
                self.tabs.len() - 1
            }
        };
        self.activate(ix, window, cx);
        self.focus_active(window, cx);
    }

    fn push_tab(&mut self, view: Entity<ThreadView>, cx: &mut Context<Self>) {
        self.track(&view, cx);
        self.tabs.push(Tab::Thread(view));
    }

    fn track(&mut self, view: &Entity<ThreadView>, cx: &mut Context<Self>) {
        let subscription = cx.subscribe(view, Self::on_view_event);
        self.tab_subscriptions
            .insert(view.entity_id(), subscription);
    }

    fn on_view_event(
        &mut self,
        _: Entity<ThreadView>,
        event: &ThreadViewEvent,
        cx: &mut Context<Self>,
    ) {
        let ThreadViewEvent::Created {
            project_id,
            thread_id,
        } = *event;
        let (draft, thread) = (TabId::Draft(project_id), TabId::Thread(thread_id));
        for id in self.back.iter_mut().chain(self.forward.iter_mut()) {
            if *id == draft {
                *id = thread;
            }
        }
        if self.active_tab_id(cx) == Some(thread) {
            cx.emit(WorkspaceEvent::ActiveTabChanged);
        }
        self.save(cx);
        cx.notify();
    }

    /// Makes the tab at `ix` active. Focus follows if it was in the workspace, since the old
    /// tab is leaving the tree; anywhere else (the sidebar) it stays.
    pub fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let follow = self.focus_handle.contains_focused(window, cx);
        self.set_active(Some(ix), true, cx);
        if follow {
            self.tabs[ix].focus(window, cx);
        }
    }

    /// Moves focus to the active tab: a thread's composer.
    pub fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if let Some(tab) = self.active_tab() {
            tab.focus(window, cx);
        }
    }

    pub fn next_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step(1, window, cx);
    }

    pub fn previous_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, window, cx);
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.tabs.len() as isize;
        let Some(active) = self.active else {
            return;
        };
        if len < 2 {
            return;
        }
        let ix = (active as isize + delta).rem_euclid(len) as usize;
        self.activate(ix, window, cx);
    }

    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.travel(true, window, cx);
    }

    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.travel(false, window, cx);
    }

    fn travel(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.active_tab_id(cx);
        let (from, to) = if back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        let Some(target) = from.pop() else {
            return;
        };
        to.extend(current);
        let Some(ix) = self.index_of(target, cx) else {
            return;
        };
        let follow = self.focus_handle.contains_focused(window, cx);
        self.set_active(Some(ix), false, cx);
        if follow {
            self.tabs[ix].focus(window, cx);
        }
    }

    pub fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active {
            self.close_tab(ix, window, cx);
        }
    }

    /// Closes the tab, dropping its view and with it the thread's subscription. Closing the
    /// active tab goes back to the one you were on before it, or else its neighbor.
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let had_focus = self.tabs[ix].focus_handle(cx).contains_focused(window, cx);
        let tab = self.tabs.remove(ix);
        self.tab_subscriptions.remove(&tab.entity_id());
        let closed = tab.id(cx);
        self.back.retain(|id| *id != closed);
        self.forward.retain(|id| *id != closed);
        self.back.dedup();
        self.forward.dedup();

        let active = match self.active {
            Some(active) if active == ix => self
                .back
                .pop()
                .and_then(|id| self.index_of(id, cx))
                .or_else(|| (!self.tabs.is_empty()).then(|| ix.min(self.tabs.len() - 1))),
            Some(active) if active > ix => Some(active - 1),
            active => active,
        };
        let changed = self.active == Some(ix);
        self.active = active;
        self.prune_history(cx);
        if changed {
            cx.emit(WorkspaceEvent::ActiveTabChanged);
        }
        // A focused view that leaves the tree leaves nothing focused, and actions then
        // dispatch above the shell's handlers.
        if had_focus {
            match self.active_tab() {
                Some(tab) => tab.focus(window, cx),
                None => window.focus(&self.focus_handle, cx),
            }
        }
        self.save(cx);
        cx.notify();
    }

    fn set_active(&mut self, ix: Option<usize>, record: bool, cx: &mut Context<Self>) {
        let old = self.active_tab_id(cx);
        self.active = ix;
        let new = self.active_tab_id(cx);
        if old != new {
            if record {
                self.back.extend(old);
                if self.back.len() > HISTORY_LIMIT {
                    self.back.remove(0);
                }
                self.forward.clear();
            }
            self.prune_history(cx);
            cx.emit(WorkspaceEvent::ActiveTabChanged);
        }
        self.save(cx);
        cx.notify();
    }

    /// Going back or forward should always go somewhere else.
    fn prune_history(&mut self, cx: &App) {
        let active = self.active_tab_id(cx);
        while active.is_some() && self.back.last().copied() == active {
            self.back.pop();
        }
        while active.is_some() && self.forward.last().copied() == active {
            self.forward.pop();
        }
    }

    fn index_of(&self, id: TabId, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id(cx) == id)
    }

    fn on_host_event(
        &mut self,
        _: &Entity<HostStore>,
        event: &HostStoreEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.restored {
            if self.host_store.read(cx).is_loaded() {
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
    }

    /// Closes the tabs of threads, and the drafts of projects, the host no longer has.
    fn close_missing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        loop {
            let store = self.host_store.read(cx);
            let missing = self.tabs.iter().position(|tab| match tab.id(cx) {
                TabId::Thread(id) => store.thread(id).is_none(),
                TabId::Draft(id) => store.project(id).is_none(),
            });
            match missing {
                Some(ix) => self.close_tab(ix, window, cx),
                None => break,
            }
        }
    }

    /// Reopens the tabs saved in the device settings, skipping threads that are gone. Tabs
    /// opened in the meantime stay, after the restored ones.
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restored = true;
        let saved = cx.device_settings().tabs.clone();
        let store = self.host_store.read(cx);
        let mut seen: HashSet<TabId> = self.tabs.iter().map(|tab| tab.id(cx)).collect();
        let mut threads = Vec::new();
        let mut saved_active = None;
        for (ix, tab) in saved.open.iter().enumerate() {
            let SavedTab::Thread { thread_id } = tab else {
                continue;
            };
            let Ok(id) = thread_id.parse::<ThreadId>() else {
                continue;
            };
            if store.thread(id).is_none() || !seen.insert(TabId::Thread(id)) {
                continue;
            }
            if saved.active == Some(ix) {
                saved_active = Some(threads.len());
            }
            threads.push(id);
        }

        let restored: Vec<Tab> = threads
            .into_iter()
            .map(|id| {
                let view = cx.new(|cx| ThreadView::new(id, window, cx));
                self.track(&view, cx);
                Tab::Thread(view)
            })
            .collect();
        let count = restored.len();
        self.tabs.splice(0..0, restored);
        self.active = match self.active {
            Some(active) => Some(active + count),
            None => saved_active.or((count > 0).then_some(0)),
        };
        cx.emit(WorkspaceEvent::ActiveTabChanged);
        self.save(cx);
        cx.notify();
    }

    fn save(&self, cx: &mut Context<Self>) {
        if !self.restored {
            return;
        }
        let mut open = Vec::new();
        let mut active = None;
        for (ix, tab) in self.tabs.iter().enumerate() {
            let TabId::Thread(id) = tab.id(cx) else {
                continue;
            };
            if self.active == Some(ix) {
                active = Some(open.len());
            }
            open.push(SavedTab::Thread {
                thread_id: id.to_string(),
            });
        }
        let state = TabsState { open, active };
        cx.update_device_settings(|settings| settings.tabs = state);
    }

    pub(crate) fn host_store(&self) -> &Entity<HostStore> {
        &self.host_store
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let content = match self.active_tab() {
            Some(tab) => tab.element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px(px(24.))
                .child(
                    Text::new("Pick a thread in the sidebar, or start a new one")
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
