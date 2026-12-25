use std::collections::{HashMap, HashSet};

use client::{Client, HostStoreEvent, Hosts, ProjectRef, ThreadRef};
use gpui::{
    App, AppContext, Context, Entity, EntityId, EventEmitter, FocusHandle, Global,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, Subscription,
    Window, div,
};
use project_icon::ProjectIcons;
use protocol::{DeviceId, FileRoot, ForkedFrom, HarnessId, HostPath, ItemId, LineRange, TurnId};
use settings::{SavedFile, SavedTab, Settings, TabsState};
use thread_view::{
    ComposerPlace, DraftId, DraftKey, Drafts, Kept, ThreadTarget, ThreadView, ThreadViewEvent,
};
use ui::{Toast, ToastKind};

use crate::history::{History, Visit};

const CLOSED_LIMIT: usize = 25;

/// What a tab shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Location {
    Thread(ThreadRef),
    Draft(ProjectRef, DraftId),
    // The only tab there is while no host has a project. Moves to the first one that comes.
    NoProject(DeviceId, DraftId),
    // A thread's subagent, by the call that started it.
    Subagent(ThreadRef, ItemId),
}

impl Location {
    pub fn host(&self) -> DeviceId {
        match self {
            Location::Thread(thread) | Location::Subagent(thread, _) => thread.host,
            Location::Draft(project, _) => project.host,
            Location::NoProject(host, _) => *host,
        }
    }

