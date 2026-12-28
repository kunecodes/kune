use std::{collections::HashMap, time::Duration};

use client::{ChangedFiles, Client, ClientError, FileWatch, GitWatch, HostStoreEvent, ThreadStore};
use diff::{Diff, DiffView, Highlighting};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ListAlignment, ListOffset, ListState, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, div,
    list, prelude::FluentBuilder, px,
};
use protocol::{
    ChangesScope, ErrorCode, FileRoot, GitCommitFile, GitStatus, LineRange, ThreadStatus,
};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, DropdownMenu, Icon, IconName, IconSize,
    Menu, MenuItem, Scrollbar, Spinner, Tooltip, TooltipExt,
};
use workspace::{Location, Mention, OpenFile, Workspace};

use crate::{
    commits::{copy_item, header, loading, muted, page, picker},
    files::{FIRST_LINES, ROW, counts, file_row, renamed, total},
    view::{Loaded, message, note},
};

// Between two loads, as an agent can write many files a second.
const PAUSE: Duration = Duration::from_millis(500);

// What the files are compared with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Scope {
    Uncommitted,
    LastTurn,
    Chat,
    Branch,
}

impl Scope {
    const ALL: [Self; 4] = [Self::Uncommitted, Self::LastTurn, Self::Chat, Self::Branch];

    fn label(self) -> &'static str {
        match self {
            Self::Uncommitted => "Uncommitted",
            Self::LastTurn => "Last turn",
            Self::Chat => "This chat",
            Self::Branch => "Branch",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Uncommitted => IconName::ToolEdit,
            Self::LastTurn => IconName::Clock,
            Self::Chat => IconName::ChatRound,
            Self::Branch => IconName::GitBranch,
        }
    }

    // The files as they are now, not as a turn left them.
    fn is_live(self) -> bool {
        matches!(self, Self::Uncommitted | Self::Branch)
    }
}

pub(crate) struct Place {
    client: Client,
    root: FileRoot,
    git: Entity<GitWatch>,
    _files: Entity<FileWatch>,
    _events: [Subscription; 3],
}

struct Chat {
    store: Entity<ThreadStore>,
    _changed: Subscription,
}

pub(crate) struct OpenDiff {
    pub diff: Loaded<Diff>,
    texts: Option<[Option<String>; 2]>,
    all_lines: bool,
    // The file may have changed since it was read.
    stale: bool,
    load: Option<Task<()>>,
}

impl OpenDiff {
    fn new() -> Self {
        Self {
            diff: Loaded::Not,
            texts: None,
            all_lines: false,
            stale: true,
            load: None,
        }
    }

    // The diff there is stays if nothing changed, with its selection and where it's scrolled to.
    fn set(&mut self, file: &GitCommitFile, texts: [Option<String>; 2]) -> Option<Highlighting> {
        if self.texts.as_ref() == Some(&texts) {
            return None;
        }
        self.texts = Some(texts.clone());
        match thread_view::file_diff(file, texts) {
            Ok(mut diff) => {
                let highlighting = diff.take_highlighting();
                self.diff = Loaded::Ready(diff);
                highlighting
            }
            Err(told) => {
                self.diff = Loaded::Failed(told);
                None
            }
        }
    }
}

pub struct ChangesView {
    pub(crate) scope: Scope,
    place: Option<Place>,
    // The active tab's.
    chat: Option<Chat>,
    pub(crate) files: Loaded<ChangedFiles>,
    // What `files` were asked for with, `None` inside if there was nothing to compare.
    asked: Option<Option<ChangesScope>>,
    // By path, as places in the list change while they're open.
    pub(crate) open: HashMap<String, OpenDiff>,
    // The default branch, once it's known.
    base: Option<String>,
    list: ListState,
    hovered: Option<String>,
    // The row whose menu is open.
    menu_for: Option<String>,
    stale: bool,
    load_task: Option<Task<()>>,
    focus_handle: FocusHandle,
}

// A file, or lines of one, for the chat.
impl EventEmitter<Mention> for ChangesView {}

