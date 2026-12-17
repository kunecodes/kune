use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use client::Client;
use futures::{StreamExt, channel::mpsc};
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Div, Entity, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, WeakEntity,
    Window, div, img, prelude::FluentBuilder, px, uniform_list,
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind};
use protocol::FileRoot;
use settings::Settings;
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, Icon, IconName, IconSize, InputSize,
    Menu, MenuItem, Modal, ModalWidth, Scrollbar, Text, TextInput, TextInputEvent, TextSize,
    Tooltip, TooltipExt,
};
use workspace::{ActiveFiles, Workspace};

const WATCH_DEBOUNCE: Duration = Duration::from_millis(100);
const MENU_WIDTH: f32 = 210.;
// Like `file_search`'s own wait before a local search.
const REMOTE_SEARCH_DELAY: Duration = Duration::from_millis(140);

// inotify needs a watch per folder, so on Linux only open folders are watched. Elsewhere one
// recursive watch on the root is cheap and holds no handles on the subfolders.
const WATCH_OPEN_FOLDERS: bool = cfg!(target_os = "linux");

#[derive(Default)]
struct Changes {
    paths: HashSet<PathBuf>,
    rescan: bool,
}

impl Changes {
    fn add(&mut self, event: notify::Result<notify::Event>) {
        let event = match event {
            Ok(event) => event,
            Err(error) => {
                tracing::debug!(%error, "File watcher error");
                self.rescan = true;
                return;
            }
        };
        if event.need_rescan() {
            self.rescan = true;
        }
        if matches!(
            event.kind,
            EventKind::Access(_) | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_))
        ) {
            return;
        }
        self.paths.extend(event.paths);
    }
}

struct Entry {
    hidden: bool,
    path: PathBuf,
    name: SharedString,
    directory: bool,
    icon: &'static str,
}

impl Entry {
    fn new(dir: &Path, name: String, directory: bool, hidden: bool) -> Self {
        Self {
            hidden,
            icon: assets::file_icon(&name, directory),
            path: dir.join(&name),
            name: name.into(),
            directory,
        }
    }
}

fn entries(path: &Path) -> io::Result<Vec<Entry>> {
    Ok((file_search::list(path)?.into_iter())
        .map(|listed| Entry::new(path, listed.name, listed.directory, listed.hidden))
        .collect())
}

enum Directory {
    Loading { _task: Task<()> },
    Ready(Vec<Rc<Entry>>),
    Failed,
}

enum Row {
    Item(Rc<Entry>),
    Hint(&'static str),
    Draft,
}

#[derive(Clone, Copy, PartialEq)]
enum NewKind {
    File,
    Folder,
}

struct Draft {
    kind: NewKind,
    parent: PathBuf,
    input: Entity<TextInput>,
    _events: Subscription,
}

struct Rename {
    path: PathBuf,
    input: Entity<TextInput>,
    _events: Subscription,
}

#[derive(Clone)]
struct Target {
    path: PathBuf,
    directory: bool,
}

const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else if cfg!(windows) {
    "Reveal in File Explorer"
} else {
    "Reveal in File Manager"
};

const TRASH_NAME: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && Path::new(name)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn create(kind: NewKind, path: &Path) -> io::Result<()> {
    match kind {
        NewKind::Folder => fs::create_dir_all(path),
        NewKind::File => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map(drop)
        }
    }
}

fn rename_entry(from: &Path, name: &str) -> io::Result<()> {
    let to = from.with_file_name(name);
    // A case-only rename finds the old name on case-insensitive file systems.
    let same = from
        .file_name()
        .is_some_and(|old| old.to_string_lossy().eq_ignore_ascii_case(name));
    if !same && fs::symlink_metadata(&to).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", to.display()),
        ));
    }
    fs::rename(from, to)
}

pub(crate) struct FileTree {
    show_hidden: bool,
    root: Option<PathBuf>,
    // Another device's host: the tree asks it, read-only, instead of this device's disk.
    host: Option<(Client, FileRoot)>,
    files: Option<ActiveFiles>,
    open: HashMap<PathBuf, Directory>,
    rows: Vec<(usize, Row)>,
    draft: Option<Draft>,
    renaming: Option<Rename>,
    focus_pending: bool,
    deleting: Option<Target>,
    delete_open: bool,
    menu_path: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    input: Entity<TextInput>,
    search_task: Option<Task<()>>,
    matches: Option<file_search::Matches>,
    results_scroll: UniformListScrollHandle,
    watcher: Option<RecommendedWatcher>,
    _watch_task: Option<Task<()>>,
}