    fn thread(&self) -> Option<ThreadRef> {
        match self {
            Location::Thread(thread) | Location::Subagent(thread, _) => Some(*thread),
            Location::Draft(..) | Location::NoProject(..) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TabId(pub(crate) u64);

pub struct Tab {
    id: TabId,
    view: Entity<ThreadView>,
    // Kept while the tab shows something else: it may still be on its way to the host.
    draft: Option<Entity<ThreadView>>,
    // The thread, kept the same way while the tab shows one of its subagents.
    thread: Option<Entity<ThreadView>>,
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

// Not its view, which would stay subscribed and keep sending its queue.
struct ClosedTab {
    id: TabId,
    location: Location,
    ix: usize,
}

fn location_of(view: &Entity<ThreadView>, cx: &App) -> Location {
    match view.read(cx).target() {
        ThreadTarget::Thread(id) => Location::Thread(id),
        ThreadTarget::Draft(project, id) => Location::Draft(project, id),
        ThreadTarget::NoProject(host, id) => Location::NoProject(host, id),
        ThreadTarget::Subagent(id, call) => Location::Subagent(id, call),
    }
}

/// A file to show, beside the tabs.
#[derive(Clone)]
pub struct OpenFile {
    pub client: Client,
    pub root: FileRoot,
    /// In the root, with `/` between names.
    pub path: String,
    /// To go to, counting from 1.
    pub line: Option<u32>,
}

impl OpenFile {
    // `None` if its device isn't paired anymore, or what's saved makes no sense.
    pub fn restore(saved: &SavedFile, cx: &App) -> Option<Self> {
        let client = match &saved.host_id {
            Some(id) => Client::for_host(id.parse().ok()?, cx)?,
            None => Client::local(cx),
        };
        let thread_id = match &saved.thread_id {
            Some(id) => Some(id.parse().ok()?),
            None => None,
        };
        let root = FileRoot {
            project_id: saved.project_id.parse().ok()?,
            thread_id,
        };
        (!saved.path.is_empty()).then(|| Self {
            client,
            root,
            path: saved.path.clone(),
            line: None,
        })
    }
}

/// A file or folder for the agent to look at.
#[derive(Clone)]
pub struct Mention {
    pub client: Client,
    pub root: FileRoot,
    /// In the root, with `/` between names.
    pub path: String,
    pub directory: bool,
    pub lines: Option<LineRange>,
}

#[derive(Clone)]
pub enum WorkspaceEvent {
    /// The active tab, or what it shows, changed.
    ActiveTabChanged,
    /// The workspace doesn't show files itself.
    OpenFile(OpenFile),
    OpenPage(html_page::Page),
}

pub struct Workspace {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    history: History,
    drafts: Entity<Drafts>,
    composer_place: ComposerPlace,
    // Closed by the user, the last one to reopen first.
    closed: Vec<ClosedTab>,
    next_id: u64,
    focus_handle: FocusHandle,
    /// Saved tabs come back once the local host's threads are known; until then nothing is
    /// saved, so a slow start doesn't wipe them.
    restored: bool,
    view_subscriptions: HashMap<EntityId, Subscription>,
    host_subscriptions: HashMap<DeviceId, [Subscription; 2]>,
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
        let hosts = Hosts::global(cx);
        let icons = ProjectIcons::global(cx);
        let drafts = Drafts::global(cx);
        let _subscriptions = [
            cx.observe_in(&hosts, window, |this, _, window, cx| {
                this.sync_hosts(window, cx)
            }),
            cx.observe(&icons, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            tabs: Vec::new(),
            active: None,
            history: History::default(),
            drafts,
            composer_place: ComposerPlace::default(),
            closed: Vec::new(),
            next_id: 0,
            focus_handle: cx.focus_handle(),
            restored: false,
            view_subscriptions: HashMap::new(),
            host_subscriptions: HashMap::new(),
            _subscriptions,
        };
        this.sync_hosts(window, cx);
        if Client::local(cx).host_store().read(cx).is_loaded() {
            this.restore(window, cx);
        }
        this
    }

    // Follows the hosts as they come and go: their stores' events, and the tabs of a host
    // that's gone.
    fn sync_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let clients: Vec<Client> = Hosts::global(cx).read(cx).clients().cloned().collect();
        let gone: HashSet<DeviceId> = (self.host_subscriptions.keys())
            .filter(|id| !clients.iter().any(|client| client.host_id() == **id))
            .copied()
            .collect();
        for client in clients {
            let host = client.host_id();
            if self.host_subscriptions.contains_key(&host) {
                continue;
            }
            let store = client.host_store();
            let subscriptions = [
                cx.subscribe_in(&store, window, move |this, _, event, window, cx| {
                    this.on_host_event(host, event, window, cx)
                }),
                cx.observe(&store, |_, _, cx| cx.notify()),
            ];
            self.host_subscriptions.insert(host, subscriptions);
        }
        if gone.is_empty() {
            return;
        }
        self.host_subscriptions.retain(|id, _| !gone.contains(id));
        let closing = (self.tabs.iter())
            .filter(|tab| gone.contains(&tab.location(cx).host()))
            .map(Tab::id)
            .collect();
        self.remove_tabs(&closing, window, cx);
        cx.notify();
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_index(&self) -> Option<usize> {
        self.index(self.active?)
    }

    // Whether the tabs from last time are back; until then there are none.
    pub fn is_restored(&self) -> bool {
        self.restored
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active_index()?)
    }

    // The active tab's folder on this device; None while it shows another host's thread.
    // The active tab's files: its host's client, the root on that host, and the root's path.
    pub fn active_files(&self, cx: &App) -> Option<(Client, FileRoot, HostPath)> {
        let view = self.active_tab()?.view.read(cx);
        let (root, path) = view.files(cx)?;
        Some((view.client().clone(), root, path))
    }

    pub fn open_file(&mut self, file: OpenFile, cx: &mut Context<Self>) {
        cx.emit(WorkspaceEvent::OpenFile(file));
    }

    /// Puts it in the active tab's message.
    pub fn mention(&self, file: &Mention, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.active_tab().map(|tab| tab.view.clone()) else {
            return;
        };
        let shown = view.read(cx);
        let refused = if matches!(shown.target(), ThreadTarget::Subagent(..)) {
            Some("Subagents don't take messages")
        } else if shown.client().host_id() != file.client.host_id() {
            Some("This file is on another device than the chat")
        } else {
            None
        };
        if let Some(message) = refused {
            Toast::new(ToastKind::Info, message).show(cx);
            return;
        }
        let store = file.client.host_store();
        let Some(folder) = store.read(cx).folder(file.root) else {
            return;
        };
        // The agent would look for a path from another folder in its own.
        let path = match shown.files(cx) {
            Some((_, own)) if own == *folder => file.path.clone(),
            _ => folder.join(&file.path),
        };
        view.update(cx, |view, cx| {
            view.mention_path(&path, file.directory, file.lines, window, cx)
        });
    }

    pub fn active_location(&self, cx: &App) -> Option<Location> {
        Some(self.active_tab()?.location(cx))
    }

    pub fn active_thread(&self, cx: &App) -> Option<ThreadRef> {
        match self.active_location(cx)? {
            Location::Thread(thread) => Some(thread),
            Location::Draft(..) | Location::NoProject(..) | Location::Subagent(..) => None,
        }
    }

    // The active tab's draft, once there's something written on it.
    pub fn active_draft(&self, cx: &App) -> Option<DraftId> {
        match self.active_location(cx)? {
            Location::Draft(_, id) => (self.drafts.read(cx).summary(id)).map(|draft| draft.id),
            Location::NoProject(..) | Location::Thread(_) | Location::Subagent(..) => None,
        }
    }

    pub fn can_go_back(&self, cx: &App) -> bool {
        self.step(true, cx).is_some()
    }

    pub fn can_go_forward(&self, cx: &App) -> bool {
        self.step(false, cx).is_some()
    }

    /// The last tab can't close while it's a draft; that's already the empty state.
    pub fn can_close(&self, id: TabId, cx: &App) -> bool {
        self.tabs.len() > 1
            || self.tab(id).is_some_and(|tab| {
                !matches!(
                    tab.location(cx),
                    Location::Draft(..) | Location::NoProject(..)
                )
            })
    }

    /// Activates the thread's tab if one is open, leaving its subagent if it shows one; otherwise shows it in the active tab, or in
    /// a new tab with `new_tab`.
    pub fn open_thread(
        &mut self,
        thread: ThreadRef,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = Location::Thread(thread);
        if Client::for_host(thread.host, cx).is_none() {
            return;
        }
        if let Some(ix) = self.index_for(to, self.active, cx) {
            let previous = self.step(true, cx).map(|(_, visit)| visit.location);
            match self.active_index() == Some(ix) && previous == Some(to) {
                true => self.go_back(window, cx),
                false => self.go_to(ix, to, window, cx),
            }
        } else if new_tab || self.active.is_none() {
            self.open_tab(to, window, cx);
        } else {
            self.navigate(to, window, cx);
        }
    }

    // Activates the tab showing the subagent if there is one; otherwise shows it in the active
    // tab, from where back leads to its thread.
    pub fn open_subagent(
        &mut self,
        thread: ThreadRef,
        call: ItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = Location::Subagent(thread, call);
        match self.index_of(to, cx) {
            Some(ix) => self.activate(ix, window, cx),
            None if self.active.is_none() => self.open_tab(to, window, cx),
            None => self.navigate(to, window, cx),
        }
    }

    // Activates the tab showing the draft if there is one; otherwise shows it in the active tab,
    // or in a new tab with `new_tab`.
    pub fn open_draft(
        &mut self,
        id: DraftId,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.drafts.read(cx).project(id) else {
            return;
        };
        let to = Location::Draft(project, id);
        if !exists(to, cx) {
            return;
        }
        match self.index_of(to, cx) {
            Some(ix) => self.activate(ix, window, cx),
            None if new_tab || self.active.is_none() => self.open_tab(to, window, cx),
            None => self.navigate(to, window, cx),
        }
    }

    pub fn discard_draft(&mut self, id: DraftId, cx: &mut Context<Self>) {
        let key = DraftKey::New(id);
        let Some(kept) = (self.drafts).update(cx, |drafts, cx| drafts.set(key, None, cx)) else {
            return;
        };
        for view in self.draft_views(id, cx) {
            view.update(cx, |view, cx| view.clear_draft(cx));
        }
        let this = cx.entity().downgrade();
        Toast::new(ToastKind::Info, "Draft discarded")
            .action("Undo", move |_, cx| {
                this.update(cx, |this, cx| this.restore_draft(id, kept, cx))
                    .ok();
            })
            .show(cx);
    }

    // As another one if its view has been written in since.
    fn restore_draft(&mut self, id: DraftId, kept: Kept, cx: &mut Context<Self>) {
        let taken = self.drafts.read(cx).has(DraftKey::New(id));
        let id = if taken { DraftId::generate() } else { id };
        self.drafts.update(cx, |drafts, cx| {
            drafts.set(DraftKey::New(id), Some(kept), cx);
        });
        for view in self.draft_views(id, cx) {
            view.update(cx, |view, cx| view.load_draft(cx));
        }
    }

    fn draft_views(&self, id: DraftId, cx: &App) -> Vec<Entity<ThreadView>> {
        (self.tabs.iter())
            .flat_map(|tab| std::iter::once(&tab.view).chain(&tab.draft))
            .filter(|view| matches!(location_of(view, cx), Location::Draft(_, of) if of == id))
            .cloned()
            .collect()
    }

    // Shows a blank draft for the project and focuses its composer: in the active tab if that's
    // a draft, or else in any tab with a blank one. What's written on a draft stays with it.
    // Nothing exists on the host until the first message is sent.
    pub fn new_thread(&mut self, project: ProjectRef, window: &mut Window, cx: &mut Context<Self>) {
        let to = Location::Draft(project, DraftId::generate());
        if Client::for_host(project.host, cx).is_none() {
            return;
        }
        if let Some(view) = self.without_project(cx) {
            view.update(cx, |view, cx| view.move_draft(project, cx));
            self.focus_active(window, cx);
            return;
        }
        let is_blank = |tab: &Tab| tab.view.read(cx).is_blank(cx);
        let reuse = self
            .active_index()
            .filter(|ix| self.tabs[*ix].view.read(cx).can_move())
            .or_else(|| self.tabs.iter().position(is_blank));
        match reuse {
            Some(ix) => {
                let tab = &self.tabs[ix];
                let shown = tab.location(cx);
                let is_it =
                    is_blank(tab) && matches!(shown, Location::Draft(of, _) if of == project);
                self.go_to(ix, if is_it { shown } else { to }, window, cx);
            }
            None => self.open_tab(to, window, cx),
        }
        self.focus_active(window, cx);
    }

    pub fn new_thread_with_text(
        &mut self,
        project: ProjectRef,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_thread(project, window, cx);
        let shows_it =
            |tab: &&Tab| matches!(tab.location(cx), Location::Draft(of, _) if of == project);
        let Some(view) = (self.active_tab().filter(shows_it)).map(|tab| tab.view.clone()) else {
            return;
        };
        if view.read(cx).is_blank(cx) {
            view.update(cx, |view, cx| view.write_draft(text, cx));
        }
    }

    // A draft in a new tab that goes on from the end of `turn`. Without one, from the last turn
    // that's over.
    pub fn continue_thread(
        &mut self,
        thread: ThreadRef,
        turn: Option<TurnId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = Client::for_host(thread.host, cx) else {
            return;
        };
        let Some(turn_id) = turn else {
            let loaded = client.load_thread(thread.thread, cx);
            cx.spawn_in(window, async move |this, cx| {
                let store = match loaded.await {
                    Ok(store) => store,
                    Err(err) => {
                        tracing::warn!(%thread, "couldn't load the thread to continue it: {err}");
                        return;
                    }
                };
                this.update_in(cx, |this, window, cx| {
                    let turn = store.read(cx).last_finished_turn();
                    if turn.is_some() {
                        this.continue_thread(thread, turn, window, cx);
                        return;
                    }
                    Toast::new(ToastKind::Info, "There's no context to hand off yet").show(cx);
                })
                .ok();
            })
            .detach();
            return;
        };
        let host = client.host_store();
        let Some(project_id) = (host.read(cx).thread(thread.thread)).map(|t| t.project_id) else {
            return;
        };
        let to = Location::Draft(client.project_ref(project_id), DraftId::generate());
        self.open_tab(to, window, cx);
        let from = ForkedFrom {
            thread_id: thread.thread,
            turn_id,
        };
        if let Some(tab) = self.active_tab().filter(|tab| tab.location(cx) == to) {
            (tab.view.clone()).update(cx, |view, cx| view.continue_from(from, cx));
        }
        self.focus_active(window, cx);
    }

    /// Makes the tab at `ix` active. Focus follows if it was in the workspace, since the old
    /// tab is leaving the tree; anywhere else (the sidebar) it stays.
    pub fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(ix) {
            self.go_to(ix, tab.location(cx), window, cx);
        }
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

    fn travel(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((at, visit)) = self.step(back, cx) else {
            return;
        };
        let Some(ix) = self.tab_for(visit, cx) else {
            return;
        };
        if self.show_in(ix, visit.location, window, cx) {
            self.history.go_to(at);
            self.changed(true, cx);
        }
    }

    fn step(&self, back: bool, cx: &App) -> Option<(usize, Visit)> {
        (self.history).step(back, |visit| self.tab_for(visit, cx).is_some())
    }

    // Where going back or forward to the visit shows it: the tab that has it now, else the one
    // that had it. Nowhere if that one is closed.
    fn tab_for(&self, visit: Visit, cx: &App) -> Option<usize> {
        if !exists(visit.location, cx) {
            return None;
        }
        self.index_for(visit.location, Some(visit.tab), cx)
            .or_else(|| self.index(visit.tab))
    }

    // The tab showing the location, or else its thread or one of that one's subagents. Of
    // several, `first` if it's one of them.
    fn index_for(&self, location: Location, first: Option<TabId>, cx: &App) -> Option<usize> {
        let first = first.and_then(|id| self.index(id));
        let find = |shows: &dyn Fn(Location) -> bool| {
            (first.into_iter().chain(0..self.tabs.len()))
                .find(|ix| shows(self.tabs[*ix].location(cx)))
        };
        let thread = location.thread();
        find(&|shown| shown == location)
            .or_else(|| find(&|shown| thread.is_some() && shown.thread() == thread))
    }

    fn navigate(&mut self, to: Location, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active_index() {
            self.go_to(ix, to, window, cx);
        }
    }

    fn go_to(&mut self, ix: usize, to: Location, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_index() == Some(ix) && self.tabs[ix].location(cx) == to {
            return;
        }
        if self.show_in(ix, to, window, cx) {
            self.changed(true, cx);
        }
    }

    // Callers call `changed`, which puts it in the history.
    fn show_in(
        &mut self,
        ix: usize,
        to: Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let follow = self.focus_handle.contains_focused(window, cx);
        if self.tabs[ix].location(cx) != to && !self.show(ix, to, window, cx) {
            return false;
        }
        self.active = Some(self.tabs[ix].id);
        if follow {
            self.tabs[ix].focus(window, cx);
        }
        true
    }

    fn open_tab(&mut self, location: Location, window: &mut Window, cx: &mut Context<Self>) {
        let follow = self.focus_handle.contains_focused(window, cx);
        let Some(view) = self.view_for(location, window, cx) else {
            return;
        };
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
            thread: None,
        });
        id
    }

    /// Swaps the tab's view for one showing `to`, keeping a draft it leaves, or a thread it
    /// leaves for one of its subagents.
    fn show(
        &mut self,
        ix: usize,
        to: Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tab = &mut self.tabs[ix];
        let kept = (tab.thread).take_if(|view| location_of(view, cx) == to);
        let view = match kept {
            Some(view) => view,
            None => match self.view_for(to, window, cx) {
                Some(view) => view,
                None => return false,
            },
        };
        let old = std::mem::replace(&mut self.tabs[ix].view, view);
        let subagent_of = match to {
            Location::Subagent(thread, _) => Some(Location::Thread(thread)),
            _ => None,
        };
        let from = location_of(&old, cx);
        let tab = &mut self.tabs[ix];
        let left = (tab.thread).take_if(|thread| Some(location_of(thread, cx)) != subagent_of);
        let stale = match from {
            Location::Draft(..) => tab.draft.replace(old),
            _ if Some(from) == subagent_of => tab.thread.replace(old),
            _ => Some(old),
        };
        for view in left.into_iter().chain(stale) {
            self.release(&view);
        }
        true
    }

    // The draft's view if some tab still has it, so there's one of each.
    fn view_for(
        &mut self,
        location: Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ThreadView>> {
        (self.tabs.iter_mut())
            .find_map(|tab| (tab.draft).take_if(|view| location_of(view, cx) == location))
            .or_else(|| self.create_view(location, window, cx))
    }

    fn create_view(
        &mut self,
        location: Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ThreadView>> {
        // It may have moved since a tab's history noted it.
        let location = match location {
            Location::Draft(project, id) => {
                let now = self.drafts.read(cx).project(id);
                Location::Draft(now.unwrap_or(project), id)
            }
            location => location,
        };
        let client = Client::for_host(location.host(), cx)?;
        let view = match location {
            Location::Thread(thread) => {
                cx.new(|cx| ThreadView::new(client, thread.thread, window, cx))
            }
            Location::Subagent(thread, call) => {
                cx.new(|cx| ThreadView::subagent(client, thread.thread, call, window, cx))
            }
            Location::Draft(_, id) | Location::NoProject(_, id) => {
                let project = match location {
                    Location::Draft(project, _) => Some(project.project),
                    _ => None,
                };
                let settings = cx.settings();
                let harness = HarnessId::new(settings.default_harness.clone());
                let worktree = settings.default_worktree;
                cx.new(|cx| {
                    ThreadView::open_draft(client, project, id, harness, worktree, window, cx)
                })
            }
        };
        let place = self.composer_place.clone();
        view.update(cx, |view, _| view.share_composer_place(place));
        let mut subscription = cx.subscribe_in(&view, window, Self::on_view_event);
        // Its title and status come from the view, for the tab bar.
        if let Location::Subagent(..) = location {
            let observing = cx.observe(&view, |_, _, cx| cx.notify());
            subscription = Subscription::join(subscription, observing);
        }
        self.view_subscriptions
            .insert(view.entity_id(), subscription);
        Some(view)
    }

    fn release(&mut self, view: &Entity<ThreadView>) {
        self.view_subscriptions.remove(&view.entity_id());
    }

    fn on_view_event(
        &mut self,
        view: &Entity<ThreadView>,
        event: &ThreadViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match *event {
            ThreadViewEvent::OpenFile { ref path, line } => {
                let (client, files) = {
                    let view = view.read(cx);
                    (view.client().clone(), view.files(cx))
                };
                if let Some((root, _)) = files {
                    let path = path.clone();
                    let file = OpenFile {
                        client,
                        root,
                        path,
                        line,
                    };
                    self.open_file(file, cx);
                }
                return;
            }
            ThreadViewEvent::OpenPage(ref page) => {
                return cx.emit(WorkspaceEvent::OpenPage(page.clone()));
            }
            ThreadViewEvent::OpenSubagent(thread, call) => {
                return self.open_subagent(thread, call, window, cx);
            }
            ThreadViewEvent::OpenThread(thread) => {
                return self.open_thread(thread, false, window, cx);
            }
            ThreadViewEvent::Continue(thread, turn) => {
                return self.continue_thread(thread, Some(turn), window, cx);
            }
            ThreadViewEvent::Created { draft, thread, .. } => {
                self.history.replace_draft(draft, Location::Thread(thread));
            }
            ThreadViewEvent::Moved => {
                let location = location_of(view, cx);
                if let Location::Draft(_, draft) = location {
                    self.history.replace_draft(draft, location);
                }
            }
        }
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
        self.remember_closed(&closing, cx);
        self.remove_tabs(&closing, window, cx);
    }

    // From the right, so that reopening goes from the left and every index is right again.
    fn remember_closed(&mut self, ids: &HashSet<TabId>, cx: &mut Context<Self>) {
        for (ix, tab) in self.tabs.iter().enumerate().rev() {
            if !ids.contains(&tab.id) {
                continue;
            }
            let location = tab.location(cx);
            if tab.view.read(cx).is_blank(cx) && !self.history.showed_more(tab.id, location) {
                continue;
            }
            self.closed.push(ClosedTab {
                id: tab.id,
                location,
                ix,
            });
        }
        let excess = self.closed.len().saturating_sub(CLOSED_LIMIT);
        self.closed.drain(..excess);
    }

    // Not one that's open again.
    fn can_reopen(&self, closed: &ClosedTab, cx: &App) -> bool {
        exists(closed.location, cx) && self.index_of(closed.location, cx).is_none()
    }

    pub fn can_reopen_tab(&self, cx: &App) -> bool {
        self.closed.iter().any(|closed| self.can_reopen(closed, cx))
    }

    pub fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let closed = loop {
            match self.closed.pop() {
                Some(closed) if self.can_reopen(&closed, cx) => break closed,
                Some(_) => {}
                None => return,
            }
        };
        let Some(view) = self.view_for(closed.location, window, cx) else {
            return;
        };
        let id = self.push_tab(view);
        self.history.replace_tab(closed.id, id);
        if let Some(tab) = self.tabs.pop() {
            self.tabs.insert(closed.ix.min(self.tabs.len()), tab);
        }
        self.active = Some(id);
        self.changed(true, cx);
        self.focus_active(window, cx);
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
            for kept in tab.draft.iter().chain(&tab.thread) {
                self.release(kept);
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

    fn without_project(&self, cx: &App) -> Option<Entity<ThreadView>> {
        (self.tabs.iter())
            .find(|tab| matches!(tab.location(cx), Location::NoProject(..)))
            .map(|tab| tab.view.clone())
    }

    /// Opens a draft when there are no tabs, for `project` if it still exists or else the
    /// first project. With no projects it has none, and moves to the first that comes.
    // Prefers this device's projects, then the other hosts' in order.
    fn ensure_tab(
        &mut self,
        project: Option<ProjectRef>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let waiting = self.without_project(cx);
        if !self.restored || (waiting.is_none() && !self.tabs.is_empty()) {
            return;
        }
        let id = DraftId::generate();
        let first = || {
            let hosts = Hosts::global(cx).read(cx);
            hosts.clients().find_map(|client| {
                let project = client.host_store().read(cx).projects().first()?.id;
                Some(client.project_ref(project))
            })
        };
        let project = project
            .filter(|project| exists(Location::Draft(*project, id), cx))
            .or_else(first);
        if let Some(view) = waiting {
            if let Some(project) = project {
                view.update(cx, |view, cx| view.move_draft(project, cx));
            }
            return;
        }
        let location = match project {
            Some(project) => Location::Draft(project, id),
            None => Location::NoProject(Client::local(cx).host_id(), id),
        };
        let Some(view) = self.create_view(location, window, cx) else {
            return;
        };
        self.active = Some(self.push_tab(view));
        self.changed(true, cx);
    }

    fn project_of(&self, tab: &Tab, cx: &App) -> Option<ProjectRef> {
        match tab.location(cx) {
            Location::Draft(project, _) => Some(project),
            Location::NoProject(..) => None,
            Location::Thread(thread) | Location::Subagent(thread, _) => {
                let client = tab.view.read(cx).client();
                let store = client.host_store().read(cx);
                Some(client.project_ref(store.thread(thread.thread)?.project_id))
            }
        }
    }

    fn changed(&mut self, active_changed: bool, cx: &mut Context<Self>) {
        let shown = self.active_tab().map(|tab| Visit {
            tab: tab.id,
            location: tab.location(cx),
        });
        if let Some(visit) = shown {
            self.history.record(visit);
        }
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
        host: DeviceId,
        event: &HostStoreEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.restored {
            if Client::local(cx).host_store().read(cx).is_loaded() {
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
            self.close_missing(host, window, cx);
        }
        self.ensure_tab(None, window, cx);
    }

    /// Closes the tabs of threads, and the drafts of projects, the host no longer has. Only
    /// that host's tabs: another host's snapshot says nothing about them.
    fn close_missing(&mut self, host: DeviceId, window: &mut Window, cx: &mut Context<Self>) {
        let missing = self
            .tabs
            .iter()
            .map(|tab| tab.location(cx))
            .zip(self.tabs.iter().map(Tab::id))
            .filter(|(location, _)| location.host() == host && !exists(*location, cx))
            .map(|(_, id)| id)
            .collect::<HashSet<_>>();
        self.remove_tabs(&missing, window, cx);
    }

    /// Reopens the tabs saved in the device settings, skipping threads and projects that are
    /// gone and hosts this device no longer knows. Tabs opened in the meantime stay, after the
    /// restored ones.
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restored = true;
        let saved = cx.device_settings().tabs.clone();
        let local = Client::local(cx).host_id();
        let mut seen: HashSet<Location> = self.tabs.iter().map(|tab| tab.location(cx)).collect();
        let mut locations = Vec::new();
        let mut saved_active = None;
        for (ix, tab) in saved.open.iter().enumerate() {
            let host = |id: &Option<String>| match id {
                None => Some(local),
                Some(id) => id.parse().ok(),
            };
            let location = match tab {
                SavedTab::Thread { thread_id, host_id } => (host(host_id)
                    .zip(thread_id.parse().ok()))
                .map(|(host, thread)| Location::Thread(ThreadRef { host, thread })),
                SavedTab::Draft {
                    project_id,
                    draft_id,
                    host_id,
                } => (host(host_id).zip(project_id.parse().ok())).map(|(host, project)| {
                    let id = draft_id.as_ref().and_then(|id| id.parse().ok());
                    let id = id.unwrap_or_else(DraftId::generate);
                    Location::Draft(ProjectRef { host, project }, id)
                }),
                SavedTab::Subagent {
                    thread_id,
                    call_id,
                    host_id,
                } => (host(host_id).zip(thread_id.parse().ok()))
                    .zip(call_id.parse().ok())
                    .map(|((host, thread), call)| {
                        Location::Subagent(ThreadRef { host, thread }, call)
                    }),
                SavedTab::Unknown => None,
            };
            let Some(location) = location else {
                continue;
            };
            if !exists(location, cx) || !seen.insert(location) {
                continue;
            }
            if saved.active == Some(ix) {
                saved_active = Some(locations.len());
            }
            locations.push(location);
        }

        let mut restored = Vec::new();
        for location in locations {
            if let Some(view) = self.create_view(location, window, cx) {
                restored.push(self.push_tab(view));
            }
        }
        let tabs = std::mem::take(&mut self.tabs);
        let (front, rest): (Vec<Tab>, Vec<Tab>) =
            tabs.into_iter().partition(|tab| restored.contains(&tab.id));
        self.tabs = front.into_iter().chain(rest).collect();
        if self.active.is_none() {
            self.active = saved_active
                .filter(|ix| *ix < restored.len())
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
        let local = Client::local(cx).host_id();
        let host_id = |host: DeviceId| (host != local).then(|| host.to_string());
        let open: Vec<SavedTab> = self
            .tabs
            .iter()
            .filter_map(|tab| match tab.location(cx) {
                Location::Thread(thread) => Some(SavedTab::Thread {
                    thread_id: thread.thread.to_string(),
                    host_id: host_id(thread.host),
                }),
                Location::Draft(project, id) => Some(SavedTab::Draft {
                    project_id: project.project.to_string(),
                    draft_id: Some(id.to_string()),
                    host_id: host_id(project.host),
                }),
                Location::Subagent(thread, call) => Some(SavedTab::Subagent {
                    thread_id: thread.thread.to_string(),
                    call_id: call.to_string(),
                    host_id: host_id(thread.host),
                }),
                Location::NoProject(..) => None,
            })
            .collect();
        let state = TabsState {
            active: self.active_index().filter(|ix| *ix < open.len()),
            open,
        };
        cx.update_device_settings(|settings| settings.tabs = state);
    }
}

// Whether the location is still there. A host that hasn't sent its threads yet keeps its
// tabs until it does; a host this device doesn't know has none.
fn exists(location: Location, cx: &App) -> bool {
    let Some(client) = Client::for_host(location.host(), cx) else {
        return false;
    };
    let store = client.host_store().read(cx);
    if !store.is_loaded() {
        return true;
    }
    match location {
        Location::Thread(thread) | Location::Subagent(thread, _) => {
            store.thread(thread.thread).is_some()
        }
        Location::Draft(project, _) => store.project(project.project).is_some(),
        Location::NoProject(..) => true,
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let content = match self.active_tab() {
            Some(tab) => tab.view.clone().into_any_element(),
            None => {
                self.composer_place.clear();
                div().into_any_element()
            }
        };
        div()
            .track_focus(&self.focus_handle)
            .size_full()
            .child(content)
    }
}
