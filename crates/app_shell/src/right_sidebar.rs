mod panel;

use client::Client;
use file_view::{FileKey, FileView, FileViewEvent, Unsaved};
use git_history::{Ask, ChangesView, HistoryEvent, HistoryView};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder, px,
};
use html_page::{HtmlPage, Page};
use protocol::{DeviceId, FileRoot, HostPath};
use settings::{SavedFile, SavedTerminal, Settings};
use terminal::{TerminalView, TerminalViewEvent};
use theme::{ActiveTheme, ThemeColors};
use ui::{
    Button, ButtonVariant, Color, ContextMenu, DropdownMenu, FileIcon, Icon, IconName, IconSize,
    Menu, MenuItem, Modal, ModalWidth, SansFont, Side, Text, TextSize, Tooltip, TooltipExt,
    keys_text,
};
use workspace::{Mention, OpenFile, Workspace};

pub use panel::PanelKind;

use crate::CloseTab;

const CONTEXT: &str = "RightSidebar";
const DEFAULT_TABS: &[PanelKind] = &[PanelKind::Terminal];
const TAB_STRIP_HEIGHT: gpui::Pixels = px(40.);
// More than the palette lists, as it leaves out those whose project is gone.
const RECENT_FILES: usize = 30;
const EMPTY_ROW_GROUP: &str = "right-sidebar-empty-row";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PanelTabId(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilePlace {
    pub host: DeviceId,
    pub root: FileRoot,
    // In the root, with `/` between names.
    pub path: String,
}

impl FilePlace {
    fn restore(saved: &SavedFile, cx: &App) -> Option<Self> {
        let file = OpenFile::restore(saved, cx)?;
        Some(Self {
            host: file.client.host_id(),
            root: file.root,
            path: file.path,
        })
    }

    fn save(&self, cx: &App) -> SavedFile {
        let local = Client::local(cx).host_id();
        SavedFile {
            host_id: (self.host != local).then(|| self.host.to_string()),
            project_id: self.root.project_id.to_string(),
            thread_id: self.root.thread_id.map(|id| id.to_string()),
            path: self.path.clone(),
        }
    }

    fn key(&self) -> FileKey {
        FileKey {
            host: self.host,
            root: self.root,
            path: self.path.clone(),
        }
    }

    fn from_key(FileKey { host, root, path }: FileKey) -> Self {
        Self { host, root, path }
    }

    // Whether the file tree shows this project or worktree.
    pub(crate) fn is_in_tree(&self, cx: &App) -> bool {
        let files = Workspace::global(cx).read(cx).active_files(cx);
        files.is_some_and(|(client, root, _)| (client.host_id(), root) == (self.host, self.root))
    }

    // Whether the device, the project and the worktree are still there. A host that hasn't
    // sent its projects yet may still have it.
    fn exists(&self, cx: &App) -> bool {
        Client::for_host(self.host, cx).is_some_and(|client| {
            let store = client.host_store().read(cx);
            !store.is_loaded() || store.folder(self.root).is_some()
        })
    }
}

// Where a terminal's shell is, for a new one after a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TerminalPlace {
    host: DeviceId,
    // `None` for the home folder.
    root: Option<FileRoot>,
    folder: Option<HostPath>,
}

impl TerminalPlace {
    // `None` if its device isn't paired anymore, or what's saved makes no sense.
    fn restore(saved: &SavedTerminal, cx: &App) -> Option<Self> {
        let host = match &saved.host_id {
            Some(id) => id.parse().ok()?,
            None => Client::local(cx).host_id(),
        };
        Client::for_host(host, cx)?;
        let thread_id = match &saved.thread_id {
            Some(id) => Some(id.parse().ok()?),
            None => None,
        };
        let root = match &saved.project_id {
            Some(id) => Some(FileRoot {
                project_id: id.parse().ok()?,
                thread_id,
            }),
            None => None,
        };
        Some(Self {
            host,
            root,
            folder: saved.folder.clone().map(HostPath::from),
        })
    }

    fn save(&self, cx: &App) -> SavedTerminal {
        let local = Client::local(cx).host_id();
        let thread_id = self.root.and_then(|root| root.thread_id);
        SavedTerminal {
            host_id: (self.host != local).then(|| self.host.to_string()),
            project_id: self.root.map(|root| root.project_id.to_string()),
            thread_id: thread_id.map(|id| id.to_string()),
            folder: self.folder.as_ref().map(|folder| folder.0.clone()),
        }
    }
}

enum Place {
    File(FilePlace),
    Terminal(TerminalPlace),
}

struct FileTab {
    place: FilePlace,
    // To go to once it's shown.
    line: Option<u32>,
    // From when the tab is first shown.
    view: Option<Entity<FileView>>,
}

pub struct PanelTab {
    id: PanelTabId,
    kind: PanelKind,
    number: usize,
    // From when the tab is first shown, so shells only start once they're wanted.
    terminal: Option<Entity<TerminalView>>,
    // From when it has a shell, or had one before a restart.
    terminal_place: Option<TerminalPlace>,
    file: Option<FileTab>,
    // Also from when it's first shown.
    changes: Option<Entity<ChangesView>>,
    history: Option<Entity<HistoryView>>,
    page: Option<Entity<HtmlPage>>,
}

impl PanelTab {
    pub fn id(&self) -> PanelTabId {
        self.id
    }

    pub fn kind(&self) -> PanelKind {
        self.kind
    }

    fn is_unsaved(&self, unsaved: &Unsaved) -> bool {
        (self.file.as_ref()).is_some_and(|file| unsaved.has(&file.place.key()))
    }

    pub fn title(&self, cx: &App) -> SharedString {
        let terminal = self.terminal.as_ref();
        if let Some(title) = terminal.and_then(|terminal| terminal.read(cx).title()) {
            return title.clone();
        }
        if let Some(file) = &self.file {
            let path = &file.place.path;
            return path.rsplit('/').next().unwrap_or(path).to_owned().into();
        }
        if let Some(page) = &self.page {
            return page.read(cx).page().title.clone();
        }
        match self.number {
            1 => self.kind.label().into(),
            n => format!("{} {n}", self.kind.label()).into(),
        }
    }
}

pub struct RightSidebar {
    tabs: Vec<PanelTab>,
    active: Option<usize>,
    next_id: u64,
    strip_scroll: ScrollHandle,
    focus_handle: FocusHandle,
    // Tabs to close whose files aren't saved, asked about one by one.
    closing: Vec<PanelTabId>,
    asking: bool,
    // The dialog's, which it keeps while it fades.
    asked_about: SharedString,
}

// From one of its files or changes, for the chat.
impl EventEmitter<Mention> for RightSidebar {}

// About a commit, for a new chat.
impl EventEmitter<Ask> for RightSidebar {}

// For the file tree to show.
pub(crate) struct RevealInTree(pub FilePlace);

impl EventEmitter<RevealInTree> for RightSidebar {}

// Its last tab was closed.
pub(crate) struct Emptied;

impl EventEmitter<Emptied> for RightSidebar {}

