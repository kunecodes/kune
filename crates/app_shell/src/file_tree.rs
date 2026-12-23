use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path},
    rc::Rc,
    time::Duration,
};

use client::{Client, ClientError, FileMatches, FileWatch, FilesChanged, GitWatch};
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Div, Entity, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, WeakEntity,
    Window, div, img, prelude::FluentBuilder, px, uniform_list,
};
use protocol::{DeviceId, DirEntry, FileRoot, GitChange, GitStatus, HostPath};
use settings::Settings;
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, Icon, IconName, IconSize, InputSize,
    Menu, MenuItem, Modal, ModalWidth, Scrollbar, Text, TextInput, TextInputEvent, TextSize,
    Tooltip, TooltipExt,
};
use workspace::{Mention, OpenFile, Workspace};

use crate::{Workbench, right_sidebar::FilePlace};

const MENU_WIDTH: f32 = 210.;

// Typing pauses this long before a search goes to the host; an empty one goes at once.
const SEARCH_DELAY: Duration = Duration::from_millis(140);

// Files can change all the time, as in a build; git is asked no more often than this.
const CHANGES_PAUSE: Duration = Duration::from_secs(1);

// Paths in the tree are relative to its root, with `/` between names; "" is the root.
struct Entry {
    hidden: bool,
    path: String,
    name: SharedString,
    directory: bool,
    icon: &'static str,
}

impl Entry {
    fn new(dir: &str, entry: DirEntry) -> Self {
        Self {
            hidden: entry.hidden,
            icon: assets::file_icon(&entry.name, entry.directory),
            path: join(dir, &entry.name),
            name: entry.name.into(),
            directory: entry.directory,
        }
    }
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
    parent: String,
    input: Entity<TextInput>,
    _events: Subscription,
}

struct Rename {
    path: String,
    input: Entity<TextInput>,
    _events: Subscription,
}

#[derive(Clone)]
struct Target {
    path: String,
    directory: bool,
}

// The tree's root on its host, and the watch that reports changes under it.
struct Files {
    client: Client,
    root: FileRoot,
    path: HostPath,
    _watch: Entity<FileWatch>,
    _git: Entity<GitWatch>,
    _events: [Subscription; 2],
}