impl FileTree {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Search files…")
                .start_icon(IconName::Search)
                .size(InputSize::Medium)
                .filled(false)
                .clearable(true)
        });
        cx.subscribe(
            &input,
            |this, input, event: &TextInputEvent, cx| match event {
                TextInputEvent::Changed => this.search(cx),
                TextInputEvent::Cancelled => {
                    input.update(cx, |input, cx| input.set_text("", cx));
                    this.search(cx);
                }
                _ => {}
            },
        )
        .detach();
        cx.observe(&Workspace::global(cx), |this, _, cx| this.sync(cx))
            .detach();
        let mut tree = Self {
            show_hidden: cx
                .device_settings()
                .workbench
                .file_tree_show_hidden
                .unwrap_or(false),
            root: None,
            host: None,
            files: None,
            open: HashMap::new(),
            rows: Vec::new(),
            draft: None,
            renaming: None,
            focus_pending: false,
            deleting: None,
            delete_open: false,
            menu_path: None,
            scroll: UniformListScrollHandle::new(),
            input,
            search_task: None,
            matches: None,
            results_scroll: UniformListScrollHandle::new(),
            watcher: None,
            _watch_task: None,
        };
        tree.sync(cx);
        tree
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let files = Workspace::global(cx).read(cx).active_files(cx);
        let same = match (&files, &self.files) {
            (Some(new), Some(old)) => new.same(old),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.root = files.as_ref().map(|files| PathBuf::from(&files.root));
            self.host = files.as_ref().and_then(|files| files.host.clone());
            self.files = files;
            self.reset(cx);
        }
    }

    fn is_local(&self) -> bool {
        self.host.is_none()
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.renaming = None;
        self.open.clear();
        self.scroll = UniformListScrollHandle::new();
        self.watcher = None;
        self._watch_task = None;
        if let Some(root) = self.root.clone() {
            if self.is_local() {
                self.start_watcher(cx);
            }
            self.load(root, cx);
        }
        self.search(cx);
        self.rebuild(cx);
    }

    fn start_watcher(&mut self, cx: &mut Context<Self>) {
        let (tx, mut rx) = mpsc::unbounded();
        let watcher = notify::recommended_watcher(move |event| {
            tx.unbounded_send(event).ok();
        });
        match watcher {
            Ok(watcher) => self.watcher = Some(watcher),
            Err(error) => {
                tracing::warn!(%error, "Cannot watch files");
                return;
            }
        }
        self._watch_task = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                let mut changes = Changes::default();
                changes.add(event);
                cx.background_executor().timer(WATCH_DEBOUNCE).await;
                while let Ok(event) = rx.try_recv() {
                    changes.add(event);
                }
                let Ok(dirs) = this.update(cx, |this, _| this.changed_dirs(&changes)) else {
                    return;
                };
                if dirs.is_empty() {
                    continue;
                }
                let read = cx
                    .background_spawn(async move {
                        dirs.into_iter()
                            .map(|dir| {
                                let result = entries(&dir);
                                (dir, result)
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                if this.update(cx, |this, cx| this.refresh(read, cx)).is_err() {
                    return;
                }
            }
        }));
    }

    fn changed_dirs(&self, changes: &Changes) -> Vec<PathBuf> {
        if changes.rescan {
            return self.open.keys().cloned().collect();
        }
        let mut dirs = HashSet::new();
        for path in &changes.paths {
            for dir in [Some(path.as_path()), path.parent()].into_iter().flatten() {
                if self.open.contains_key(dir) {
                    dirs.insert(dir.to_owned());
                }
            }
        }
        dirs.into_iter().collect()
    }

    fn refresh(&mut self, read: Vec<(PathBuf, io::Result<Vec<Entry>>)>, cx: &mut Context<Self>) {
        for (dir, result) in read {
            if !self.open.contains_key(&dir) {
                continue;
            }
            let state = directory(&dir, result);
            self.open.insert(dir.clone(), state);
            for stale in stale_children(&dir, &self.open) {
                self.close(&stale);
            }
        }
        self.rebuild(cx);
    }

    fn watch(&mut self, path: &Path) {
        if !WATCH_OPEN_FOLDERS && Some(path) != self.root.as_deref() {
            return;
        }
        let mode = if WATCH_OPEN_FOLDERS {
            RecursiveMode::NonRecursive
        } else {
            RecursiveMode::Recursive
        };
        if let Some(watcher) = &mut self.watcher
            && let Err(error) = watcher.watch(path, mode)
        {
            tracing::warn!(?path, %error, "Cannot watch folder");
        }
    }

    fn close(&mut self, path: &Path) {
        let watcher = &mut self.watcher;
        self.open.retain(|dir, _| {
            if !dir.starts_with(path) {
                return true;
            }
            if WATCH_OPEN_FOLDERS && let Some(watcher) = watcher.as_mut() {
                watcher.unwatch(dir).ok();
            }
            false
        });
    }

    pub(super) fn search_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        cx.update_device_settings(|settings| {
            settings.workbench.file_tree_show_hidden = Some(self.show_hidden);
        });
        self.rebuild(cx);
        self.search(cx);
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.search_task = None;
        self.matches = None;
        cx.notify();
        let Some(root) = self.root.clone() else {
            return;
        };
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.results_scroll = UniformListScrollHandle::new();
        let show_hidden = self.show_hidden;
        let host = self.host.clone();
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let matches = match host {
                None => file_search::search_with_hidden(root, query, show_hidden, cx).await,
                Some((client, root)) => {
                    cx.background_executor().timer(REMOTE_SEARCH_DELAY).await;
                    let found = cx.update(|cx| client.search_files(root, query, show_hidden, cx));
                    match found.await {
                        Ok(files) => file_search::Matches {
                            paths: files.paths.into_iter().map(PathBuf::from).collect(),
                            hidden: files.hidden,
                            truncated: files.truncated,
                            incomplete: files.incomplete,
                        },
                        Err(error) => {
                            tracing::warn!(%error, "couldn't search the host's files");
                            file_search::Matches {
                                incomplete: true,
                                ..Default::default()
                            }
                        }
                    }
                }
            };
            this.update(cx, |this, cx| {
                this.search_task = None;
                this.matches = Some(matches);
                cx.notify();
            })
            .ok();
        }));
    }

    fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.watch(&path);
        let dir = path.clone();
        let listing = self.host.clone().map(|(client, root)| {
            let relative = self.relative(&path).unwrap_or_default();
            let relative = relative.to_string_lossy().replace('\\', "/");
            client.list_directory(root, relative, cx)
        });
        let task = cx.spawn(async move |this, cx| {
            let result = match listing {
                None => {
                    let read = dir.clone();
                    cx.background_spawn(async move { entries(&read) }).await
                }
                Some(listing) => match listing.await {
                    Ok(listed) => Ok((listed.into_iter())
                        .map(|entry| Entry::new(&dir, entry.name, entry.directory, entry.hidden))
                        .collect()),
                    Err(error) => Err(io::Error::other(error.to_string())),
                },
            };
            this.update(cx, |this, cx| {
                let state = directory(&dir, result);
                this.open.insert(dir, state);
                this.rebuild(cx);
            })
            .ok();
        });
        self.open.insert(path, Directory::Loading { _task: task });
    }

    fn toggle(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.open.contains_key(path) {
            self.close(path);
        } else {
            self.load(path.to_owned(), cx);
        }
        self.rebuild(cx);
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        if let Some(root) = &self.root {
            flatten(root, 0, self.show_hidden, &self.open, &mut self.rows);
            if let Some(draft) = &self.draft {
                let at =
                    if draft.parent == *root {
                        Some((0, 0))
                    } else {
                        self.rows.iter().position(|(_, row)| {
                        matches!(row, Row::Item(item) if item.path == draft.parent)
                    })
                    .map(|index| (index + 1, self.rows[index].0 + 1))
                    };
                if let Some((index, depth)) = at {
                    self.rows.insert(index, (depth, Row::Draft));
                }
            }
        }
        cx.notify();
    }

    fn start_new(
        &mut self,
        kind: NewKind,
        parent: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_edits(window, cx);
        self.show_in_tree(&parent, cx);
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder(match kind {
                    NewKind::File => "File name",
                    NewKind::Folder => "Folder name",
                })
                .size(InputSize::XSmall)
                .filled(false)
        });
        let _events = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submitted | TextInputEvent::Blurred => {
                    this.finish_new(true, window, cx)
                }
                TextInputEvent::Cancelled => this.finish_new(false, window, cx),
                _ => {}
            },
        );
        self.focus_pending = true;
        self.draft = Some(Draft {
            kind,
            parent,
            input,
            _events,
        });
        self.rebuild(cx);
    }

    fn cancel_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_new(false, window, cx);
        self.finish_rename(false, window, cx);
    }

    // Clears the search and opens every folder down to `dir`, so its rows can show.
    fn show_in_tree(&mut self, dir: &Path, cx: &mut Context<Self>) {
        if !self.input.read(cx).value().is_empty() {
            self.input.update(cx, |input, cx| input.set_text("", cx));
            self.search(cx);
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let Ok(relative) = dir.strip_prefix(&root) else {
            return;
        };
        let mut path = root;
        for part in relative.components() {
            path.push(part);
            if !self.open.contains_key(&path) {
                self.load(path.clone(), cx);
            }
        }
    }

    fn editing_row(&self) -> Option<(usize, Entity<TextInput>)> {
        let (index, input) = if let Some(draft) = &self.draft {
            let index = self
                .rows
                .iter()
                .position(|(_, row)| matches!(row, Row::Draft));
            (index?, &draft.input)
        } else {
            let rename = self.renaming.as_ref()?;
            let index = self
                .rows
                .iter()
                .position(|(_, row)| matches!(row, Row::Item(item) if item.path == rename.path));
            (index?, &rename.input)
        };
        Some((index, input.clone()))
    }

    fn finish_new(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.take() else {
            return;
        };
        let focused = draft.input.focus_handle(cx).contains_focused(window, cx);
        let name = draft.input.read(cx).value().trim().to_owned();
        if focused {
            window.blur(cx);
        }
        self.rebuild(cx);
        if !commit || name.is_empty() {
            return;
        }
        if !valid_name(&name) {
            tracing::warn!(name, "Invalid file name");
            return;
        }
        let (kind, path) = (draft.kind, draft.parent.join(&name));
        self.run(draft.parent, cx, move || create(kind, &path));
    }

    fn start_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edits(window, cx);
        let Some(parent) = path.parent() else {
            return;
        };
        self.show_in_tree(parent, cx);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .text(name)
                .size(InputSize::XSmall)
                .filled(false)
        });
        input.update(cx, |input, cx| input.select_all_text(cx));
        let _events = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submitted | TextInputEvent::Blurred => {
                    this.finish_rename(true, window, cx)
                }
                TextInputEvent::Cancelled => this.finish_rename(false, window, cx),
                _ => {}
            },
        );
        self.focus_pending = true;
        self.renaming = Some(Rename {
            path,
            input,
            _events,
        });
        self.rebuild(cx);
    }

    fn finish_rename(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = self.renaming.take() else {
            return;
        };
        if rename.input.focus_handle(cx).contains_focused(window, cx) {
            window.blur(cx);
        }
        self.rebuild(cx);
        let name = rename.input.read(cx).value().trim().to_owned();
        let from = rename.path;
        if !commit || name.is_empty() || from.file_name() == Some(name.as_ref()) {
            return;
        }
        if !valid_name(&name) || Path::new(&name).components().count() != 1 {
            tracing::warn!(name, "Invalid file name");
            return;
        }
        let Some(parent) = from.parent().map(Path::to_owned) else {
            return;
        };
        self.run(parent, cx, move || rename_entry(&from, &name));
    }

    // Runs a file operation in the background, then re-reads `dir` without waiting for the
    // watcher.
    fn run(
        &mut self,
        dir: PathBuf,
        cx: &mut Context<Self>,
        op: impl FnOnce() -> io::Result<()> + Send + 'static,
    ) {
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    if let Err(error) = op() {
                        tracing::warn!(?dir, %error, "File operation failed");
                    }
                    let result = entries(&dir);
                    vec![(dir, result)]
                })
                .await;
            this.update(cx, |this, cx| this.refresh(read, cx)).ok();
        })
        .detach();
    }

    fn open_delete_dialog(&mut self, target: Target, cx: &mut Context<Self>) {
        self.deleting = Some(target);
        self.delete_open = true;
        cx.notify();
    }

    fn close_delete_dialog(&mut self, cx: &mut Context<Self>) {
        self.delete_open = false;
        cx.notify();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        self.close_delete_dialog(cx);
        let Some(target) = self.deleting.clone() else {
            return;
        };
        let Some(parent) = target.path.parent().map(Path::to_owned) else {
            return;
        };
        self.run(parent, cx, move || {
            trash::delete(&target.path).map_err(io::Error::other)
        });
    }

    fn relative(&self, path: &Path) -> Option<PathBuf> {
        let root = self.root.as_deref()?;
        Some(path.strip_prefix(root).ok()?.to_owned())
    }

    fn add_to_chat(&self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        let Some(relative) = self.relative(&target.path) else {
            return;
        };
        let mention = relative
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        let Some(view) = Workspace::global(cx)
            .read(cx)
            .active_tab()
            .map(|tab| tab.view().clone())
        else {
            return;
        };
        view.update(cx, |view, cx| {
            view.mention_path(&mention, target.directory, window, cx)
        });
    }

    fn copy_path(&self, path: &Path, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(
            path.to_string_lossy().into_owned(),
        ));
    }

    fn row(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let (depth, row) = &self.rows[index];
        let colors = &cx.theme().colors;
        let line = div()
            .id(("entry", index))
            .h(px(26.))
            .w_full()
            .rounded(px(5.))
            .flex()
            .items_center()
            .pl(px(4. + *depth as f32 * 15.))
            .pr(px(6.))
            .overflow_hidden();
        let item = match row {
            Row::Item(item) => item,
            Row::Hint(label) => {
                return line
                    .pl(px(24. + *depth as f32 * 15.))
                    .child(Text::new(*label).size(TextSize::Small).color(Color::Muted))
                    .into_any_element();
            }
            Row::Draft => {
                let Some(draft) = &self.draft else {
                    return line.into_any_element();
                };
                let icon = match draft.kind {
                    NewKind::File => assets::file_icon("", false),
                    NewKind::Folder => assets::file_icon("", true),
                };
                return line
                    .child(div().w(px(16.)).flex_none())
                    .child(img(icon).size(px(18.)).flex_none())
                    .child(
                        div()
                            .ml(px(6.))
                            .flex_1()
                            .min_w_0()
                            .child(draft.input.clone()),
                    )
                    .into_any_element();
            }
        };
        let expanded = self.open.contains_key(&item.path);
        let renaming = self
            .renaming
            .as_ref()
            .filter(|rename| rename.path == item.path)
            .map(|rename| rename.input.clone());
        let line = line
            .when(renaming.is_none(), |line| {
                line.cursor_pointer().hover(|s| s.bg(colors.hover))
            })
            .when(item.directory && renaming.is_none(), |line| {
                let item = item.clone();
                line.on_click(cx.listener(move |this, _, _, cx| this.toggle(&item.path, cx)))
            })
            .child(div().w(px(16.)).flex_none().flex().items_center().when(
                item.directory,
                |slot| {
                    slot.child(
                        Icon::new(if expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .icon_size(IconSize::XSmall)
                        .color(Color::Muted),
                    )
                },
            ))
            .child(img(item.icon).size(px(18.)).flex_none())
            .map(|line| match renaming {
                Some(input) => line.child(div().ml(px(6.)).flex_1().min_w_0().child(input)),
                None => line.child(
                    div().ml(px(6.)).min_w_0().child(
                        Text::new(item.name.clone())
                            .color(entry_color(item.hidden))
                            .size(TextSize::Small)
                            .truncate(true),
                    ),
                ),
            });
        let target = Target {
            path: item.path.clone(),
            directory: item.directory,
        };
        let menu_open = self.menu_path.as_ref() == Some(&target.path);
        entry_menu(target, line, menu_open, cx)
    }

    fn result(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let matches = self.matches.as_ref().unwrap();
        let path = &matches.paths[index];
        let name = path.file_name().unwrap().to_string_lossy();
        let parent = path.parent().unwrap().to_string_lossy();
        let hover = cx.theme().colors.hover;
        let line = div()
            .id(("match", index))
            .h(px(42.))
            .w_full()
            .rounded(px(5.))
            .flex()
            .items_center()
            .px(px(8.))
            .gap(px(7.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .with_tooltip(Tooltip::new(path.to_string_lossy().into_owned()))
            .child(
                img(assets::file_icon(&name, false))
                    .size(px(18.))
                    .flex_none(),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        Text::new(name.into_owned())
                            .color(entry_color(matches.hidden[index]))
                            .size(TextSize::Small)
                            .truncate(true),
                    )
                    .child(
                        Text::new(if parent.is_empty() {
                            ".".to_owned()
                        } else {
                            parent.into_owned()
                        })
                        .size(TextSize::XSmall)
                        .color(Color::Muted)
                        .truncate(true),
                    ),
            );
        let Some(root) = &self.root else {
            return line.into_any_element();
        };
        let target = Target {
            path: root.join(path),
            directory: false,
        };
        let menu_open = self.menu_path.as_ref() == Some(&target.path);
        entry_menu(target, line, menu_open, cx)
    }
}

fn entry_color(hidden: bool) -> Color {
    if hidden { Color::Muted } else { Color::Default }
}

fn entry_menu(
    target: Target,
    line: Stateful<Div>,
    menu_open: bool,
    cx: &Context<FileTree>,
) -> AnyElement {
    let this = cx.entity().downgrade();
    let path = target.path.clone();
    let line = line.when(menu_open, |line| line.bg(cx.theme().colors.hover));
    let opened = this.clone();
    ContextMenu::new(SharedString::from(format!(
        "file-menu:{}",
        target.path.display()
    )))
    .w_full()
    .child(line)
    .on_open_change(move |open, _, cx| {
        opened
            .update(cx, |this, cx| {
                if open {
                    this.menu_path = Some(path.clone());
                } else if this.menu_path.as_ref() == Some(&path) {
                    this.menu_path = None;
                } else {
                    return;
                }
                cx.notify();
            })
            .ok();
    })
    .menu(move |_, cx| file_menu(this.clone(), target.clone(), cx))
    .into_any_element()
}

type TargetAction = fn(&mut FileTree, &Target, &mut Window, &mut Context<FileTree>);

fn new_in_target(
    kind: NewKind,
    this: &mut FileTree,
    target: &Target,
    window: &mut Window,
    cx: &mut Context<FileTree>,
) {
    let dir = match target.directory {
        true => target.path.clone(),
        false => target.path.parent().unwrap_or(&target.path).to_owned(),
    };
    this.start_new(kind, dir, window, cx)
}

fn on_target(
    this: &WeakEntity<FileTree>,
    target: &Target,
    f: TargetAction,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let (this, target) = (this.clone(), target.clone());
    move |window, cx| {
        this.update(cx, |this, cx| f(this, &target, window, cx))
            .ok();
    }
}

fn hidden_files_item(this: &WeakEntity<FileTree>, cx: &App) -> MenuItem {
    let this = this.clone();
    MenuItem::new("Show Hidden Files")
        .icon(IconName::Eye)
        .checked(this.upgrade().is_some_and(|tree| tree.read(cx).show_hidden))
        .on_click(move |_, cx| {
            this.update(cx, FileTree::toggle_hidden).ok();
        })
}

fn is_local(this: &WeakEntity<FileTree>, cx: &App) -> bool {
    this.upgrade().is_some_and(|tree| tree.read(cx).is_local())
}

fn new_items(
    menu: Menu,
    action: impl Fn(TargetAction) -> Box<dyn Fn(&mut Window, &mut App)>,
) -> Menu {
    menu.item(
        MenuItem::new("New File")
            .icon(IconName::DocumentAdd)
            .on_click(action(|this, target, window, cx| {
                new_in_target(NewKind::File, this, target, window, cx)
            })),
    )
    .item(
        MenuItem::new("New Folder")
            .icon(IconName::AddFolder)
            .on_click(action(|this, target, window, cx| {
                new_in_target(NewKind::Folder, this, target, window, cx)
            })),
    )
    .separator()
}

fn file_menu(this: WeakEntity<FileTree>, target: Target, cx: &App) -> Menu {
    let action = |f: TargetAction| on_target(&this, &target, f);
    let local = is_local(&this, cx);
    let mut menu = Menu::new().width(px(MENU_WIDTH));
    if local {
        menu = new_items(menu, |f| Box::new(action(f)));
        menu = menu.item(
            MenuItem::new(REVEAL_LABEL)
                .icon(IconName::Folder)
                .on_click(action(|_, target, _, cx| cx.reveal_path(&target.path))),
        );
    }
    let menu = menu
        .item(
            MenuItem::new("Add to Chat")
                .icon(IconName::ChatRound)
                .on_click(action(|this, target, window, cx| {
                    this.add_to_chat(target, window, cx)
                })),
        )
        .separator()
        .item(
            MenuItem::new("Copy Path")
                .icon(IconName::Copy)
                .on_click(action(|this, target, _, cx| {
                    this.copy_path(&target.path, cx)
                })),
        )
        .item(
            MenuItem::new("Copy Relative Path")
                .icon(IconName::Copy)
                .on_click(action(|this, target, _, cx| {
                    if let Some(relative) = this.relative(&target.path) {
                        this.copy_path(&relative, cx);
                    }
                })),
        )
        .separator()
        .item(hidden_files_item(&this, cx))
        .item(
            MenuItem::new("Refresh")
                .icon(IconName::Refresh)
                .on_click(action(|this, _, _, cx| this.reset(cx))),
        );
    if !local {
        return menu;
    }
    menu.separator()
        .item(MenuItem::new("Rename").icon(IconName::Pen).on_click(action(
            |this, target, window, cx| this.start_rename(target.path.clone(), window, cx),
        )))
        .item(
            MenuItem::new("Delete…")
                .icon(IconName::Trash)
                .destructive(true)
                .on_click(action(|this, target, _, cx| {
                    this.open_delete_dialog(target.clone(), cx)
                })),
        )
}

fn directory(dir: &Path, result: io::Result<Vec<Entry>>) -> Directory {
    match result {
        Ok(items) => Directory::Ready(items.into_iter().map(Rc::new).collect()),
        Err(error) => {
            tracing::warn!(?dir, %error, "Cannot read folder");
            Directory::Failed
        }
    }
}

fn stale_children(dir: &Path, open: &HashMap<PathBuf, Directory>) -> Vec<PathBuf> {
    let Some(Directory::Ready(items)) = open.get(dir) else {
        return Vec::new();
    };
    open.keys()
        .filter(|path| {
            path.parent() == Some(dir)
                && !items
                    .iter()
                    .any(|item| item.directory && item.path == **path)
        })
        .cloned()
        .collect()
}

fn flatten(
    path: &Path,
    depth: usize,
    show_hidden: bool,
    open: &HashMap<PathBuf, Directory>,
    rows: &mut Vec<(usize, Row)>,
) {
    let hint = match open.get(path) {
        None => return,
        Some(Directory::Loading { .. }) => "Loading…",
        Some(Directory::Failed) => "Cannot read folder",
        Some(Directory::Ready(items)) => {
            let start = rows.len();
            for item in items.iter().filter(|item| show_hidden || !item.hidden) {
                rows.push((depth, Row::Item(item.clone())));
                if item.directory {
                    flatten(&item.path, depth + 1, show_hidden, open, rows);
                }
            }
            if rows.len() > start {
                return;
            }
            "Empty folder"
        }
    };
    rows.push((depth, Row::Hint(hint)));
}

impl Render for FileTree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The field's row may only exist once its folder has loaded.
        if self.focus_pending
            && let Some((index, input)) = self.editing_row()
        {
            self.focus_pending = false;
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            window.focus(&input.focus_handle(cx), cx);
        }
        let name = self
            .root
            .as_deref()
            .map(|root| {
                root.file_name()
                    .unwrap_or(root.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_else(|| "Files".into());
        let border = cx.theme().colors.border;
        let searching = self.matches.is_some() || self.search_task.is_some();
        let scroll = if searching {
            &self.results_scroll
        } else {
            &self.scroll
        };
        let count = if searching {
            self.matches.as_ref().map_or(0, |m| m.paths.len())
        } else {
            self.rows.len()
        };
        let list = uniform_list(
            if searching { "file-results" } else { "files" },
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|i| {
                        if this.matches.is_some() {
                            this.result(i, cx).into_any_element()
                        } else {
                            this.row(i, cx).into_any_element()
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(scroll)
        .size_full();
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(40.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .pl(px(14.))
                    .pr(px(7.))
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div().flex_1().min_w_0().child(
                            Text::new(name)
                                .weight(FontWeight::SEMIBOLD)
                                .size(TextSize::Small)
                                .truncate(true),
                        ),
                    )
                    .when(self.root.is_some(), |header| {
                        header
                            .child(
                                Button::new("toggle-hidden-files")
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Small)
                                    .icon(if self.show_hidden {
                                        IconName::Eye
                                    } else {
                                        IconName::EyeClosed
                                    })
                                    .selected(self.show_hidden)
                                    .with_tooltip(Tooltip::new(if self.show_hidden {
                                        "Hide hidden files"
                                    } else {
                                        "Show hidden files"
                                    }))
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_hidden(cx))),
                            )
                            .child(
                                Button::new("refresh-files")
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Small)
                                    .icon(IconName::Refresh)
                                    .with_tooltip(Tooltip::new("Refresh file tree"))
                                    .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                            )
                    }),
            )
            .when(self.root.is_some(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .px(px(8.))
                        .pt(px(5.))
                        .child(self.input.clone()),
                )
            })
            .when(searching, |el| {
                let label = match &self.matches {
                    None => "Searching…".to_owned(),
                    Some(m) if m.paths.is_empty() && m.incomplete => {
                        "Couldn’t search all folders".into()
                    }
                    Some(m) if m.paths.is_empty() => "No matching files".into(),
                    Some(m) if m.truncated => format!("Top {} matches", m.paths.len()),
                    Some(m) if m.incomplete => format!("{} found · partial results", m.paths.len()),
                    Some(m) if m.paths.len() == 1 => "1 file".into(),
                    Some(m) => format!("{} files", m.paths.len()),
                };
                el.child(
                    div()
                        .flex_none()
                        .pl(px(14.))
                        .pt(px(6.))
                        .child(Text::new(label).size(TextSize::XSmall).color(Color::Muted)),
                )
            })
            .when(self.root.is_none(), |el| {
                el.child(
                    div().p(px(14.)).child(
                        Text::new("No project open")
                            .size(TextSize::Small)
                            .color(Color::Muted),
                    ),
                )
            })
            .child(
                ContextMenu::new("file-tree-menu")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px(px(5.))
                    .py(px(6.))
                    .child(list)
                    .child(Scrollbar::vertical(&scroll.0.borrow().base_handle))
                    .when_some(self.root.clone(), |menu, root| {
                        let this = cx.entity().downgrade();
                        menu.menu(move |_, cx| tree_menu(this.clone(), root.clone(), cx))
                    }),
            )
            .child(self.delete_dialog(cx))
    }
}