impl Focusable for RightSidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl RightSidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let saved = &cx.device_settings().workbench;
        let saved_active = saved.right_active_tab;
        let mut files = saved.right_files.iter();
        let mut terminals = saved.right_terminals.iter();
        let tabs: Vec<(Option<usize>, PanelKind, Option<Place>)> = match &saved.right_tabs {
            Some(ids) => (ids.iter().enumerate())
                .filter_map(|(ix, id)| {
                    let kind = PanelKind::from_id(id)?;
                    let place = match kind {
                        PanelKind::File => {
                            let place = FilePlace::restore(files.next()?, cx);
                            Some(Place::File(place.filter(|place| place.exists(cx))?))
                        }
                        PanelKind::Terminal => (terminals.next())
                            .and_then(|saved| TerminalPlace::restore(saved.as_ref()?, cx))
                            .map(Place::Terminal),
                        PanelKind::Changes | PanelKind::History => None,
                        PanelKind::Page => return None,
                    };
                    Some((Some(ix), kind, place))
                })
                .collect(),
            None => (DEFAULT_TABS.iter())
                .map(|kind| (None, *kind, None))
                .collect(),
        };

        let mut this = Self {
            tabs: Vec::new(),
            active: None,
            next_id: 0,
            strip_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            closing: Vec::new(),
            asking: false,
            asked_about: SharedString::default(),
        };
        for (saved_ix, kind, place) in tabs {
            if saved_ix.is_some() && saved_ix == saved_active {
                this.active = Some(this.tabs.len());
            }
            this.push(kind, place);
        }
        if this.active.is_none() && !this.tabs.is_empty() {
            this.active = Some(0);
        }
        // The active tab's folder is where a shell starts. It also notifies when a host's
        // projects come in.
        cx.observe(&Workspace::global(cx), |this, workspace, cx| {
            this.drop_gone_files(cx);
            let waiting = this.active_tab().is_some_and(|tab| match &tab.file {
                Some(file) => file.view.is_none(),
                None => tab.kind == PanelKind::Terminal && tab.terminal.is_none(),
            });
            if waiting && workspace.read(cx).is_restored() {
                cx.notify();
            }
        })
        .detach();
        let unsaved = Unsaved::global(cx);
        cx.observe(&unsaved, |_, _, cx| cx.notify()).detach();
        this
    }

    pub fn tabs(&self) -> &[PanelTab] {
        &self.tabs
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&PanelTab> {
        self.tabs.get(self.active?)
    }

    pub fn open(&mut self, kind: PanelKind, window: &mut Window, cx: &mut Context<Self>) {
        self.push(kind, None);
        self.active = Some(self.tabs.len() - 1);
        self.save(cx);
        self.focus_active(window, cx);
    }

    // What the active tab shows, if that's a file.
    pub(crate) fn active_file(&self) -> Option<&FilePlace> {
        Some(&self.active_tab()?.file.as_ref()?.place)
    }

    // Goes to the file's tab if it has one.
    pub fn open_file(&mut self, file: OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let OpenFile {
            client,
            root,
            path,
            line,
        } = file;
        let place = FilePlace {
            host: client.host_id(),
            root,
            path,
        };
        let open = (self.tabs.iter())
            .position(|tab| (tab.file.as_ref()).is_some_and(|file| file.place == place));
        let ix = open.unwrap_or_else(|| {
            self.push(PanelKind::File, Some(Place::File(place)));
            self.tabs.len() - 1
        });
        if let (Some(line), Some(file)) = (line, &mut self.tabs[ix].file) {
            match &file.view {
                Some(view) => view.update(cx, |view, cx| view.go_to_line(line, cx)),
                None => file.line = Some(line),
            }
        }
        self.activate(self.tabs[ix].id, window, cx);
    }

    // Goes to the page's tab if it has one.
    pub fn open_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let open = (self.tabs.iter()).position(|tab| {
            (tab.page.as_ref()).is_some_and(|open| open.read(cx).page().key == page.key)
        });
        let ix = open.unwrap_or_else(|| {
            self.push(PanelKind::Page, None);
            self.tabs.len() - 1
        });
        if open.is_none() {
            self.tabs[ix].page = Some(cx.new(|cx| HtmlPage::new(page, window, cx)));
        }
        self.activate(self.tabs[ix].id, window, cx);
    }

    pub fn activate(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.index_of(id)
            && self.active != Some(ix)
        {
            self.active = Some(ix);
            self.save(cx);
        }
        if let Some(place) = self.active_file() {
            let file = place.save(cx);
            cx.update_device_settings(|settings| {
                let recent = &mut settings.workbench.recent_files;
                recent.retain(|other| *other != file);
                recent.insert(0, file);
                recent.truncate(RECENT_FILES);
            });
        }
        self.focus_active(window, cx);
    }

    // The tree marks the file on screen, so it goes to the tab too.
    fn reveal_in_tree(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        self.activate(id, window, cx);
        if let Some(place) = self.active_file().cloned() {
            cx.emit(RevealInTree(place));
        }
    }

    // Renamed in the file tree. Its tab goes along, or a file in it does.
    pub(crate) fn file_moved(&mut self, from: &FilePlace, to: &str, cx: &mut Context<Self>) {
        let from = from.key();
        for file in self.tabs.iter_mut().filter_map(|tab| tab.file.as_mut()) {
            if let Some(key) = file.place.key().moved(&from, to) {
                file.place = FilePlace::from_key(key);
                // Another opens in its place, with the edits.
                file.view = None;
            }
        }
        Unsaved::global(cx).update(cx, |unsaved, cx| unsaved.moved(&from, to, cx));
        let mut recent: Vec<SavedFile> = Vec::new();
        for saved in &cx.device_settings().workbench.recent_files {
            let moved = FilePlace::restore(saved, cx)
                .and_then(|place| place.key().moved(&from, to))
                .map(|key| FilePlace::from_key(key).save(cx));
            let file = moved.unwrap_or_else(|| saved.clone());
            if !recent.contains(&file) {
                recent.push(file);
            }
        }
        cx.update_device_settings(|settings| settings.workbench.recent_files = recent);
        self.save(cx);
    }

    // Whether the focus is in a tab of this kind.
    pub(crate) fn is_focused(&self, kind: PanelKind, window: &Window, cx: &App) -> bool {
        let Some(tab) = self.active_tab().filter(|tab| tab.kind == kind) else {
            return false;
        };
        let focus = match (&tab.terminal, &tab.changes, &tab.history) {
            (Some(terminal), ..) => terminal.focus_handle(cx),
            (_, Some(changes), _) => changes.focus_handle(cx),
            (.., Some(history)) => history.focus_handle(cx),
            _ => return false,
        };
        focus.contains_focused(window, cx)
    }

    // Goes to a tab of this kind, a new one if there's none.
    pub(crate) fn show(&mut self, kind: PanelKind, window: &mut Window, cx: &mut Context<Self>) {
        let is_one = |tab: &&PanelTab| tab.kind == kind;
        let active = self.active_tab().filter(is_one);
        match active.or_else(|| self.tabs.iter().find(is_one)) {
            Some(tab) => self.activate(tab.id, window, cx),
            None => self.open(kind, window, cx),
        }
    }

    fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active {
            // There's a line between any two.
            self.strip_scroll.scroll_to_item(ix * 2);
        }
        let focus = if let Some(file) = self.active_file_view(window, cx) {
            file.focus_handle(cx)
        } else if let Some(terminal) = self.active_terminal(window, cx) {
            terminal.focus_handle(cx)
        } else if let Some(changes) = self.active_changes(window, cx) {
            changes.focus_handle(cx)
        } else if let Some(history) = self.active_history(window, cx) {
            history.focus_handle(cx)
        } else if let Some(page) = self.active_tab().and_then(|tab| tab.page.as_ref()) {
            page.focus_handle(cx)
        } else {
            self.focus_handle.clone()
        };
        window.focus(&focus, cx);
    }

    // The active tab's file, read from when it's first shown. `None` while this device's own
    // host is still starting; another that can't be reached is the view's to tell.
    fn active_file_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<FileView>> {
        let tab = self.tabs.get_mut(self.active?)?;
        let file = tab.file.as_mut()?;
        if file.view.is_some() {
            return file.view.clone();
        }
        let FilePlace { host, root, path } = file.place.clone();
        let client = Client::for_host(host, cx)?;
        if client.is_local() && !client.host_store().read(cx).is_loaded() {
            return None;
        }
        let line = file.line.take();
        let id = tab.id;
        let mention = Mention {
            client: client.clone(),
            root,
            path: path.clone(),
            directory: false,
            lines: None,
        };
        let view = cx.new(|cx| FileView::new(client, root, path, line, window, cx));
        cx.subscribe_in(
            &view,
            window,
            move |this, _, event, window, cx| match event {
                FileViewEvent::AddToChat(lines) => cx.emit(Mention {
                    lines: *lines,
                    ..mention.clone()
                }),
                FileViewEvent::Open(place) => {
                    let file = OpenFile {
                        client: mention.client.clone(),
                        root,
                        path: place.path.clone(),
                        line: place.line,
                    };
                    this.open_file(file, window, cx);
                }
                FileViewEvent::Saved => this.close_saved(id, window, cx),
                FileViewEvent::SaveFailed => this.keep_open(window, cx),
            },
        )
        .detach();
        file.view = Some(view.clone());
        Some(view)
    }

    // The active tab's terminal, started where it was before a restart, or else in the folder of
    // the workspace's active tab. `None` while it's not known yet if that's there.
    fn active_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TerminalView>> {
        let tab = self.tabs.get(self.active?)?;
        if tab.kind != PanelKind::Terminal || tab.terminal.is_some() {
            return tab.terminal.clone();
        }
        let id = tab.id;
        let before = tab.terminal_place.as_ref().and_then(|place| {
            let client = Client::for_host(place.host, cx)?;
            Some((client, place.root, place.folder.clone()))
        });
        let before = match before {
            Some((client, root, folder)) => {
                let store = client.host_store().read(cx);
                if client.is_local() && !store.is_loaded() {
                    return None;
                }
                let gone =
                    store.is_loaded() && root.is_some_and(|root| store.folder(root).is_none());
                (!gone).then_some((client, root, folder))
            }
            None => None,
        };
        let workspace = Workspace::global(cx).read(cx);
        let (client, root, folder) = match (before, workspace.active_files(cx)) {
            (Some(before), _) => before,
            (None, Some((client, root, _))) => (client, Some(root), None),
            (None, None) if workspace.is_restored() => (Client::local(cx), None, None),
            (None, None) => return None,
        };
        let place = TerminalPlace {
            host: client.host_id(),
            root,
            folder: folder.clone(),
        };
        let terminal = cx.new(|cx| TerminalView::new(client, root, folder, window, cx));
        cx.subscribe_in(
            &terminal,
            window,
            move |this, terminal, event, window, cx| match event {
                TerminalViewEvent::TitleChanged => cx.notify(),
                TerminalViewEvent::FolderChanged => {
                    let folder = terminal.read(cx).folder().cloned();
                    let tab = this.tabs.iter_mut().find(|tab| tab.id == id);
                    if let Some(place) = tab.and_then(|tab| tab.terminal_place.as_mut()) {
                        place.folder = folder;
                        this.save(cx);
                    }
                }
                TerminalViewEvent::Exited | TerminalViewEvent::CloseRequested => {
                    this.close(id, window, cx)
                }
            },
        )
        .detach();
        let tab = &mut self.tabs[self.active?];
        tab.terminal = Some(terminal.clone());
        if tab.terminal_place.as_ref() != Some(&place) {
            tab.terminal_place = Some(place);
            // This can run while drawing.
            cx.defer_in(window, |this, _, cx| this.save(cx));
        }
        Some(terminal)
    }

    fn active_changes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ChangesView>> {
        let tab = self.tabs.get_mut(self.active?)?;
        if tab.kind != PanelKind::Changes || tab.changes.is_some() {
            return tab.changes.clone();
        }
        let changes = cx.new(|cx| ChangesView::new(window, cx));
        cx.subscribe(&changes, |_, _, mention: &Mention, cx| {
            cx.emit(mention.clone())
        })
        .detach();
        tab.changes = Some(changes.clone());
        Some(changes)
    }

    fn active_history(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<HistoryView>> {
        let tab = self.tabs.get_mut(self.active?)?;
        if tab.kind != PanelKind::History || tab.history.is_some() {
            return tab.history.clone();
        }
        let history = cx.new(|cx| HistoryView::new(window, cx));
        cx.subscribe(&history, |_, _, event, cx| match event {
            HistoryEvent::AddToChat(mention) => cx.emit(mention.clone()),
            HistoryEvent::Ask(ask) => cx.emit(ask.clone()),
        })
        .detach();
        tab.history = Some(history.clone());
        Some(history)
    }

    // Runs a change to the tabs, and moves focus along if it was in one of them.
    fn change_tabs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Self),
    ) {
        let focused = self.focus_handle.contains_focused(window, cx);
        change(self);
        self.save(cx);
        if focused {
            self.focus_active(window, cx);
        }
        if self.tabs.is_empty() {
            cx.emit(Emptied);
        }
    }

    pub fn close(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_all(vec![id], window, cx);
    }

    // Asks about files that aren't saved first.
    fn close_all(&mut self, ids: Vec<PanelTabId>, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = Unsaved::global(cx).read(cx);
        let (unsaved, saved): (Vec<_>, Vec<_>) = (self.tabs.iter())
            .filter(|tab| ids.contains(&tab.id))
            .partition(|tab| tab.is_unsaved(unsaved));
        let saved: Vec<_> = saved.iter().map(|tab| tab.id).collect();
        self.closing = unsaved.iter().map(|tab| tab.id).collect();
        if !saved.is_empty() {
            self.change_tabs(window, cx, |this| this.remove_all(&saved));
        }
        self.close_next(window, cx);
    }

    fn close_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = false;
        if let Some(id) = self.closing.first().copied() {
            // It's shown behind the question.
            self.activate(id, window, cx);
            let file = self.active_file_view(window, cx);
            // One that's being saved closes after that.
            self.asking = !file.is_some_and(|file| file.read(cx).is_saving());
            if let Some(tab) = self.active_tab() {
                self.asked_about = tab.title(cx);
            }
        }
        cx.notify();
    }

    fn save_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = false;
        // Or the dialog would give it back to the first file it asked about, which may be gone.
        self.focus_active(window, cx);
        match self.active_file_view(window, cx) {
            Some(file) => file.update(cx, |file, cx| file.save(window, cx)),
            None => self.closing.clear(),
        }
        cx.notify();
    }

    fn close_saved(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing.first() == Some(&id) {
            self.closing.remove(0);
            self.change_tabs(window, cx, |this| this.remove_all(&[id]));
            self.close_next(window, cx);
        }
    }

    fn discard_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.closing.first().copied() else {
            return;
        };
        let key = (self.tabs.iter().find(|tab| tab.id == id))
            .and_then(|tab| Some(tab.file.as_ref()?.place.key()));
        self.close_saved(id, window, cx);
        // Once its view is gone, which would keep them.
        if let Some(key) = key {
            cx.defer(move |cx| {
                Unsaved::global(cx).update(cx, |unsaved, cx| unsaved.discard(&key, cx));
            });
        }
    }

    fn keep_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closing.clear();
        if self.asking {
            self.asking = false;
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    fn remove_all(&mut self, ids: &[PanelTabId]) {
        for id in ids {
            if let Some(ix) = self.index_of(*id) {
                self.remove(ix);
            }
        }
    }

    fn remove(&mut self, ix: usize) {
        self.tabs.remove(ix);
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(active) if active > ix => Some(active - 1),
            Some(active) if active == ix => Some(ix.min(self.tabs.len() - 1)),
            active => active,
        };
    }

    // Only ones that haven't been shown yet: what's on screen stays.
    fn drop_gone_files(&mut self, cx: &mut Context<Self>) {
        let gone = |tab: &PanelTab| {
            (tab.file.as_ref()).is_some_and(|file| file.view.is_none() && !file.place.exists(cx))
        };
        let gone: Vec<PanelTabId> = (self.tabs.iter().filter(|tab| gone(tab)))
            .map(|tab| tab.id)
            .collect();
        if gone.is_empty() {
            return;
        }
        for id in gone {
            if let Some(ix) = self.index_of(id) {
                self.remove(ix);
            }
        }
        self.save(cx);
    }

    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_tab().map(|tab| tab.id) {
            self.close(id, window, cx);
        }
    }

    pub fn close_others(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        let others = self.tabs.iter().map(|tab| tab.id);
        let others = others.filter(|other| *other != id).collect();
        self.activate(id, window, cx);
        self.close_all(others, window, cx);
    }

    pub fn close_to_right(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        let right = self.tabs[ix + 1..].iter().map(|tab| tab.id).collect();
        if self.active.is_some_and(|active| active > ix) {
            self.activate(id, window, cx);
        }
        self.close_all(right, window, cx);
    }

    pub fn move_tab(&mut self, id: PanelTabId, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.index_of(id) else {
            return;
        };
        let to = to.min(self.tabs.len() - 1);
        if from == to {
            return;
        }
        let active_id = self.active_tab().map(|tab| tab.id);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = active_id.and_then(|id| self.index_of(id));
        self.save(cx);
    }

    fn index_of(&self, id: PanelTabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn push(&mut self, kind: PanelKind, place: Option<Place>) {
        let (file, terminal_place) = match place {
            Some(Place::File(place)) => (Some(place), None),
            Some(Place::Terminal(place)) => (None, Some(place)),
            None => (None, None),
        };
        let number = (1..)
            .find(|n| {
                !self
                    .tabs
                    .iter()
                    .any(|tab| tab.kind == kind && tab.number == *n)
            })
            .unwrap_or(1);
        self.tabs.push(PanelTab {
            id: PanelTabId(self.next_id),
            kind,
            number,
            terminal: None,
            terminal_place,
            file: file.map(|place| FileTab {
                place,
                line: None,
                view: None,
            }),
            changes: None,
            history: None,
            page: None,
        });
        self.next_id += 1;
    }

    fn save(&self, cx: &mut Context<Self>) {
        let saved = |tab: &&PanelTab| tab.kind != PanelKind::Page;
        let ids = (self.tabs.iter().filter(saved))
            .map(|tab| tab.kind.id().to_owned())
            .collect();
        let files = (self.tabs.iter())
            .filter_map(|tab| Some(tab.file.as_ref()?.place.save(cx)))
            .collect();
        let terminals = (self.tabs.iter())
            .filter(|tab| tab.kind == PanelKind::Terminal)
            .map(|tab| Some(tab.terminal_place.as_ref()?.save(cx)))
            .collect();
        let active = (self.active_tab().filter(saved)).and_then(|active| {
            (self.tabs.iter().filter(saved)).position(|tab| tab.id == active.id)
        });
        cx.update_device_settings(|settings| {
            settings.workbench.right_tabs = Some(ids);
            settings.workbench.right_files = files;
            settings.workbench.right_terminals = terminals;
            settings.workbench.right_active_tab = active;
        });
        cx.notify();
    }
}

