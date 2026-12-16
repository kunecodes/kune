use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use futures::{StreamExt, channel::mpsc};
use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, UniformListScrollHandle, WeakEntity, Window, div, img,
    prelude::FluentBuilder, px, uniform_list,
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, Icon, IconName, IconSize, InputSize,
    Menu, MenuItem, Scrollbar, Text, TextInput, TextInputEvent, TextSize, Tooltip, TooltipExt,
};
use workspace::Workspace;

const WATCH_DEBOUNCE: Duration = Duration::from_millis(100);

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
    path: PathBuf,
    name: SharedString,
    directory: bool,
    icon: &'static str,
}

fn entries(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(path)? {
        let item = item?;
        if item.file_name() == ".git" {
            continue;
        }
        let directory = item.file_type()?.is_dir();
        let name = item.file_name().to_string_lossy().into_owned();
        entries.push(Entry {
            icon: assets::file_icon(&name, directory),
            path: item.path(),
            name: name.into(),
            directory,
        });
    }
    entries.sort_by_cached_key(|entry| (!entry.directory, entry.name.to_lowercase()));
    Ok(entries)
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

pub(crate) struct FileTree {
    root: Option<PathBuf>,
    open: HashMap<PathBuf, Directory>,
    rows: Vec<(usize, Row)>,
    draft: Option<Draft>,
    creating: Option<Task<()>>,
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
            root: None,
            open: HashMap::new(),
            rows: Vec::new(),
            draft: None,
            creating: None,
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
        let root = Workspace::global(cx)
            .read(cx)
            .active_root(cx)
            .map(Path::new);
        if root != self.root.as_deref() {
            self.root = root.map(Path::to_owned);
            self.reset(cx);
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.open.clear();
        self.scroll = UniformListScrollHandle::new();
        self.watcher = None;
        self._watch_task = None;
        if let Some(root) = self.root.clone() {
            self.start_watcher(cx);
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
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let matches = file_search::search(root, query, cx).await;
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
        let task = cx.spawn(async move |this, cx| {
            let read = dir.clone();
            let result = cx.background_spawn(async move { entries(&read) }).await;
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
            flatten(root, 0, &self.open, &mut self.rows);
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
        if !self.input.read(cx).value().is_empty() {
            self.input.update(cx, |input, cx| input.set_text("", cx));
            self.search(cx);
        }
        if !self.open.contains_key(&parent) {
            self.load(parent.clone(), cx);
        }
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
        window.focus(&input.focus_handle(cx), cx);
        self.draft = Some(Draft {
            kind,
            parent,
            input,
            _events,
        });
        self.rebuild(cx);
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
        let (kind, parent) = (draft.kind, draft.parent);
        self.creating = Some(cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    if let Err(error) = create(kind, &parent.join(&name)) {
                        tracing::warn!(?parent, name, %error, "Cannot create");
                    }
                    let result = entries(&parent);
                    vec![(parent, result)]
                })
                .await;
            this.update(cx, |this, cx| {
                this.creating = None;
                this.refresh(read, cx);
            })
            .ok();
        }));
    }

    fn copy_path(&self, path: &Path, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(
            path.to_string_lossy().into_owned(),
        ));
    }

    fn row(&self, index: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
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
                    .child(Text::new(*label).size(TextSize::Small).color(Color::Muted));
            }
            Row::Draft => {
                let Some(draft) = &self.draft else {
                    return line;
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
                    );
            }
        };
        let expanded = self.open.contains_key(&item.path);
        line.cursor_pointer()
            .hover(|s| s.bg(colors.hover))
            .when(item.directory, |line| {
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
            .child(
                div().ml(px(6.)).min_w_0().child(
                    Text::new(item.name.clone())
                        .size(TextSize::Small)
                        .truncate(true),
                ),
            )
    }

    fn result(&self, index: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let path = &self.matches.as_ref().unwrap().paths[index];
        let name = path.file_name().unwrap().to_string_lossy();
        let parent = path.parent().unwrap().to_string_lossy();
        let hover = cx.theme().colors.hover;
        div()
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
            )
    }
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
    open: &HashMap<PathBuf, Directory>,
    rows: &mut Vec<(usize, Row)>,
) {
    let hint = match open.get(path) {
        None => return,
        Some(Directory::Loading { .. }) => "Loading…",
        Some(Directory::Failed) => "Cannot read folder",
        Some(Directory::Ready(items)) if items.is_empty() => "Empty folder",
        Some(Directory::Ready(items)) => {
            for item in items {
                rows.push((depth, Row::Item(item.clone())));
                if item.directory {
                    flatten(&item.path, depth + 1, open, rows);
                }
            }
            return;
        }
    };
    rows.push((depth, Row::Hint(hint)));
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                        header.child(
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
                        menu.menu(move |_, _| tree_menu(this.clone(), root.clone()))
                    }),
            )
    }
}

fn tree_menu(this: WeakEntity<FileTree>, dir: PathBuf) -> Menu {
    let new = |kind: NewKind| {
        let (this, dir) = (this.clone(), dir.clone());
        move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.start_new(kind, dir.clone(), window, cx))
                .ok();
        }
    };
    let copy = {
        let (this, dir) = (this.clone(), dir.clone());
        move |_: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.copy_path(&dir, cx)).ok();
        }
    };
    let refresh = {
        let this = this.clone();
        move |_: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.reset(cx)).ok();
        }
    };
    Menu::new()
        .item(
            MenuItem::new("New Folder")
                .icon(IconName::AddFolder)
                .on_click(new(NewKind::Folder)),
        )
        .item(
            MenuItem::new("New File")
                .icon(IconName::DocumentAdd)
                .on_click(new(NewKind::File)),
        )
        .separator()
        .item(
            MenuItem::new("Copy Path")
                .icon(IconName::Copy)
                .on_click(copy),
        )
        .separator()
        .item(
            MenuItem::new("Refresh")
                .icon(IconName::Refresh)
                .on_click(refresh),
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
        flatten(root, 0, &open, &mut rows);
        assert_eq!(rows.len(), 4);
        open.insert(src.clone(), read(&src));
        rows.clear();
        flatten(root, 0, &open, &mut rows);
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