impl FileTree {
    fn delete_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (name, directory) = self
            .deleting
            .as_ref()
            .map(|target| {
                let name = target
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (name, target.directory)
            })
            .unwrap_or_default();
        let this = cx.entity().downgrade();
        Modal::new("file-tree-delete")
            .open(self.delete_open)
            .width(ModalWidth::Small)
            .title(format!("Delete “{name}”?"))
            .description(if directory {
                format!("The folder and everything in it will be moved to the {TRASH_NAME}.")
            } else {
                format!("The file will be moved to the {TRASH_NAME}.")
            })
            .footer(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        Button::new("file-tree-delete-cancel")
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_delete_dialog(cx))),
                    )
                    .child(
                        Button::new("file-tree-delete-confirm")
                            .label("Delete")
                            .variant(ButtonVariant::Destructive)
                            .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                    ),
            )
            .on_dismiss(move |_, cx| {
                this.update(cx, |this, cx| this.close_delete_dialog(cx))
                    .ok();
            })
    }
}

fn tree_menu(this: WeakEntity<FileTree>, root: PathBuf, cx: &App) -> Menu {
    let target = Target {
        path: root,
        directory: true,
    };
    let action = |f: TargetAction| on_target(&this, &target, f);
    let mut menu = Menu::new().width(px(MENU_WIDTH));
    if is_local(&this, cx) {
        menu = new_items(menu, |f| Box::new(action(f)));
    }
    menu.item(
        MenuItem::new("Copy Path")
            .icon(IconName::Copy)
            .on_click(action(|this, target, _, cx| {
                this.copy_path(&target.path, cx)
            })),
    )
    .separator()
    .item(hidden_files_item(&this, cx))
    .item(
        MenuItem::new("Refresh")
            .icon(IconName::Refresh)
            .on_click(action(|this, _, _, cx| this.reset(cx))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_first_and_only_open_branches_are_visible() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let src = root.join("src");
        fs::create_dir(&src).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        for name in ["src/lib.rs", "README.md", "Cargo.toml", ".env"] {
            fs::write(root.join(name), "").unwrap();
        }
        let read =
            |dir: &Path| Directory::Ready(entries(dir).unwrap().into_iter().map(Rc::new).collect());
        let mut open = HashMap::from([(root.to_owned(), read(root))]);
        let mut rows = Vec::new();
        flatten(root, 0, true, &open, &mut rows);
        assert_eq!(rows.len(), 4);
        open.insert(src.clone(), read(&src));
        rows.clear();
        flatten(root, 0, true, &open, &mut rows);
        let names = rows
            .iter()
            .map(|(depth, row)| match row {
                Row::Item(item) => (*depth, item.name.as_ref()),
                Row::Hint(_) | Row::Draft => panic!("unexpected row"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                (0, "src"),
                (1, "lib.rs"),
                (0, ".env"),
                (0, "Cargo.toml"),
                (0, "README.md")
            ]
        );
    }

    #[test]
    fn hiding_dotfiles_skips_open_hidden_folders() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let config = root.join(".config");
        fs::create_dir(&config).unwrap();
        fs::write(config.join("settings"), "").unwrap();
        fs::write(root.join(".env"), "").unwrap();
        let open = HashMap::from([
            (root.to_owned(), directory(root, entries(root))),
            (config.clone(), directory(&config, entries(&config))),
        ]);
        let mut rows = Vec::new();
        flatten(root, 0, false, &open, &mut rows);
        assert!(matches!(rows.as_slice(), [(0, Row::Hint("Empty folder"))]));
        rows.clear();
        flatten(root, 0, true, &open, &mut rows);
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn new_names_stay_inside_the_folder() {
        assert!(valid_name("main.rs"));
        assert!(valid_name("src/lib.rs"));
        assert!(!valid_name(""));
        assert!(!valid_name("../outside"));
        assert!(!valid_name("/etc/passwd"));
        assert!(!valid_name("./here"));
    }

    #[test]
    fn renames_without_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("a.rs"), "a").unwrap();
        fs::write(root.join("b.rs"), "b").unwrap();
        assert!(rename_entry(&root.join("a.rs"), "b.rs").is_err());
        assert_eq!(fs::read_to_string(root.join("b.rs")).unwrap(), "b");
        rename_entry(&root.join("a.rs"), "c.rs").unwrap();
        assert_eq!(fs::read_to_string(root.join("c.rs")).unwrap(), "a");
        rename_entry(&root.join("c.rs"), "C.rs").unwrap();
        let names = entries(root).unwrap();
        assert!(names.iter().any(|entry| entry.name == "C.rs"));
    }

    #[test]
    fn removed_folders_are_stale() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for dir in ["kept", "gone", "gone/inner"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        let read =
            |dir: &Path| Directory::Ready(entries(dir).unwrap().into_iter().map(Rc::new).collect());
        let mut open = HashMap::from([
            (root.to_owned(), read(root)),
            (root.join("kept"), read(&root.join("kept"))),
            (root.join("gone"), read(&root.join("gone"))),
        ]);
        assert!(stale_children(root, &open).is_empty());
        fs::remove_dir_all(root.join("gone")).unwrap();
        open.insert(root.to_owned(), read(root));
        assert_eq!(stale_children(root, &open), [root.join("gone")]);
    }
}