impl Render for RightSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let terminal = self.active_terminal(window, cx);
        let file = self.active_file_view(window, cx);
        let changes = self.active_changes(window, cx);
        let history = self.active_history(window, cx);
        let colors = cx.theme().colors.clone();
        let this = cx.entity().downgrade();
        let content = match self.active_tab() {
            Some(tab) => match tab.kind {
                PanelKind::Terminal => (div().size_full().children(terminal)).into_any_element(),
                PanelKind::File => (div().size_full().children(file)).into_any_element(),
                PanelKind::Changes => (div().size_full().children(changes)).into_any_element(),
                PanelKind::History => (div().size_full().children(history)).into_any_element(),
                PanelKind::Page => {
                    (div().size_full().children(tab.page.clone())).into_any_element()
                }
            },
            None => empty_state(&this, &colors, cx).into_any_element(),
        };

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.close_active(window, cx)))
            // A terminal that took focus on this click keeps it.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.focus_handle.contains_focused(window, cx) {
                        this.focus_active(window, cx);
                    }
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .child(self.tab_strip(&this, &colors, cx))
            .child(div().flex_1().min_h_0().child(content))
            .child(self.close_dialog(cx))
    }
}

impl RightSidebar {
    fn close_dialog(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        Modal::new("file-close")
            .open(self.asking)
            .width(ModalWidth::Small)
            .title(format!("Save “{}”?", self.asked_about))
            .description("Your changes will be lost if you don’t save them.")
            .footer(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        Button::new("file-close-cancel")
                            .label("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.keep_open(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("file-close-discard")
                            .label("Don’t save")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.discard_and_close(window, cx)
                            })),
                    )
                    .child(
                        Button::new("file-close-save")
                            .label("Save")
                            .variant(ButtonVariant::Accent)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_and_close(window, cx)),
                            ),
                    ),
            )
            .on_dismiss(move |window, cx| {
                this.update(cx, |this, cx| this.keep_open(window, cx)).ok();
            })
    }

    fn tab_strip(
        &self,
        this: &WeakEntity<Self>,
        colors: &ThemeColors,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let unsaved = Unsaved::global(cx).read(cx);
        let len = self.tabs.len();
        let mut tabs: Vec<AnyElement> = Vec::with_capacity(len * 2);
        for (ix, tab) in self.tabs.iter().enumerate() {
            if ix > 0 {
                let hidden = self.active == Some(ix) || self.active == Some(ix - 1);
                tabs.push(
                    div()
                        .flex_none()
                        .w(px(1.))
                        .h(px(14.))
                        .when(!hidden, |el| el.bg(colors.border))
                        .into_any_element(),
                );
            }
            tabs.push(tab_element(
                TabInfo {
                    id: tab.id,
                    ix,
                    kind: tab.kind,
                    title: tab.title(cx),
                    place: tab.file.as_ref().map(|file| file.place.clone()),
                    active: self.active == Some(ix),
                    unsaved: tab.is_unsaved(unsaved),
                    has_right: ix + 1 < len,
                    single: len == 1,
                    close_keys: match tab.kind {
                        PanelKind::Terminal => keymap::keys_for(&terminal::Close, cx),
                        _ => keymap::keys_for(&CloseTab, cx),
                    },
                },
                this,
                colors,
            ));
        }

        div()
            .flex_none()
            .h(TAB_STRIP_HEIGHT)
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.))
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .id("right-sidebar-tabs")
                    .min_w_0()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .overflow_x_scroll()
                    .track_scroll(&self.strip_scroll)
                    .children(tabs),
            )
            .child(new_tab_menu(this))
    }
}