impl Focusable for ChangesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ChangesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&Workspace::global(cx), |this, _, cx| this.sync(cx))
            .detach();
        // The user may be back from committing or pulling.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.files_changed(cx);
            }
        })
        .detach();
        let mut this = Self {
            scope: Scope::Uncommitted,
            place: None,
            chat: None,
            files: Loaded::Not,
            asked: None,
            open: HashMap::new(),
            base: None,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            hovered: None,
            menu_for: None,
            stale: true,
            load_task: None,
            focus_handle: cx.focus_handle(),
        };
        this.sync(cx);
        this
    }

    // Follows the active tab: its folder, and its thread.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let workspace = Workspace::global(cx).read(cx);
        let files = workspace.active_files(cx);
        let thread = match workspace.active_location(cx) {
            Some(Location::Thread(thread) | Location::Subagent(thread, _)) => Some(thread.thread),
            _ => None,
        };
        let known = (self.place.as_ref()).map(|place| (place.client.host_id(), place.root));
        let wanted = (files.as_ref()).map(|(client, root, _)| (client.host_id(), *root));
        let moved = known != wanted;
        let chat = (self.chat.as_ref()).map(|chat| chat.store.read(cx).thread_id());
        let other_chat = moved || chat != thread;
        if other_chat {
            self.chat = (files.as_ref().zip(thread)).map(|((client, ..), thread)| {
                let store = client.open_thread(thread, cx);
                Chat {
                    _changed: cx.observe(&store, |this, _, cx| this.turns_changed(cx)),
                    store,
                }
            });
        }
        if moved {
            self.place = files.map(|(client, root, _)| self.watch(client, root, cx));
            self.base = None;
        }
        if moved || other_chat && !self.scope.is_live() {
            self.start_over(cx);
        }
    }

    fn watch(&self, client: Client, root: FileRoot, cx: &mut Context<Self>) -> Place {
        let git = client.watch_git(root, cx);
        let files = client.watch_files(root, cx);
        let _events = [
            cx.observe(&git, |this, _, cx| {
                this.files_changed(cx);
                cx.notify();
            }),
            cx.subscribe(&files, |this, _, _, cx| this.files_changed(cx)),
            cx.subscribe(&client.host_store(), move |this, store, event, cx| {
                match event {
                    HostStoreEvent::Snapshot => {
                        this.stale = true;
                        cx.notify();
                    }
                    // An agent may have fetched, which neither watch tells.
                    HostStoreEvent::ThreadUpdated(id) => {
                        let done = (store.read(cx).thread(*id)).is_some_and(|thread| {
                            thread.project_id == root.project_id
                                && thread.status != ThreadStatus::Running
                        });
                        if done {
                            this.files_changed(cx);
                        }
                    }
                    _ => {}
                }
            }),
        ];
        Place {
            client,
            root,
            git,
            _files: files,
            _events,
        }
    }

    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.files = Loaded::Not;
        self.asked = None;
        self.open.clear();
        self.hovered = None;
        self.menu_for = None;
        self.list.reset(0);
        self.load_task = None;
        self.stale = true;
        cx.notify();
    }

    pub(crate) fn pick(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.start_over(cx);
        }
    }

    fn files_changed(&mut self, cx: &mut Context<Self>) {
        if self.scope.is_live() {
            self.stale = true;
            cx.notify();
        }
    }

    // Runs with every piece of an answer.
    fn turns_changed(&mut self, cx: &mut Context<Self>) {
        if !self.scope.is_live() && self.wanted(cx) != self.asked {
            self.stale = true;
            cx.notify();
        }
    }

    // `None` while the chat isn't loaded, and `None` inside if there's nothing to compare.
    fn wanted(&self, cx: &App) -> Option<Option<ChangesScope>> {
        let turns = match self.scope {
            Scope::Uncommitted => return Some(Some(ChangesScope::Uncommitted)),
            Scope::Branch => return Some(Some(ChangesScope::Branch)),
            Scope::LastTurn | Scope::Chat => {
                let Some(chat) = &self.chat else {
                    return Some(None);
                };
                let store = chat.store.read(cx);
                if store.is_loading() {
                    return None;
                }
                let turns = match self.scope {
                    Scope::LastTurn => (store.last_finished_turn())
                        .filter(|turn| store.changes().contains_key(turn))
                        .map(|turn| [turn, turn]),
                    _ => store.changed_turns(),
                };
                turns.map(|turns| (store.thread_id(), turns))
            }
        };
        Some(turns.map(|(thread_id, [first, last])| ChangesScope::Turns {
            thread_id,
            first,
            last,
        }))
    }

    // Called when it's drawn, so nothing is asked for while the tab is hidden. One at a time, and
    // what's shown stays until the new is in.
    fn load_if_stale(&mut self, cx: &mut Context<Self>) {
        if !self.stale || self.load_task.is_some() {
            return;
        }
        let (Some(place), Some(wanted)) = (&self.place, self.wanted(cx)) else {
            return;
        };
        self.stale = false;
        self.asked = Some(wanted);
        let Some(scope) = wanted else {
            self.show(ChangedFiles {
                prefix: String::new(),
                files: Vec::new(),
                more: false,
                base: None,
            });
            return;
        };
        let client = place.client.clone();
        let found = client.changed_files(place.root, scope, cx);
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let shown = this.update(cx, |this, cx| {
                match found {
                    Ok(found) => this.show(found),
                    Err(error) => this.files.set(Err(told(error, &client))),
                }
                cx.notify();
            });
            if shown.is_err() {
                return;
            }
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| {
                this.load_task = None;
                if this.stale {
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    // Keeps the place it's scrolled to and the files that are open.
    fn show(&mut self, found: ChangedFiles) {
        let paths = |found: &ChangedFiles| -> Vec<String> {
            (found.files.iter().map(|file| file.path.clone()))
                // The row that says there are more.
                .chain(found.more.then(String::new))
                .collect()
        };
        let old = self.files.ready().map(paths).unwrap_or_default();
        let new = paths(&found);
        let same = (old.iter().zip(&new)).take_while(|(a, b)| a == b).count();
        let left = old.len().min(new.len()) - same;
        let same_end = (old.iter().rev().zip(new.iter().rev()))
            .take(left)
            .take_while(|(a, b)| a == b)
            .count();
        if old != new {
            let replaced = same..old.len() - same_end;
            self.list.splice(replaced, new.len() - same_end - same);
        }
        self.open
            .retain(|path, _| found.files.iter().any(|file| file.path == *path));
        for open in self.open.values_mut() {
            open.stale = true;
        }
        if found.base.is_some() {
            self.base = found.base.clone();
        }
        self.files = Loaded::Ready(found);
    }

    pub(crate) fn toggle(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.open.remove(path).is_none() {
            self.open.insert(path.to_owned(), OpenDiff::new());
        } else if self.place_of(path) == Some(self.list.logical_scroll_top().item_ix) {
            self.top_row_whole();
        }
        self.resized(path);
        cx.notify();
    }

    // For when its diff goes, or the row would be left scrolled past.
    fn top_row_whole(&self) {
        self.list.scroll_to(ListOffset {
            item_ix: self.list.logical_scroll_top().item_ix,
            offset_in_item: px(0.),
        });
    }

    fn all_open(&self) -> bool {
        (self.files.ready()).is_some_and(|found| {
            (found.files.iter()).all(|file| self.open.contains_key(&file.path))
        })
    }

    pub(crate) fn toggle_all(&mut self, cx: &mut Context<Self>) {
        if self.all_open() {
            self.open.clear();
            self.top_row_whole();
        } else if let Some(found) = self.files.ready() {
            for file in &found.files {
                (self.open.entry(file.path.clone())).or_insert_with(OpenDiff::new);
            }
        }
        self.list.remeasure();
        cx.notify();
    }

    fn place_of(&self, path: &str) -> Option<usize> {
        let found = self.files.ready()?;
        found.files.iter().position(|file| file.path == path)
    }

    fn resized(&self, path: &str) {
        if let Some(ix) = self.place_of(path) {
            self.list.remeasure_items(ix..ix + 1);
        }
    }

    // Called for the rows that are drawn, so opening all of them reads only those.
    fn read_if_stale(&mut self, file: &GitCommitFile, cx: &mut Context<Self>) {
        let (Some(place), Some(Some(scope))) = (&self.place, self.asked) else {
            return;
        };
        let Some(open) = self.open.get_mut(&file.path) else {
            return;
        };
        if !open.stale || open.load.is_some() {
            return;
        }
        open.stale = false;
        let client = place.client.clone();
        let read = client.read_changed_file(place.root, scope, file, cx);
        let file = file.clone();
        open.load = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            let highlighting = this.update(cx, |this, cx| {
                this.with_open(&file.path, cx, |open| match read {
                    Ok(texts) => open.set(&file, texts),
                    Err(error) => {
                        open.diff.set(Err(told(error, &client)));
                        None
                    }
                })
            });
            if let Ok(Some(Some(highlighting))) = highlighting {
                let highlights = (cx.background_executor())
                    .spawn(async move { highlighting.run() })
                    .await;
                this.update(cx, |this, cx| {
                    this.with_open(&file.path, cx, |open| {
                        if let Loaded::Ready(diff) = &mut open.diff {
                            diff.set_highlights(highlights);
                        }
                    })
                })
                .ok();
            }
            // Drops this task, so it's the last thing it does.
            this.update(cx, |this, cx| {
                this.with_open(&file.path, cx, |open| open.load = None)
            })
            .ok();
        }));
    }

    fn with_open<R>(
        &mut self,
        path: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut OpenDiff) -> R,
    ) -> Option<R> {
        let changed = change(self.open.get_mut(path)?);
        self.resized(path);
        cx.notify();
        Some(changed)
    }
}