impl Files {
    fn key(&self) -> (DeviceId, FileRoot) {
        (self.client.host_id(), self.root)
    }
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

fn join(dir: &str, name: &str) -> String {
    match dir {
        "" => name.to_owned(),
        dir => format!("{dir}/{name}"),
    }
}

fn parent(path: &str) -> Option<&str> {
    match path {
        "" => None,
        path => Some(path.rsplit_once('/').map_or("", |(parent, _)| parent)),
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn is_within(path: &str, dir: &str) -> bool {
    path == dir
        || dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub(crate) struct FileTree {
    show_hidden: bool,
    files: Option<Files>,
    open: HashMap<String, Directory>,
    rows: Vec<(usize, Row)>,
    // What git says of the files, and of the folders for what's in them.
    changes: HashMap<String, GitStatus>,
    changes_task: Option<Task<()>>,
    changes_stale: bool,
    draft: Option<Draft>,
    renaming: Option<Rename>,
    focus_pending: bool,
    deleting: Option<Target>,
    delete_open: bool,
    menu_path: Option<String>,
    workbench: WeakEntity<Workbench>,
    // The file on screen in the right sidebar, if it's one of this root's.
    viewed: Option<String>,
    // To scroll to once the folders it's in are loaded.
    revealing: Option<String>,
    scroll: UniformListScrollHandle,
    input: Entity<TextInput>,
    search_task: Option<Task<()>>,
    matches: Option<FileMatches>,
    results_scroll: UniformListScrollHandle,
}

impl FileTree {
    pub(crate) fn new(
        workbench: &Entity<Workbench>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
        cx.observe(&Workspace::global(cx), |this, _, cx| {
            this.sync(cx);
            cx.notify();
        })
        .detach();
        // For `viewed`: which file it is, and whether it's on screen.
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        let mut tree = Self {
            show_hidden: cx
                .device_settings()
                .workbench
                .file_tree_show_hidden
                .unwrap_or(false),
            files: None,
            open: HashMap::new(),
            rows: Vec::new(),
            changes: HashMap::new(),
            changes_task: None,
            changes_stale: false,
            draft: None,
            renaming: None,
            focus_pending: false,
            deleting: None,
            delete_open: false,
            menu_path: None,
            workbench: workbench.downgrade(),
            viewed: None,
            revealing: None,
            scroll: UniformListScrollHandle::new(),
            input,
            search_task: None,
            matches: None,
            results_scroll: UniformListScrollHandle::new(),
        };
        tree.sync(cx);
        tree
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let active = Workspace::global(cx).read(cx).active_files(cx);
        let key = active
            .as_ref()
            .map(|(client, root, _)| (client.host_id(), *root));
        if key == self.files.as_ref().map(Files::key) {
            return;
        }
        self.files = active.map(|(client, root, path)| {
            let watch = client.watch_files(root, cx);
            let git = client.watch_git(root, cx);
            let _events = [
                cx.subscribe(&watch, |this, _, changed: &FilesChanged, cx| {
                    this.changed(changed, cx)
                }),
                cx.observe(&git, |this, _, cx| this.load_changes(cx)),
            ];
            Files {
                client,
                root,
                path,
                _watch: watch,
                _git: git,
                _events,
            }
        });
        self.changes.clear();
        self.reset(cx);
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.renaming = None;
        self.revealing = None;
        self.open.clear();
        self.scroll = UniformListScrollHandle::new();
        if self.files.is_some() {
            self.load(String::new(), cx);
        }
        self.changes_task = None;
        self.load_changes(cx);
        self.search(cx);
        self.rebuild(cx);
    }

    fn changed(&mut self, changed: &FilesChanged, cx: &mut Context<Self>) {
        let dirs: HashSet<String> = if changed.rescan {
            self.open.keys().cloned().collect()
        } else {
            (changed.paths.iter())
                .flat_map(|path| [Some(path.as_str()), parent(path)])
                .flatten()
                .filter(|dir| self.open.contains_key(*dir))
                .map(str::to_owned)
                .collect()
        };
        for dir in dirs {
            self.refresh(dir, cx);
        }
        self.load_changes(cx);
    }

    // One at a time. The names keep their colors until the new ones are in.
    fn load_changes(&mut self, cx: &mut Context<Self>) {
        self.changes_stale = true;
        if self.changes_task.is_some() {
            return;
        }
        self.changes_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let listed = this.update(cx, |this, cx| {
                    let files = this.files.as_ref().filter(|_| this.changes_stale);
                    let listed = files.map(|files| files.client.list_changes(files.root, cx));
                    this.changes_stale = false;
                    if listed.is_none() {
                        this.changes_task = None;
                    }
                    listed
                });
                let Ok(Some(listed)) = listed else {
                    return;
                };
                match listed.await {
                    Ok(changes) => {
                        let changes = with_folders(changes);
                        let set = this.update(cx, |this, cx| {
                            if this.changes != changes {
                                this.changes = changes;
                                cx.notify();
                            }
                        });
                        if set.is_err() {
                            return;
                        }
                    }
                    Err(error) => tracing::debug!(%error, "couldn't list the changes"),
                }
                cx.background_executor().timer(CHANGES_PAUSE).await;
            }
        }));
    }

    // Re-reads an open folder, keeping its rows until the new ones are in.
    fn refresh(&mut self, dir: String, cx: &mut Context<Self>) {
        let Some(files) = &self.files else {
            return;
        };
        let listed = (files.client).list_directory(files.root, dir.clone(), cx);
        cx.spawn(async move |this, cx| {
            let result = listed.await;
            this.update(cx, |this, cx| {
                if !this.open.contains_key(&dir) {
                    return;
                }
                let state = directory(&dir, result);
                this.open.insert(dir.clone(), state);
                for stale in stale_children(&dir, &this.open) {
                    this.close(&stale);
                }
                this.rebuild(cx);
            })
            .ok();
        })
        .detach();
    }

    fn close(&mut self, path: &str) {
        self.open.retain(|dir, _| !is_within(dir, path));
    }