fn new_tab_menu(this: &WeakEntity<RightSidebar>) -> impl IntoElement {
    let this = this.clone();
    DropdownMenu::new("right-sidebar-new-tab")
        .trigger_with(|open| {
            let button = Button::new("right-sidebar-new-tab-trigger")
                .icon(IconName::Plus)
                .variant(ButtonVariant::Ghost);
            // It would be over the menu.
            match open {
                true => button.into_any_element(),
                false => (button.with_tooltip(Tooltip::new("New tab").side(Side::Bottom)))
                    .into_any_element(),
            }
        })
        .menu(move |_, cx| {
            PanelKind::ALL.iter().fold(Menu::new(), |menu, kind| {
                let this = this.clone();
                let kind = *kind;
                let mut item = MenuItem::new(kind.label()).icon(kind.icon());
                if let Some(keys) = kind.keys(cx) {
                    item = item.keybinding(keys_text(&keys));
                }
                menu.item(item.on_click(move |window, cx| {
                    this.update(cx, |this, cx| this.open(kind, window, cx)).ok();
                }))
            })
        })
}

fn empty_state(
    this: &WeakEntity<RightSidebar>,
    colors: &ThemeColors,
    cx: &App,
) -> impl IntoElement {
    let (hover, text) = (colors.hover, colors.text);
    let rows = PanelKind::ALL.iter().map(|kind| {
        let this = this.clone();
        let kind = *kind;
        div()
            .id(kind.id())
            .group(EMPTY_ROW_GROUP)
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover.opacity(0.6)))
            .on_click(move |_, window, cx| {
                this.update(cx, |this, cx| this.open(kind, window, cx)).ok();
            })
            .child(
                Icon::new(kind.icon())
                    .icon_size(IconSize::Small)
                    .color(Color::Muted)
                    .group_hover(EMPTY_ROW_GROUP, move |style| style.text_color(text)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Text::new(kind.label()).size(TextSize::Small).truncate(true)),
            )
            .children(kind.keys(cx).map(|keys| {
                div().flex_none().child(
                    Text::new(keys_text(&keys))
                        .size(TextSize::XSmall)
                        .color(Color::Muted),
                )
            }))
    });
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(16.))
        .child(
            div()
                .w_full()
                .max_w(px(260.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(rows),
        )
}

struct TabInfo {
    id: PanelTabId,
    ix: usize,
    kind: PanelKind,
    title: SharedString,
    place: Option<FilePlace>,
    active: bool,
    unsaved: bool,
    has_right: bool,
    single: bool,
    close_keys: Option<SharedString>,
}

#[derive(Clone)]
struct DraggedPanelTab {
    id: PanelTabId,
    ix: usize,
    kind: PanelKind,
    title: SharedString,
}

impl Render for DraggedPanelTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        div()
            .sans()
            .h(px(28.))
            .max_w(px(200.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .rounded(px(6.))
            .bg(colors.hover)
            .shadow_md()
            .opacity(0.9)
            .child(tab_icon(self.kind, &self.title, Color::Muted))
            .child(
                Text::new(self.title.clone())
                    .size(TextSize::Small)
                    .truncate(true),
            )
    }
}

fn tab_icon(kind: PanelKind, title: &str, color: Color) -> AnyElement {
    match kind {
        PanelKind::File => FileIcon::new(title).into_any_element(),
        _ => Icon::new(kind.icon())
            .icon_size(IconSize::Small)
            .color(color)
            .into_any_element(),
    }
}

fn drop_zone(
    id: PanelTabId,
    ix: usize,
    after: bool,
    this: &WeakEntity<RightSidebar>,
    colors: &ThemeColors,
) -> impl IntoElement {
    let accent = colors.accent;
    let target = move |dragged: &DraggedPanelTab| {
        let to = if after { ix + 1 } else { ix };
        let to = if dragged.ix < to { to - 1 } else { to };
        (dragged.id != id && to != dragged.ix).then_some(to)
    };
    let this = this.clone();
    div()
        .id(("right-tab-drop", id.0 * 2 + after as u64))
        .absolute()
        .top_0()
        .bottom_0()
        .w_1_2()
        .map(|el| if after { el.right_0() } else { el.left_0() })
        .drag_over::<DraggedPanelTab>(move |style, dragged, _, _| {
            if target(dragged).is_none() {
                style
            } else if after {
                style.border_r_2().border_color(accent)
            } else {
                style.border_l_2().border_color(accent)
            }
        })
        .on_drop(move |dragged: &DraggedPanelTab, _, cx| {
            if let Some(to) = target(dragged) {
                this.update(cx, |this, cx| this.move_tab(dragged.id, to, cx))
                    .ok();
            }
        })
}

fn tab_element(info: TabInfo, this: &WeakEntity<RightSidebar>, colors: &ThemeColors) -> AnyElement {
    let TabInfo {
        id,
        ix,
        kind,
        title,
        place,
        active,
        unsaved,
        has_right,
        single,
        close_keys,
    } = info;
    let key = id.0;
    let group = SharedString::from(format!("right-tab-{key}"));
    let dragged = DraggedPanelTab {
        id,
        ix,
        kind,
        title: title.clone(),
    };
    let hover = colors.hover;
    let close_hover = colors.border;
    let unsaved_dot = colors.text.opacity(0.7);

    let tab = div()
        .id(("right-tab", key))
        .group(group.clone())
        .relative()
        .h_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .map(|el| {
            if active {
                el.bg(hover)
            } else {
                el.hover(move |style| style.bg(hover.opacity(0.6)))
            }
        })
        .on_click({
            let this = this.clone();
            move |_, window, cx| {
                this.update(cx, |this, cx| this.activate(id, window, cx))
                    .ok();
            }
        })
        .on_aux_click({
            let this = this.clone();
            move |event, window, cx| {
                if event.is_middle_click() {
                    this.update(cx, |this, cx| this.close(id, window, cx)).ok();
                }
            }
        })
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .child(drop_zone(id, ix, false, this, colors))
        .child(drop_zone(id, ix, true, this, colors))
        .child(tab_icon(
            kind,
            &title,
            if active { Color::Default } else { Color::Muted },
        ))
        .child(
            div().min_w_0().child(
                Text::new(title)
                    .size(TextSize::Small)
                    .color(if active { Color::Default } else { Color::Muted })
                    .truncate(true),
            ),
        )
        .child(
            div()
                .id(("close-right-tab", key))
                .flex_none()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .hover(move |style| style.bg(close_hover))
                .relative()
                // Until the tab is pointed at, when it's the button again.
                .when(unsaved, |el| {
                    let dot = div().size(px(7.)).rounded_full().bg(unsaved_dot);
                    el.child(
                        (div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center())
                        .group_hover(group.clone(), |style| style.invisible())
                        .child(dot),
                    )
                })
                .child(
                    div()
                        .when(!active || unsaved, |el| {
                            el.invisible().group_hover(group, |style| style.visible())
                        })
                        .child(
                            Icon::new(IconName::WindowClose)
                                .icon_size(IconSize::XSmall)
                                .color(Color::Muted),
                        ),
                )
                .on_click({
                    let this = this.clone();
                    move |_, window, cx| {
                        cx.stop_propagation();
                        this.update(cx, |this, cx| this.close(id, window, cx)).ok();
                    }
                }),
        );

    let this = this.clone();
    ContextMenu::new(("right-tab-menu", key))
        .h_full()
        .flex_none()
        .max_w(px(160.))
        .child(tab)
        .menu(move |_, cx| {
            let close = this.clone();
            let reveal = this.clone();
            let others = this.clone();
            let right = this.clone();
            let mut close_item = MenuItem::new("Close tab").icon(IconName::WindowClose);
            if let Some(keys) = close_keys.clone() {
                close_item = close_item.keybinding(keys_text(&keys));
            }
            Menu::new()
                .item(close_item.on_click(move |window, cx| {
                    close.update(cx, |this, cx| this.close(id, window, cx)).ok();
                }))
                .item(MenuItem::new("Close other tabs").disabled(single).on_click(
                    move |window, cx| {
                        (others.update(cx, |this, cx| this.close_others(id, window, cx))).ok();
                    },
                ))
                .item(
                    MenuItem::new("Close tabs to the right")
                        .disabled(!has_right)
                        .on_click(move |window, cx| {
                            (right.update(cx, |this, cx| this.close_to_right(id, window, cx))).ok();
                        }),
                )
                .when_some(place.as_ref(), |menu, place| {
                    menu.separator().item(
                        MenuItem::new("Reveal in file tree")
                            .icon(IconName::FolderTree)
                            .disabled(!place.is_in_tree(cx))
                            .on_click(move |window, cx| {
                                reveal
                                    .update(cx, |this, cx| this.reveal_in_tree(id, window, cx))
                                    .ok();
                            }),
                    )
                })
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext, size};
    use protocol::{ClientMessage, HostMessage, HostState, ProjectId, Reply, ThreadId};
    use settings::DeviceSettings;

    use super::*;
    use crate::fake_host::{self, Connections, FakeConnection};

    struct Shell(Entity<RightSidebar>);

    impl Render for Shell {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            (div().key_context(crate::CONTEXT).size_full()).child(self.0.clone())
        }
    }

    fn setup(
        cx: &mut TestAppContext,
    ) -> (Entity<RightSidebar>, Connections, &mut VisualTestContext) {
        setup_with(Some(HostState::default()), DeviceSettings::default(), cx)
    }

    fn setup_with(
        state: Option<HostState>,
        settings: DeviceSettings,
        cx: &mut TestAppContext,
    ) -> (Entity<RightSidebar>, Connections, &mut VisualTestContext) {
        let connections = fake_host::init(state, settings, cx);
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Workspace::init(window, cx);
            Shell(cx.new(RightSidebar::new))
        });
        cx.simulate_resize(size(px(500.), px(400.)));
        cx.run_until_parked();
        let sidebar = shell.read_with(cx, |shell, _| shell.0.clone());
        (sidebar, connections, cx)
    }

    #[gpui::test]
    fn a_shell_starts_once_its_tab_shows(cx: &mut TestAppContext) {
        let (sidebar, mut connections, cx) = setup(cx);
        let mut connection = connections.try_recv().unwrap();
        let mut opened = || {
            let mut opened = 0;
            while let Ok(message) = connection.received.try_recv() {
                let opens = matches!(
                    message,
                    ClientMessage::Request {
                        command: protocol::Command::OpenTerminal { .. },
                        ..
                    }
                );
                opened += usize::from(opens);
            }
            opened
        };
        assert_eq!(opened(), 1);
        sidebar.update_in(cx, |sidebar, window, cx| {
            sidebar.open(PanelKind::Terminal, window, cx);
            let first = sidebar.tabs[0].id;
            sidebar.activate(first, window, cx);
        });
        cx.run_until_parked();
        assert_eq!(opened(), 0, "the new tab was never on screen");
        for expected in [1, 0] {
            sidebar.update_in(cx, |sidebar, window, cx| {
                let second = sidebar.tabs[1].id;
                sidebar.activate(second, window, cx);
            });
            cx.run_until_parked();
            assert_eq!(opened(), expected);
            sidebar.update_in(cx, |sidebar, window, cx| {
                let first = sidebar.tabs[0].id;
                sidebar.activate(first, window, cx);
            });
            cx.run_until_parked();
            assert_eq!(opened(), 0);
        }
    }

    fn open(
        sidebar: &Entity<RightSidebar>,
        root: FileRoot,
        path: &str,
        cx: &mut VisualTestContext,
    ) {
        sidebar.update_in(cx, |sidebar, window, cx| {
            let file = OpenFile {
                client: Client::local(cx),
                root,
                path: path.into(),
                line: Some(3),
            };
            sidebar.open_file(file, window, cx);
        });
        cx.run_until_parked();
    }

    fn tabs(
        sidebar: &Entity<RightSidebar>,
        cx: &VisualTestContext,
    ) -> (Vec<String>, Option<usize>) {
        sidebar.read_with(cx, |this, cx| {
            let titles = this.tabs.iter().map(|tab| tab.title(cx).to_string());
            (titles.collect(), this.active)
        })
    }

    // Which files have been read.
    fn shown(sidebar: &Entity<RightSidebar>, cx: &VisualTestContext) -> Vec<bool> {
        sidebar.read_with(cx, |this, _| {
            let files = this.tabs.iter().filter_map(|tab| tab.file.as_ref());
            files.map(|file| file.view.is_some()).collect()
        })
    }

    fn saved_file(root: FileRoot, path: &str) -> SavedFile {
        SavedFile {
            host_id: None,
            project_id: root.project_id.to_string(),
            thread_id: root.thread_id.map(|id| id.to_string()),
            path: path.into(),
        }
    }

    fn saved_tabs(ids: &[&str], files: Vec<SavedFile>, active: usize) -> DeviceSettings {
        let mut settings = DeviceSettings::default();
        settings.workbench.right_tabs = Some(ids.iter().map(|id| (*id).to_owned()).collect());
        settings.workbench.right_files = files;
        settings.workbench.right_active_tab = Some(active);
        settings
    }

    #[gpui::test]
    fn a_file_has_one_tab(cx: &mut TestAppContext) {
        let (sidebar, _connections, cx) = setup(cx);
        let root = FileRoot {
            project_id: ProjectId::generate(),
            thread_id: None,
        };
        open(&sidebar, root, "src/a.rs", cx);
        open(&sidebar, root, "b.rs", cx);
        open(&sidebar, root, "src/a.rs", cx);
        let (titles, active) = tabs(&sidebar, cx);
        assert_eq!(titles[1..], ["a.rs", "b.rs"]);
        assert_eq!(active, Some(1));

        open(&sidebar, root, "b.rs", cx);
        let secondary = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        cx.simulate_keystrokes(&format!("{secondary}-w"));
        assert_eq!(tabs(&sidebar, cx).0[1..], ["a.rs"]);
    }

    #[gpui::test]
    fn recent_files_are_remembered(cx: &mut TestAppContext) {
        let (sidebar, _connections, cx) = setup(cx);
        let root = FileRoot {
            project_id: ProjectId::generate(),
            thread_id: None,
        };
        let recent = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let recent = cx.device_settings().workbench.recent_files.iter();
                recent.map(|file| file.path.clone()).collect::<Vec<_>>()
            })
        };
        for path in ["a.rs", "b.rs", "a.rs", "c.rs"] {
            open(&sidebar, root, path, cx);
        }
        assert_eq!(recent(cx), ["c.rs", "a.rs", "b.rs"]);

        sidebar.update_in(cx, |sidebar, window, cx| {
            let b = sidebar.tabs[2].id;
            sidebar.activate(b, window, cx);
            sidebar.close(b, window, cx);
        });
        assert_eq!(recent(cx), ["b.rs", "c.rs", "a.rs"]);
    }

    // Reads get "a\n", and writes what `write` says.
    fn answer(connection: &mut FakeConnection, write: Option<Option<&str>>) -> usize {
        let mut written = 0;
        while let Ok(message) = connection.received.try_recv() {
            let ClientMessage::Request { id, command } = message else {
                continue;
            };
            let version = Some("1".to_owned());
            let reply = match command {
                protocol::Command::ReadFile { .. } => Reply::File {
                    size: 2,
                    text: Some("a\n".into()),
                    version,
                },
                protocol::Command::WriteFile { .. } => {
                    written += 1;
                    let Some(version) = write else { continue };
                    Reply::Written {
                        version: version.map(str::to_owned),
                    }
                }
                _ => continue,
            };
            let result = Ok(reply);
            (connection.host)
                .try_send(HostMessage::Response { id, result })
                .unwrap();
        }
        written
    }

    #[gpui::test]
    fn closing_an_unsaved_file_asks_first(cx: &mut TestAppContext) {
        let project = fake_host::project();
        let root = FileRoot {
            project_id: project.id,
            thread_id: None,
        };
        let state = HostState {
            projects: vec![project],
            ..HostState::default()
        };
        let (sidebar, mut connections, cx) = setup_with(Some(state), DeviceSettings::default(), cx);
        let mut connection = connections.try_recv().unwrap();
        let mut edit = |path: &str, cx: &mut VisualTestContext| {
            open(&sidebar, root, path, cx);
            answer(&mut connection, None);
            cx.run_until_parked();
            cx.simulate_input("x");
            cx.run_until_parked();
        };
        for path in ["a.rs", "b.rs", "c.rs"] {
            edit(path, cx);
        }
        open(&sidebar, root, "same.rs", cx);
        let asked = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            sidebar.read_with(cx, |this, _| {
                this.asking.then(|| this.asked_about.to_string())
            })
        };
        let unsaved = |path: &str, cx: &mut VisualTestContext| {
            let key = FileKey {
                host: cx.update(|_, cx| Client::local(cx).host_id()),
                root,
                path: path.into(),
            };
            cx.update(|_, cx| Unsaved::global(cx).read(cx).has(&key))
        };
        let close = if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-w"
        };

        cx.simulate_keystrokes(close);
        assert_eq!(tabs(&sidebar, cx).0[1..], ["a.rs", "b.rs", "c.rs"]);
        assert_eq!(asked(cx), None);
        cx.simulate_keystrokes(close);
        assert_eq!(asked(cx).as_deref(), Some("c.rs"));
        cx.simulate_keystrokes("escape");
        assert_eq!(asked(cx), None);
        assert_eq!(tabs(&sidebar, cx).0.len(), 4);

        // The others one after another, those with nothing to lose at once.
        sidebar.update_in(cx, |sidebar, window, cx| {
            let last = sidebar.tabs[3].id;
            sidebar.close_others(last, window, cx);
        });
        assert_eq!(asked(cx).as_deref(), Some("a.rs"));
        assert_eq!(tabs(&sidebar, cx).0, ["a.rs", "b.rs", "c.rs"]);
        sidebar.update_in(cx, |sidebar, window, cx| {
            sidebar.discard_and_close(window, cx)
        });
        assert_eq!(asked(cx).as_deref(), Some("b.rs"));
        assert!(!unsaved("a.rs", cx));

        sidebar.update_in(cx, |sidebar, window, cx| sidebar.save_and_close(window, cx));
        cx.run_until_parked();
        assert_eq!(tabs(&sidebar, cx).0, ["b.rs", "c.rs"], "it's not saved yet");
        assert_eq!(answer(&mut connection, Some(Some("2"))), 1);
        assert_eq!(asked(cx), None);
        assert_eq!(tabs(&sidebar, cx), (vec!["c.rs".into()], Some(0)));
        assert!(!unsaved("b.rs", cx));

        // One that's already being saved needs no question.
        let save = if cfg!(target_os = "macos") {
            "cmd-s"
        } else {
            "ctrl-s"
        };
        cx.simulate_keystrokes(&format!("{save} {close}"));
        assert_eq!(asked(cx), None);
        assert!(unsaved("c.rs", cx));
        assert_eq!(answer(&mut connection, Some(Some("2"))), 1);
        cx.run_until_parked();
        assert!(tabs(&sidebar, cx).0.is_empty());
        assert!(!unsaved("c.rs", cx));
    }

    #[gpui::test]
    fn a_renamed_files_tab_and_edits_go_along(cx: &mut TestAppContext) {
        let project = fake_host::project();
        let root = FileRoot {
            project_id: project.id,
            thread_id: None,
        };
        let state = HostState {
            projects: vec![project],
            ..HostState::default()
        };
        let (sidebar, mut connections, cx) = setup_with(Some(state), DeviceSettings::default(), cx);
        let mut connection = connections.try_recv().unwrap();
        open(&sidebar, root, "src2/b.rs", cx);
        open(&sidebar, root, "src/a.rs", cx);
        answer(&mut connection, None);
        cx.run_until_parked();
        cx.simulate_input("x");
        sidebar.update(cx, |sidebar, cx| {
            let from = FilePlace {
                path: "src".into(),
                ..sidebar.active_file().cloned().unwrap()
            };
            sidebar.file_moved(&from, "lib", cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let unsaved = Unsaved::global(cx).read(cx);
            let sidebar = sidebar.read(cx);
            let files = sidebar.tabs.iter().filter_map(|tab| {
                let path = tab.file.as_ref()?.place.path.as_str();
                Some((path, tab.is_unsaved(unsaved)))
            });
            assert_eq!(
                files.collect::<Vec<_>>(),
                [("src2/b.rs", false), ("lib/a.rs", true)]
            );
            let saved = &cx.device_settings().workbench;
            assert_eq!(saved.right_files[1].path, "lib/a.rs");
            let recent = [saved_file(root, "lib/a.rs"), saved_file(root, "src2/b.rs")];
            assert_eq!(saved.recent_files, recent);
        });
        assert_eq!(shown(&sidebar, cx), [true, true]);
    }

    #[gpui::test]
    fn a_page_has_one_tab_that_isnt_saved(cx: &mut TestAppContext) {
        let (sidebar, _connections, cx) = setup(cx);
        let page = |key: &str| Page {
            key: key.to_owned().into(),
            title: format!("Page {key}").into(),
            html: "<p>".into(),
        };
        let open = |key: &str, cx: &mut VisualTestContext| {
            sidebar.update_in(cx, |sidebar, window, cx| {
                sidebar.open_page(page(key), window, cx)
            });
            cx.run_until_parked();
        };
        open("a", cx);
        sidebar.update_in(cx, |sidebar, window, cx| {
            sidebar.open(PanelKind::Terminal, window, cx);
        });
        let saved = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let saved = &cx.device_settings().workbench;
                (saved.right_tabs.clone().unwrap(), saved.right_active_tab)
            })
        };
        let terminals = vec!["terminal".to_owned(); 2];
        assert_eq!(saved(cx), (terminals.clone(), Some(1)));

        open("a", cx);
        let titles = ["Terminal", "Page a", "Terminal 2"].map(str::to_owned);
        assert_eq!(tabs(&sidebar, cx), (titles.to_vec(), Some(1)));
        assert_eq!(saved(cx), (terminals, None));
        cx.update(|window, cx| {
            let page = sidebar.read(cx).tabs[1].page.clone().unwrap();
            assert!(page.focus_handle(cx).is_focused(window));
        });
        open("b", cx);
        assert_eq!(tabs(&sidebar, cx).0.len(), 4);
        let close = if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-w"
        };
        cx.simulate_keystrokes(close);
        assert_eq!(tabs(&sidebar, cx).0.len(), 3);
    }

    #[gpui::test]
    fn files_come_back_after_a_restart(cx: &mut TestAppContext) {
        let project = fake_host::project();
        let root = FileRoot {
            project_id: project.id,
            thread_id: None,
        };
        let state = HostState {
            projects: vec![project],
            ..HostState::default()
        };
        let (sidebar, _connections, cx) = setup_with(Some(state), DeviceSettings::default(), cx);
        open(&sidebar, root, "src/a.rs", cx);
        sidebar.update_in(cx, |sidebar, window, cx| {
            sidebar.open(PanelKind::Terminal, window, cx);
        });
        open(&sidebar, root, "b.rs", cx);
        cx.update(|_, cx| {
            let saved = &cx.device_settings().workbench;
            let ids = saved.right_tabs.clone().unwrap();
            assert_eq!(ids, ["terminal", "file", "terminal", "file"]);
            let files = [saved_file(root, "src/a.rs"), saved_file(root, "b.rs")];
            assert_eq!(saved.right_files, files);
            assert_eq!(saved.right_active_tab, Some(3));
        });

        let again = cx.update(|_, cx| cx.new(RightSidebar::new));
        let titles = ["Terminal", "a.rs", "Terminal 2", "b.rs"].map(str::to_owned);
        assert_eq!(tabs(&again, cx), (titles.to_vec(), Some(3)));
        assert_eq!(shown(&again, cx), [false, false]);
        again.update_in(cx, |sidebar, window, cx| sidebar.focus_active(window, cx));
        assert_eq!(shown(&again, cx), [false, true]);
        open(&again, root, "src/a.rs", cx);
        assert_eq!(tabs(&again, cx).0.len(), 4);
        assert_eq!(shown(&again, cx), [true, true]);
    }

    #[gpui::test]
    fn terminals_come_back_where_they_were(cx: &mut TestAppContext) {
        let project = fake_host::project();
        let saved = SavedTerminal {
            project_id: Some(project.id.to_string()),
            folder: Some("/test/src".into()),
            ..SavedTerminal::default()
        };
        let gone = SavedTerminal {
            project_id: Some(ProjectId::generate().to_string()),
            ..saved.clone()
        };
        let mut settings = saved_tabs(&["terminal"; 3], Vec::new(), 0);
        settings.workbench.right_terminals = vec![Some(saved.clone()), None, Some(gone.clone())];
        let (sidebar, mut connections, cx) = setup_with(None, settings, cx);
        let mut connection = connections.try_recv().unwrap();
        let mut opened = || {
            let mut opened = Vec::new();
            while let Ok(message) = connection.received.try_recv() {
                if let ClientMessage::Request {
                    id,
                    command:
                        protocol::Command::OpenTerminal {
                            terminal_id,
                            root,
                            folder,
                            ..
                        },
                } = message
                {
                    opened.push((id, terminal_id, root, folder));
                }
            }
            opened
        };
        let send = |message| connection.host.try_send(message).unwrap();
        assert!(opened().is_empty(), "its project isn't known yet");

        let root = FileRoot {
            project_id: project.id,
            thread_id: None,
        };
        let state = HostState {
            projects: vec![project],
            ..HostState::default()
        };
        send(HostMessage::HostSnapshot { state });
        cx.run_until_parked();
        let first = opened().pop().unwrap();
        assert_eq!((first.2, first.3), (Some(root), Some("/test/src".into())));

        send(HostMessage::Response {
            id: first.0,
            result: Ok(Reply::Ok),
        });
        send(HostMessage::TerminalFolder {
            terminal_id: first.1,
            path: "/test/docs".into(),
        });
        cx.run_until_parked();
        let terminals = |cx: &mut App| cx.device_settings().workbench.right_terminals.clone();
        let moved = SavedTerminal {
            folder: Some("/test/docs".into()),
            ..saved
        };
        let expected = [Some(moved.clone()), None, Some(gone)];
        assert_eq!(cx.update(|_, cx| terminals(cx)), expected);

        // Its project is gone, so it starts in the open chat's.
        sidebar.update_in(cx, |sidebar, window, cx| {
            let last = sidebar.tabs[2].id;
            sidebar.activate(last, window, cx);
        });
        cx.run_until_parked();
        let last = opened().pop().unwrap();
        assert_eq!((last.2, last.3), (Some(root), None));
        let fresh = SavedTerminal {
            folder: None,
            ..moved.clone()
        };
        let expected = [Some(moved), None, Some(fresh)];
        assert_eq!(cx.update(|_, cx| terminals(cx)), expected);
    }

    #[gpui::test]
    fn saved_files_wait_for_the_host(cx: &mut TestAppContext) {
        let project = fake_host::project();
        let root = FileRoot {
            project_id: project.id,
            thread_id: None,
        };
        let worktree = FileRoot {
            thread_id: Some(ThreadId::generate()),
            ..root
        };
        let elsewhere = SavedFile {
            host_id: Some(DeviceId::generate().to_string()),
            ..saved_file(root, "elsewhere.rs")
        };
        let files = vec![
            saved_file(worktree, "gone.rs"),
            elsewhere,
            SavedFile::default(),
            saved_file(root, "a.rs"),
        ];
        let ids = ["file", "newer", "file", "file", "file", "terminal", "file"];
        let settings = saved_tabs(&ids, files, 4);
        let (sidebar, mut connections, cx) = setup_with(None, settings, cx);
        let titles = ["gone.rs", "a.rs", "Terminal"].map(str::to_owned);
        assert_eq!(tabs(&sidebar, cx), (titles.to_vec(), Some(1)));
        assert_eq!(shown(&sidebar, cx), [false, false]);

        let state = HostState {
            projects: vec![project],
            ..HostState::default()
        };
        let connection = connections.try_recv().unwrap();
        (connection.host)
            .try_send(HostMessage::HostSnapshot { state })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(tabs(&sidebar, cx), (titles[1..].to_vec(), Some(0)));
        assert_eq!(shown(&sidebar, cx), [true]);
        cx.update(|_, cx| {
            let saved = &cx.device_settings().workbench;
            assert_eq!(saved.right_files, [saved_file(root, "a.rs")]);
            assert_eq!(saved.right_active_tab, Some(0));
        });
    }

    #[gpui::test]
    fn shortcuts_in_a_terminal_are_the_shells(cx: &mut TestAppContext) {
        let (sidebar, _connections, cx) = setup(cx);
        sidebar.update_in(cx, |sidebar, window, cx| {
            sidebar.open(PanelKind::Terminal, window, cx);
            assert!(sidebar.is_focused(PanelKind::Terminal, window, cx));
        });
        cx.run_until_parked();
        let tabs = |cx: &mut VisualTestContext| sidebar.read_with(cx, |this, _| this.tabs.len());
        if !cfg!(target_os = "macos") {
            cx.simulate_keystrokes("ctrl-w");
            assert_eq!(tabs(cx), 2);
        }
        let close = if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-shift-w"
        };
        cx.simulate_keystrokes(close);
        assert_eq!(tabs(cx), 1);
        // The terminal that's left takes over, so the same key goes on.
        sidebar.update_in(cx, |sidebar, window, cx| {
            assert!(sidebar.is_focused(PanelKind::Terminal, window, cx));
        });
        cx.simulate_keystrokes(close);
        assert_eq!(tabs(cx), 0);
    }
}