impl ChangesView {
    fn header(&self, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let scope = self.scope;
        let icon = Icon::new(scope.icon())
            .icon_size(IconSize::Small)
            .color(Color::Muted)
            .into_any_element();
        let hover = cx.theme().colors.hover;
        let found = (self.files.ready()).filter(|found| !found.files.is_empty());
        let all_open = self.all_open();
        header(cx)
            .child(
                DropdownMenu::new("changes-scope")
                    .trigger_with(move |open| {
                        let label = scope.label().into();
                        picker("changes-scope-picker", icon, label, px(170.), open, hover)
                    })
                    .menu(move |_, cx| scope_items(&this, cx)),
            )
            .children(found.map(|found| {
                let files = match (found.files.len(), found.more) {
                    (1, _) => "1 file".to_owned(),
                    (n, false) => format!("{n} files"),
                    (n, true) => format!("Over {n} files"),
                };
                (div().min_w_0().ml(px(4.)).flex().items_center().gap(px(7.)))
                    .overflow_hidden()
                    .child(muted(files))
                    .child(counts(total(&found.files), cx))
            }))
            .child(div().flex_1())
            .children(found.map(|_| {
                let (icon, told) = match all_open {
                    true => (IconName::ChevronsDownUp, "Collapse all"),
                    false => (IconName::ChevronsUpDown, "Expand all"),
                };
                Button::new("changes-toggle-all")
                    .icon(icon)
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .with_tooltip(Tooltip::new(told))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx)))
            }))
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let found = match &self.files {
            Loaded::Not => return loading().into_any_element(),
            Loaded::Failed(told) => return note(told.clone()).into_any_element(),
            Loaded::Ready(found) => found,
        };
        if found.files.is_empty() {
            return note(self.nothing()).into_any_element();
        }
        div()
            .relative()
            .size_full()
            .pt(px(6.))
            .child(
                (div().relative().size_full().overflow_hidden())
                    .child(list(self.list.clone(), cx.processor(Self::row)).size_full())
                    .children(self.pinned(found, cx)),
            )
            .child(Scrollbar::vertical(&self.list))
            .into_any_element()
    }

    fn nothing(&self) -> SharedString {
        match self.scope {
            Scope::LastTurn | Scope::Chat if self.chat.is_none() => "No chat open".into(),
            Scope::Uncommitted => "No changes since the last commit".into(),
            Scope::LastTurn => "The last turn changed no files".into(),
            Scope::Chat => "This chat changed no files".into(),
            Scope::Branch => match &self.base {
                Some(base) => format!("No changes compared with {base}").into(),
                None => "No changes on this branch".into(),
            },
        }
    }

    fn row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(found) = self.files.ready() else {
            return div().into_any_element();
        };
        let len = found.files.len();
        let Some(file) = found.files.get(ix).cloned() else {
            return (div().px(px(26.)).py(px(8.)))
                .child(muted(format!("Only the first {len} are listed")))
                .into_any_element();
        };
        self.read_if_stale(&file, cx);
        let open = self.open.get(&file.path);
        div()
            .w_full()
            .px(px(8.))
            .when(ix + 1 == len, |el| el.pb(px(12.)))
            .child(self.file(("change", ix), &file, cx))
            .children(open.map(|open| div().py(px(6.)).child(self.diff(&file, open, cx))))
            .into_any_element()
    }

    // The name of the file whose diff is at the top, until the next one's pushes it out.
    fn pinned(&self, found: &ChangedFiles, cx: &Context<Self>) -> Option<AnyElement> {
        let top = self.list.logical_scroll_top();
        let file =
            (found.files.get(top.item_ix)).filter(|file| self.open.contains_key(&file.path))?;
        if top.offset_in_item <= px(0.) {
            return None;
        }
        // Unknown for a frame after the row changes its size.
        let bounds = self.list.bounds_for_item(top.item_ix);
        let left = bounds.map_or(ROW, |bounds| {
            bounds.bottom() - self.list.viewport_bounds().top()
        });
        Some(
            div()
                .absolute()
                .top((left - ROW).min(px(0.)))
                .left_0()
                .right_0()
                .px(px(8.))
                .bg(cx.theme().colors.bg)
                .occlude()
                .child(self.file("change-pinned", file, cx))
                .into_any_element(),
        )
    }

    fn file(
        &self,
        id: impl Into<gpui::ElementId>,
        file: &GitCommitFile,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = id.into();
        let hover = cx.theme().colors.hover;
        let path = file.path.clone();
        let marked = self.menu_for.as_ref() == Some(&path);
        let actions = (self.hovered.as_ref() == Some(&path))
            .then(|| self.path_in_root(file))
            .flatten()
            .map(|in_root| self.actions(in_root, cx));
        let row = file_row(id.clone(), file, self.open.contains_key(&path), cx)
            .debug_selector({
                let id = id.clone();
                move || id.to_string()
            })
            .when(marked, |row| row.bg(hover))
            .when_some(renamed(file).filter(|_| !marked), |row, renamed| {
                row.with_tooltip(Tooltip::new(renamed))
            })
            .on_hover(cx.listener({
                let path = path.clone();
                move |this, over: &bool, _, cx| {
                    if *over {
                        this.hovered = Some(path.clone());
                    } else if this.hovered.as_ref() == Some(&path) {
                        this.hovered = None;
                    }
                    cx.notify();
                }
            }))
            .on_click(cx.listener({
                let path = path.clone();
                move |this, _, _, cx| this.toggle(&path, cx)
            }))
            .children(actions)
            .children(file.lines.map(|lines| counts(lines, cx)));
        let this = cx.entity().downgrade();
        let opened = this.clone();
        let file = file.clone();
        ContextMenu::new(SharedString::from(format!("{id}-menu:{path}")))
            .w_full()
            .child(row)
            .on_open_change(move |open, _, cx| {
                (opened.update(cx, |this, cx| {
                    if open {
                        this.menu_for = Some(path.clone());
                    } else if this.menu_for.as_ref() == Some(&path) {
                        this.menu_for = None;
                    }
                    cx.notify();
                }))
                .ok();
            })
            .menu(move |_, cx| file_items(&this, &file, cx))
            .into_any_element()
    }

    fn actions(&self, path: String, cx: &Context<Self>) -> impl IntoElement + use<> {
        let button = |id: &'static str, icon, told, act: Act| {
            let path = path.clone();
            Button::new(id)
                .icon(icon)
                .size(ButtonSize::XSmall)
                .variant(ButtonVariant::Ghost)
                .with_tooltip(Tooltip::new(told))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Or the row would open too.
                    cx.stop_propagation();
                    act(this, path.clone(), cx);
                }))
        };
        (div().flex_none().flex().gap(px(2.)))
            .child(button(
                "change-add",
                IconName::ChatRound,
                "Add to chat",
                Self::add_to_chat,
            ))
            .child(button(
                "change-open",
                IconName::File,
                "Open file",
                Self::open_file,
            ))
    }

    fn diff(&self, file: &GitCommitFile, open: &OpenDiff, cx: &Context<Self>) -> AnyElement {
        let diff = match &open.diff {
            Loaded::Not => return (div().p(px(8.)).child(Spinner::new())).into_any_element(),
            Loaded::Failed(told) => {
                return (div().px(px(26.)).py(px(4.)))
                    .child(muted(told.clone()))
                    .into_any_element();
            }
            Loaded::Ready(diff) => diff,
        };
        let this = cx.entity().downgrade();
        let mut view = DiffView::new(diff, format!("changes-diff-{}", file.path));
        if let Some(path) = self.path_in_root(file) {
            let this = this.clone();
            view = view.on_add_line(move |line, _, cx| {
                let lines = LineRange {
                    start: line,
                    end: line,
                };
                this.update(cx, |this, cx| this.mention(path.clone(), Some(lines), cx))
                    .ok();
            });
        }
        if open.all_lines {
            return view.render(cx);
        }
        let path = file.path.clone();
        view.max_lines(FIRST_LINES)
            .on_show_all(move |_, cx| {
                this.update(cx, |this, cx| {
                    this.with_open(&path, cx, |open| open.all_lines = true);
                })
                .ok();
            })
            .render(cx)
    }

    // `None` for one that's gone, or above the root, which can't be opened.
    fn path_in_root(&self, file: &GitCommitFile) -> Option<String> {
        let prefix = &self.files.ready()?.prefix;
        let path = file.path.strip_prefix(prefix.as_str())?;
        (file.status != GitStatus::Deleted).then(|| path.to_owned())
    }

    fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(place) = &self.place else {
            return;
        };
        let file = OpenFile {
            client: place.client.clone(),
            root: place.root,
            path,
            line: None,
        };
        Workspace::global(cx).update(cx, |workspace, cx| workspace.open_file(file, cx));
    }

    fn add_to_chat(&mut self, path: String, cx: &mut Context<Self>) {
        self.mention(path, None, cx);
    }

    fn mention(&mut self, path: String, lines: Option<LineRange>, cx: &mut Context<Self>) {
        if let Some(place) = &self.place {
            cx.emit(Mention {
                client: place.client.clone(),
                root: place.root,
                path,
                directory: false,
                lines,
            });
        }
    }
}