    pub(super) fn contains_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        let edits = (self.draft.iter().map(|draft| &draft.input))
            .chain(self.renaming.iter().map(|rename| &rename.input));
        (std::iter::once(&self.input).chain(edits))
            .any(|input| input.focus_handle(cx).contains_focused(window, cx))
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
        let Some(files) = &self.files else {
            return;
        };
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.results_scroll = UniformListScrollHandle::new();
        let (client, root, show_hidden) = (files.client.clone(), files.root, self.show_hidden);
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            let search = cx.update(|cx| client.search_files(root, query, show_hidden, cx));
            let matches = search.await.unwrap_or_else(|error| {
                tracing::debug!(%error, "couldn't search the project's files");
                FileMatches {
                    incomplete: true,
                    ..FileMatches::default()
                }
            });
            this.update(cx, |this, cx| {
                this.search_task = None;
                this.matches = Some(matches);
                cx.notify();
            })
            .ok();
        }));
    }

    fn load(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(files) = &self.files else {
            return;
        };
        let listed = (files.client).list_directory(files.root, path.clone(), cx);
        let dir = path.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = listed.await;
            this.update(cx, |this, cx| {
                if !this.open.contains_key(&dir) {
                    return;
                }
                let state = directory(&dir, result);
                this.open.insert(dir, state);
                this.rebuild(cx);
            })
            .ok();
        });
        self.open.insert(path, Directory::Loading { _task: task });
    }

    fn toggle(&mut self, path: &str, cx: &mut Context<Self>) {
        self.revealing = None;
        if self.open.contains_key(path) {
            self.close(path);
        } else {
            self.load(path.to_owned(), cx);
        }
        self.rebuild(cx);
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        if self.files.is_some() {
            flatten("", 0, self.show_hidden, &self.open, &mut self.rows);
            if let Some(draft) = &self.draft {
                let at = if draft.parent.is_empty() {
                    Some((0, 0))
                } else {
                    (self.rows.iter())
                        .position(
                            |(_, row)| matches!(row, Row::Item(item) if item.path == draft.parent),
                        )
                        .map(|index| (index + 1, self.rows[index].0 + 1))
                };
                if let Some((index, depth)) = at {
                    self.rows.insert(index, (depth, Row::Draft));
                }
            }
        }
        self.scroll_to_revealed(cx);
        cx.notify();
    }

    pub(crate) fn reveal(
        &mut self,
        place: &FilePlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (self.files.as_ref()).is_none_or(|files| files.key() != (place.host, place.root)) {
            return;
        }
        self.cancel_edits(window, cx);
        self.show_in_tree(parent(&place.path).unwrap_or_default(), cx);
        self.revealing = Some(place.path.clone());
        self.rebuild(cx);
    }

    fn scroll_to_revealed(&mut self, cx: &mut Context<Self>) {
        let Some(path) = &self.revealing else {
            return;
        };
        let found = find(path, &self.open);
        if matches!(found, Found::Loading) {
            return;
        }
        let Some(path) = self.revealing.take() else {
            return;
        };
        if matches!(found, Found::Hidden) && !self.show_hidden {
            self.toggle_hidden(cx);
        }
        let row = (self.rows.iter())
            .position(|(_, row)| matches!(row, Row::Item(item) if item.path == path));
        if let Some(row) = row {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
    }

    fn start_new(
        &mut self,
        kind: NewKind,
        parent: String,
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
    fn show_in_tree(&mut self, dir: &str, cx: &mut Context<Self>) {
        if !self.input.read(cx).value().is_empty() {
            self.input.update(cx, |input, cx| input.set_text("", cx));
            self.search(cx);
        }
        let mut path = String::new();
        for name in dir.split('/').filter(|name| !name.is_empty()) {
            path = join(&path, name);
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
        let Some(files) = &self.files else {
            return;
        };
        let path = join(&draft.parent, &name);
        let directory = draft.kind == NewKind::Folder;
        let created = (files.client).create_entry(files.root, path, directory, cx);
        self.run(draft.parent, created, cx);
    }

    fn start_rename(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edits(window, cx);
        let Some(parent) = parent(&path) else {
            return;
        };
        self.show_in_tree(parent, cx);
        let name = file_name(&path).to_owned();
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
        if !commit || name.is_empty() || file_name(&from) == name {
            return;
        }
        if !valid_name(&name) || Path::new(&name).components().count() != 1 {
            tracing::warn!(name, "Invalid file name");
            return;
        }
        let (Some(parent), Some(files)) = (parent(&from).map(str::to_owned), &self.files) else {
            return;
        };
        let to = match parent.as_str() {
            "" => name.clone(),
            parent => format!("{parent}/{name}"),
        };
        let place = FilePlace {
            host: files.client.host_id(),
            root: files.root,
            path: from.clone(),
        };
        let renamed = (files.client).rename_entry(files.root, from, name, cx);
        let workbench = self.workbench.clone();
        let renamed = cx.spawn(async move |_, cx| {
            renamed.await?;
            workbench
                .update(cx, |workbench, cx| workbench.file_moved(&place, &to, cx))
                .ok();
            Ok(())
        });
        self.run(parent, renamed, cx);
    }

    // Waits for a file operation on the host, then re-reads `dir` without waiting for the
    // watcher.
    fn run(&mut self, dir: String, op: Task<Result<(), ClientError>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Err(error) = op.await {
                tracing::warn!(dir, %error, "File operation failed");
            }
            this.update(cx, |this, cx| this.refresh(dir, cx)).ok();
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
        let (Some(target), Some(files)) = (self.deleting.clone(), &self.files) else {
            return;
        };
        let Some(parent) = parent(&target.path).map(str::to_owned) else {
            return;
        };
        let trashed = (files.client).trash_entry(files.root, target.path, cx);
        self.run(parent, trashed, cx);
    }

    fn viewed(&self, window: &Window, cx: &App) -> Option<String> {
        let workbench = self.workbench.upgrade()?;
        let file = workbench.read(cx).viewed_file(window, cx)?;
        let key = self.files.as_ref()?.key();
        (key == (file.host, file.root)).then(|| file.path.clone())
    }

    // The rows' paths and how far it's scrolled.
    #[cfg(test)]
    pub(crate) fn shown_paths(&self) -> (Vec<&str>, gpui::Pixels) {
        let paths = (self.rows.iter())
            .filter_map(|(_, row)| match row {
                Row::Item(item) => Some(item.path.as_str()),
                _ => None,
            })
            .collect();
        (paths, -self.scroll.0.borrow().base_handle.offset().y)
    }

    #[cfg(test)]
    pub(crate) fn change(&self, path: &str) -> Option<GitStatus> {
        self.changes.get(path).copied()
    }

    #[cfg(test)]
    pub(crate) fn viewed_path(&self) -> Option<&str> {
        self.viewed.as_deref()
    }

    fn local(&self) -> bool {
        self.files
            .as_ref()
            .is_some_and(|files| files.client.is_local())
    }

    fn absolute(&self, path: &str) -> Option<String> {
        Some(self.files.as_ref()?.path.join(path))
    }

    fn add_to_chat(&self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = &self.files else {
            return;
        };
        let file = Mention {
            client: files.client.clone(),
            root: files.root,
            path: target.path.clone(),
            directory: target.directory,
            lines: None,
        };
        Workspace::global(cx).update(cx, |workspace, cx| workspace.mention(&file, window, cx));
    }

    fn copy_path(&self, path: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(path.to_owned()));
    }

    fn open_file(&self, path: String, cx: &mut Context<Self>) {
        let Some(files) = &self.files else {
            return;
        };
        let file = OpenFile {
            client: files.client.clone(),
            root: files.root,
            path,
            line: None,
        };
        Workspace::global(cx).update(cx, |workspace, cx| workspace.open_file(file, cx));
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
        // What's changed in an open folder shows on the files themselves.
        let status = (self.changes.get(&item.path)).filter(|_| !(item.directory && expanded));
        let renaming = self
            .renaming
            .as_ref()
            .filter(|rename| rename.path == item.path)
            .map(|rename| rename.input.clone());
        let line = line
            .when(renaming.is_none(), |line| {
                line.cursor_pointer().hover(|s| s.bg(colors.hover))
            })
            .when(renaming.is_none(), |line| {
                let item = item.clone();
                line.on_click(cx.listener(move |this, _, _, cx| match item.directory {
                    true => this.toggle(&item.path, cx),
                    false => this.open_file(item.path.clone(), cx),
                }))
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
                            .color(entry_color(item.hidden, status))
                            .size(TextSize::Small)
                            .truncate(true),
                    ),
                ),
            });
        let target = Target {
            path: item.path.clone(),
            directory: item.directory,
        };
        self.entry(target, line, cx)
    }

    fn result(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let matches = self.matches.as_ref().unwrap();
        let found = &matches.matches[index];
        let name = file_name(&found.path);
        let parent = parent(&found.path).unwrap_or_default();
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
            .on_click({
                let path = found.path.clone();
                cx.listener(move |this, _, _, cx| this.open_file(path.clone(), cx))
            })
            .with_tooltip(Tooltip::new(found.path.clone()))
            .child(
                img(assets::file_icon(name, false))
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
                        Text::new(name.to_owned())
                            .color(entry_color(found.hidden, self.changes.get(&found.path)))
                            .size(TextSize::Small)
                            .truncate(true),
                    )
                    .child(
                        Text::new(if parent.is_empty() { "." } else { parent }.to_owned())
                            .size(TextSize::XSmall)
                            .color(Color::Muted)
                            .truncate(true),
                    ),
            );
        let target = Target {
            path: found.path.clone(),
            directory: false,
        };
        self.entry(target, line, cx)
    }

    fn entry(&self, target: Target, line: Stateful<Div>, cx: &Context<Self>) -> AnyElement {
        let path = Some(&target.path);
        let marked = self.menu_path.as_ref() == path || self.viewed.as_ref() == path;
        let line = line.when(marked, |line| line.bg(cx.theme().colors.hover));
        entry_menu(target, line, cx)
    }
}

fn entry_color(hidden: bool, status: Option<&GitStatus>) -> Color {
    match status {
        Some(GitStatus::New) => Color::Success,
        Some(GitStatus::Modified) => Color::Info,
        _ if hidden => Color::Muted,
        _ => Color::Default,
    }
}

// Adds the folders the changes are in: new if all of them are, or else modified.
fn with_folders(changes: Vec<GitChange>) -> HashMap<String, GitStatus> {
    let mut found = HashMap::new();
    for GitChange { path, status } in changes {
        let of_folder = match status {
            GitStatus::New => GitStatus::New,
            _ => GitStatus::Modified,
        };
        let mut dir = parent(&path);
        while let Some(folder) = dir.filter(|dir| !dir.is_empty()) {
            (found.entry(folder.to_owned()))
                .and_modify(|status| {
                    if *status != of_folder {
                        *status = GitStatus::Modified;
                    }
                })
                .or_insert(of_folder);
            dir = parent(folder);
        }
        found.insert(path, status);
    }
    found
}

fn entry_menu(target: Target, line: Stateful<Div>, cx: &Context<FileTree>) -> AnyElement {
    let this = cx.entity().downgrade();
    let path = target.path.clone();
    let opened = this.clone();
    ContextMenu::new(SharedString::from(format!("file-menu:{}", target.path)))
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
        false => parent(&target.path).unwrap_or_default().to_owned(),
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

// Reveal and the full path only mean something on this device.
fn local(this: &WeakEntity<FileTree>, cx: &App) -> bool {
    this.upgrade().is_some_and(|tree| tree.read(cx).local())
}

fn copy_path_item(action: impl Fn(TargetAction) -> MenuItemClick) -> MenuItem {
    MenuItem::new("Copy Path")
        .icon(IconName::Copy)
        .on_click(action(|this, target, _, cx| {
            if let Some(path) = this.absolute(&target.path) {
                this.copy_path(&path, cx);
            }
        }))
}

type MenuItemClick = Box<dyn Fn(&mut Window, &mut App) + 'static>;

fn file_menu(this: WeakEntity<FileTree>, target: Target, cx: &App) -> Menu {
    let action = |f: TargetAction| -> MenuItemClick { Box::new(on_target(&this, &target, f)) };
    let local = local(&this, cx);
    Menu::new()
        .width(px(MENU_WIDTH))
        .item(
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
        .when(local && !target.directory, |menu| {
            menu.item(
                MenuItem::new("Open in Default App")
                    .icon(IconName::OpenNewTab)
                    .on_click(action(|this, target, _, cx| {
                        if let Some(path) = this.absolute(&target.path) {
                            cx.open_with_system(Path::new(&path));
                        }
                    })),
            )
        })
        .when(local, |menu| {
            menu.item(
                MenuItem::new(REVEAL_LABEL)
                    .icon(IconName::Folder)
                    .on_click(action(|this, target, _, cx| {
                        if let Some(path) = this.absolute(&target.path) {
                            cx.reveal_path(Path::new(&path));
                        }
                    })),
            )
        })
        .item(
            MenuItem::new("Add to Chat")
                .icon(IconName::ChatRound)
                .on_click(action(|this, target, window, cx| {
                    this.add_to_chat(target, window, cx)
                })),
        )
        .separator()
        .when(local, |menu| menu.item(copy_path_item(action)))
        .item(
            MenuItem::new("Copy Relative Path")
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
        .separator()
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

fn directory(dir: &str, result: Result<Vec<DirEntry>, ClientError>) -> Directory {
    match result {
        Ok(entries) => Directory::Ready(
            (entries.into_iter())
                .map(|entry| Rc::new(Entry::new(dir, entry)))
                .collect(),
        ),
        Err(error) => {
            tracing::warn!(dir, %error, "Cannot read folder");
            Directory::Failed
        }
    }
}

fn stale_children(dir: &str, open: &HashMap<String, Directory>) -> Vec<String> {
    let Some(Directory::Ready(items)) = open.get(dir) else {
        return Vec::new();
    };
    open.keys()
        .filter(|path| {
            parent(path) == Some(dir)
                && !items
                    .iter()
                    .any(|item| item.directory && item.path == **path)
        })
        .cloned()
        .collect()
}

enum Found {
    // A folder it's in still is.
    Loading,
    // Or in a hidden folder.
    Hidden,
    Shown,
    Gone,
}

fn find(path: &str, open: &HashMap<String, Directory>) -> Found {
    let mut dir = String::new();
    let mut hidden = false;
    for name in path.split('/') {
        let items = match open.get(&dir) {
            Some(Directory::Loading { .. }) => return Found::Loading,
            Some(Directory::Ready(items)) => items,
            Some(Directory::Failed) | None => return Found::Gone,
        };
        dir = join(&dir, name);
        let Some(item) = items.iter().find(|item| item.path == dir) else {
            return Found::Gone;
        };
        hidden |= item.hidden;
    }
    match hidden {
        true => Found::Hidden,
        false => Found::Shown,
    }
}

fn flatten(
    path: &str,
    depth: usize,
    show_hidden: bool,
    open: &HashMap<String, Directory>,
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
        self.viewed = self.viewed(window, cx);
        // The field's row may only exist once its folder has loaded.
        if self.focus_pending
            && let Some((index, input)) = self.editing_row()
        {
            self.focus_pending = false;
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            window.focus(&input.focus_handle(cx), cx);
        }
        let has_root = self.files.is_some();
        let name = self
            .files
            .as_ref()
            .map(|files| {
                let path = files.path.as_str();
                let name = path
                    .trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next();
                name.filter(|name| !name.is_empty())
                    .unwrap_or(path)
                    .to_owned()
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
            self.matches.as_ref().map_or(0, |m| m.matches.len())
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
                    .when(has_root, |header| {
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
            .when(has_root, |el| {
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
                    Some(m) if m.matches.is_empty() && m.incomplete => {
                        "Couldn’t search all folders".into()
                    }
                    Some(m) if m.matches.is_empty() => "No matching files".into(),
                    Some(m) if m.truncated => format!("Top {} matches", m.matches.len()),
                    Some(m) if m.incomplete => {
                        format!("{} found · partial results", m.matches.len())
                    }
                    Some(m) if m.matches.len() == 1 => "1 file".into(),
                    Some(m) => format!("{} files", m.matches.len()),
                };
                el.child(
                    div()
                        .flex_none()
                        .pl(px(14.))
                        .pt(px(6.))
                        .child(Text::new(label).size(TextSize::XSmall).color(Color::Muted)),
                )
            })
            .when(!has_root, |el| {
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
                    .when(has_root, |menu| {
                        let this = cx.entity().downgrade();
                        menu.menu(move |_, cx| tree_menu(this.clone(), cx))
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
            .map(|target| (file_name(&target.path).to_owned(), target.directory))
            .unwrap_or_default();
        let trash = match &self.files {
            Some(files) if !files.client.is_local() => {
                format!("trash on {}", files.client.host().name)
            }
            _ => TRASH_NAME.to_owned(),
        };
        let this = cx.entity().downgrade();
        Modal::new("file-tree-delete")
            .open(self.delete_open)
            .width(ModalWidth::Small)
            .title(format!("Delete “{name}”?"))
            .description(if directory {
                format!("The folder and everything in it will be moved to the {trash}.")
            } else {
                format!("The file will be moved to the {trash}.")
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

fn tree_menu(this: WeakEntity<FileTree>, cx: &App) -> Menu {
    let target = Target {
        path: String::new(),
        directory: true,
    };
    let action = |f: TargetAction| -> MenuItemClick { Box::new(on_target(&this, &target, f)) };
    Menu::new()
        .width(px(MENU_WIDTH))
        .item(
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
        .when(local(&this, cx), |menu| {
            menu.separator().item(copy_path_item(action))
        })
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

    fn ready(dir: &str, entries: &[(&str, bool, bool)]) -> Directory {
        let entries = entries.iter().map(|&(name, directory, hidden)| DirEntry {
            name: name.into(),
            directory,
            hidden,
        });
        Directory::Ready(
            entries
                .map(|entry| Rc::new(Entry::new(dir, entry)))
                .collect(),
        )
    }

    fn names(rows: &[(usize, Row)]) -> Vec<(usize, &str)> {
        rows.iter()
            .map(|(depth, row)| match row {
                Row::Item(item) => (*depth, item.name.as_ref()),
                Row::Hint(_) | Row::Draft => panic!("unexpected row"),
            })
            .collect()
    }

    #[test]
    fn only_open_branches_are_visible() {
        let root = [
            ("src", true, false),
            (".env", false, true),
            ("Cargo.toml", false, false),
        ];
        let mut open = HashMap::from([(String::new(), ready("", &root))]);
        let mut rows = Vec::new();
        flatten("", 0, true, &open, &mut rows);
        assert_eq!(rows.len(), 3);
        open.insert("src".into(), ready("src", &[("lib.rs", false, false)]));
        rows.clear();
        flatten("", 0, true, &open, &mut rows);
        assert_eq!(
            names(&rows),
            [(0, "src"), (1, "lib.rs"), (0, ".env"), (0, "Cargo.toml")]
        );
        let Row::Item(lib) = &rows[1].1 else {
            panic!("expected an entry");
        };
        assert_eq!(lib.path, "src/lib.rs");
    }

    #[test]
    fn hiding_dotfiles_skips_open_hidden_folders() {
        let open = HashMap::from([
            (
                String::new(),
                ready("", &[(".config", true, true), (".env", false, true)]),
            ),
            (
                ".config".into(),
                ready(".config", &[("settings", false, false)]),
            ),
        ]);
        let mut rows = Vec::new();
        flatten("", 0, false, &open, &mut rows);
        assert!(matches!(rows.as_slice(), [(0, Row::Hint("Empty folder"))]));
        rows.clear();
        flatten("", 0, true, &open, &mut rows);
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
    fn removed_folders_are_stale() {
        let mut open = HashMap::from([
            (
                String::new(),
                ready("", &[("kept", true, false), ("gone", true, false)]),
            ),
            ("kept".into(), ready("kept", &[])),
            ("gone".into(), ready("gone", &[("inner", true, false)])),
            ("gone/inner".into(), ready("gone/inner", &[])),
        ]);
        assert!(stale_children("", &open).is_empty());
        open.insert(String::new(), ready("", &[("kept", true, false)]));
        assert_eq!(stale_children("", &open), ["gone"]);
    }

    #[test]
    fn folders_are_colored_by_what_changed_in_them() {
        let change = |path: &str, status| GitChange {
            path: path.into(),
            status,
        };
        let found = with_folders(vec![
            change("a/b/old.rs", GitStatus::Modified),
            change("gone/x.rs", GitStatus::Deleted),
            change("a/b/new.rs", GitStatus::New),
            change("a/c/new.rs", GitStatus::New),
            change("top.rs", GitStatus::New),
        ]);
        let color = |path: &str| entry_color(false, found.get(path));
        for (path, expected) in [
            ("a", Color::Info),
            ("a/b", Color::Info),
            ("a/b/old.rs", Color::Info),
            ("a/b/new.rs", Color::Success),
            ("a/c", Color::Success),
            ("gone", Color::Info),
            ("top.rs", Color::Success),
            ("a/b/same.rs", Color::Default),
            ("", Color::Default),
        ] {
            assert_eq!(color(path), expected, "{path}");
        }
        assert_eq!(entry_color(true, None), Color::Muted);
    }

    #[test]
    fn relative_paths() {
        assert_eq!(join("", "src"), "src");
        assert_eq!(join("src", "lib.rs"), "src/lib.rs");
        assert_eq!(parent("src/lib.rs"), Some("src"));
        assert_eq!(parent("src"), Some(""));
        assert_eq!(parent(""), None);
        assert_eq!(file_name("src/lib.rs"), "lib.rs");
        assert!(is_within("src/lib.rs", "src"));
        assert!(!is_within("srcs/lib.rs", "src"));
        assert!(is_within("anything", ""));
    }
}