type Act = fn(&mut ChangesView, String, &mut Context<ChangesView>);

fn scope_items(this: &WeakEntity<ChangesView>, cx: &App) -> Menu {
    let Some(view) = this.upgrade() else {
        return Menu::new();
    };
    let picked = view.read(cx).scope;
    Scope::ALL.into_iter().fold(Menu::new(), |menu, scope| {
        let this = this.clone();
        menu.item(
            MenuItem::new(scope.label())
                .icon(scope.icon())
                .checked(picked == scope)
                .on_click(move |_, cx| {
                    this.update(cx, |this, cx| this.pick(scope, cx)).ok();
                }),
        )
    })
}

fn file_items(this: &WeakEntity<ChangesView>, file: &GitCommitFile, cx: &App) -> Menu {
    let path = (this.upgrade()).and_then(|view| view.read(cx).path_in_root(file));
    let item = |label: &'static str, icon, act: Act| {
        let (this, path) = (this.clone(), path.clone());
        MenuItem::new(label)
            .icon(icon)
            .disabled(path.is_none())
            .on_click(move |_, cx| {
                if let Some(path) = path.clone() {
                    this.update(cx, |this, cx| act(this, path, cx)).ok();
                }
            })
    };
    Menu::new()
        .item(item("Open file", IconName::File, ChangesView::open_file))
        .item(item(
            "Add to chat",
            IconName::ChatRound,
            ChangesView::add_to_chat,
        ))
        .separator()
        .item(copy_item("Copy path", file.path.clone()))
}

fn told(error: ClientError, client: &Client) -> SharedString {
    match error {
        ClientError::Command(error) if error.code == ErrorCode::Unsupported => {
            format!("Update Kune on {} to see its changes", client.host().name).into()
        }
        error => message(error, client),
    }
}

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.place {
            None => note("No project open").into_any_element(),
            Some(place) if place.git.read(cx).is_repository() == Some(false) => {
                note("Not a git repository").into_any_element()
            }
            Some(_) => {
                self.load_if_stale(cx);
                let body = self.body(cx);
                page(self.header(cx), body)
            }
        };
        div()
            .key_context("Changes")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(content)
    }
}
