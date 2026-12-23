use std::{collections::HashMap, rc::Rc, time::Duration};

use client::{Client, ClientError, Commits, GitWatch, HostStoreEvent, ProjectRef};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Render, ScrollHandle, SharedString, Styled,
    Subscription, Task, UniformListScrollHandle, Window, div, px,
};
use project_icon::ProjectIcons;
use protocol::{
    DeviceId, ErrorCode, FileRoot, GitBranch, GitCommit, GitRepository, GitTips, ThreadStatus,
};
use ui::{Color, IconName, InputSize, Text, TextInput, TextInputEvent, TextSize};
use workspace::{Mention, Workspace};

use crate::{details::Details, graph, links::GitHub};

pub(crate) const HEADER: Pixels = px(40.);
const PAGE: u32 = 200;
// The most a host gives at once.
const MAX_PAGE: u32 = 1000;
const FOUND: u32 = 200;
// Typing pauses this long before a search goes to the host; an empty one goes at once.
const SEARCH_DELAY: Duration = Duration::from_millis(140);

// A question about a commit, for a new chat in its project.
#[derive(Clone)]
pub struct Ask {
    pub project: ProjectRef,
    pub text: SharedString,
}

#[derive(Clone)]
pub enum HistoryEvent {
    AddToChat(Mention),
    Ask(Ask),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Page {
    Repositories,
    Commits,
    Commit,
}

pub(crate) enum Loaded<T> {
    Not,
    Failed(SharedString),
    Ready(T),
}

impl<T> Loaded<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }

    // What was there before stays, rather than an error.
    pub fn set(&mut self, result: Result<T, SharedString>) {
        match result {
            Ok(value) => *self = Self::Ready(value),
            Err(error) if self.ready().is_none() => *self = Self::Failed(error),
            Err(_) => {}
        }
    }
}

// The commits listed, and how they're drawn.
#[derive(Default)]
pub(crate) struct Log {
    pub commits: Vec<Rc<GitCommit>>,
    pub rows: Vec<graph::Row>,
    pub width: Pixels,
    pub more: bool,
}

impl Log {
    fn new(found: Commits) -> Self {
        let mut log = Self::default();
        log.extend(found);
        log
    }

    // Commits made since the last page have moved some of it into this one.
    fn extend(&mut self, found: Commits) {
        let known: std::collections::HashSet<&str> = self
            .commits
            .iter()
            .map(|commit| commit.id.as_str())
            .collect();
        let new: Vec<Rc<GitCommit>> = (found.commits.into_iter())
            .filter(|commit| !known.contains(commit.id.as_str()))
            .map(Rc::new)
            .collect();
        self.more = found.more;
        self.commits.extend(new);
        self.rows = graph::rows(self.commits.iter().map(Rc::as_ref));
        self.width = graph::width(&self.rows);
    }
}

pub(crate) struct Repository {
    pub client: Client,
    pub root: FileRoot,
    // `None` inside when it isn't one.
    pub info: Loaded<Option<GitRepository>>,
    pub branches: Vec<GitBranch>,
    pub tips: GitTips,
    pub log: Loaded<Log>,
    pub more_failed: bool,
    pub found: Option<Loaded<Log>>,
    stale: bool,
    load_task: Option<Task<()>>,
    more_task: Option<Task<()>>,
    search_task: Option<Task<()>>,
    _git: Entity<GitWatch>,
    _events: [Subscription; 2],
}

impl Repository {
    fn key(&self) -> (DeviceId, FileRoot) {
        (self.client.host_id(), self.root)
    }

    pub fn project(&self) -> ProjectRef {
        self.client.project_ref(self.root.project_id)
    }

    pub fn github(&self) -> Option<GitHub> {
        GitHub::of(self.info.ready()?.as_ref()?)
    }

    pub fn head(&self) -> Option<&str> {
        let info = self.info.ready()?.as_ref()?;
        info.head.branch.as_deref()
    }

    pub fn is_loading(&self) -> bool {
        self.load_task.is_some()
    }
}

pub struct HistoryView {
    pub(crate) page: Page,
    // `None`: the active tab's.
    pub(crate) picked: Option<ProjectRef>,
    pub(crate) repository: Option<Repository>,
    pub(crate) details: Option<Details>,
    pub(crate) overview: HashMap<ProjectRef, Loaded<Option<GitRepository>>>,
    pub(crate) overview_task: Option<Task<()>>,
    pub(crate) overview_scroll: ScrollHandle,
    pub(crate) input: Entity<TextInput>,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) found_scroll: UniformListScrollHandle,
    // The row whose menu is open.
    pub(crate) menu_for: Option<SharedString>,
    focus_handle: FocusHandle,
}

impl EventEmitter<HistoryEvent> for HistoryView {}

impl Focusable for HistoryView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl HistoryView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Search commits…")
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
        let icons = ProjectIcons::global(cx);
        cx.observe(&icons, |_, _, cx| cx.notify()).detach();
        // The user may be back from pushing or pulling.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh(cx);
            }
        })
        .detach();
        let mut this = Self {
            page: Page::Commits,
            picked: None,
            repository: None,
            details: None,
            overview: HashMap::new(),
            overview_task: None,
            overview_scroll: ScrollHandle::new(),
            input,
            scroll: UniformListScrollHandle::new(),
            found_scroll: UniformListScrollHandle::new(),
            menu_for: None,
            focus_handle: cx.focus_handle(),
        };
        this.sync(cx);
        this
    }

    // Where the commits come from: the picked project, or else the active tab's folder.
    fn wanted(&self, cx: &App) -> Option<(Client, FileRoot)> {
        let Some(picked) = self.picked else {
            let active = Workspace::global(cx).read(cx).active_files(cx);
            return active.map(|(client, root, _)| (client, root));
        };
        let client = Client::for_host(picked.host, cx)?;
        let store = client.host_store();
        let store = store.read(cx);
        (!store.is_loaded() || store.project(picked.project).is_some()).then(|| {
            let root = FileRoot {
                project_id: picked.project,
                thread_id: None,
            };
            (client.clone(), root)
        })
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let mut wanted = self.wanted(cx);
        if wanted.is_none() && self.picked.take().is_some() {
            wanted = self.wanted(cx);
        }
        let key = (wanted.as_ref()).map(|(client, root)| (client.host_id(), *root));
        if key == self.repository.as_ref().map(Repository::key) {
            return;
        }
        self.repository = wanted.map(|(client, root)| {
            let git = client.watch_git(root, cx);
            let _events = [
                cx.observe(&git, |this, _, cx| this.load(cx)),
                cx.subscribe(&client.host_store(), move |this, store, event, cx| {
                    // An agent may have committed or pushed. HEAD's watch doesn't tell of a push.
                    let changed = match event {
                        HostStoreEvent::Snapshot => true,
                        HostStoreEvent::ThreadUpdated(id) => (store.read(cx).thread(*id))
                            .is_some_and(|thread| {
                                thread.project_id == root.project_id
                                    && thread.status != ThreadStatus::Running
                            }),
                        _ => false,
                    };
                    if changed {
                        this.load(cx);
                    }
                }),
            ];
            Repository {
                client,
                root,
                info: Loaded::Not,
                branches: Vec::new(),
                tips: GitTips::Head,
                log: Loaded::Not,
                more_failed: false,
                found: None,
                stale: false,
                load_task: None,
                more_task: None,
                search_task: None,
                _git: git,
                _events,
            }
        });
        self.details = None;
        if self.page == Page::Commit {
            self.page = Page::Commits;
        }
        self.scroll = UniformListScrollHandle::new();
        self.load(cx);
        self.search(cx);
        cx.notify();
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
        if self.page == Page::Repositories {
            self.load_overview(cx);
        }
    }

    // One at a time. What's shown stays until the new is in.
    pub(crate) fn load(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = &mut self.repository else {
            return;
        };
        repository.stale = true;
        if repository.load_task.is_some() {
            return;
        }
        repository.load_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let asked = this.update(cx, |this, cx| {
                    let repository = this.repository.as_mut()?;
                    if !repository.stale {
                        repository.load_task = None;
                        cx.notify();
                        return None;
                    }
                    repository.stale = false;
                    let (client, root) = (&repository.client, repository.root);
                    let tips = repository.tips.clone();
                    // As many as there are, so that it stays where it's scrolled to.
                    let shown = (repository.log.ready()).map_or(0, |log| log.commits.len());
                    let count = (shown as u32).clamp(PAGE, MAX_PAGE);
                    Some((
                        client.repository(root, cx),
                        client.list_branches(root, cx),
                        client.list_commits(root, tips.clone(), None, 0..count, cx),
                        tips,
                    ))
                });
                let Ok(Some((info, branches, commits, tips))) = asked else {
                    return;
                };
                let (info, branches, commits) = futures::join!(info, branches, commits);
                let set = this.update(cx, |this, cx| {
                    let Some(repository) = &mut this.repository else {
                        return;
                    };
                    let client = repository.client.clone();
                    if let Ok(branches) = branches {
                        repository.branches = branches.branches;
                    }
                    let is_one = !matches!(info, Ok(None));
                    (repository.info).set(info.map_err(|error| message(error, &client)));
                    // Another branch may have been picked meanwhile, which is loaded next.
                    if is_one && repository.tips == tips {
                        repository.more_task = None;
                        repository.more_failed = false;
                        let log = commits.map(Log::new);
                        (repository.log).set(log.map_err(|error| message(error, &client)));
                    }
                    cx.notify();
                });
                if set.is_err() {
                    return;
                }
            }
        }));
        cx.notify();
    }

    pub(crate) fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = &mut self.repository else {
            return;
        };
        let busy = repository.load_task.is_some() || repository.more_task.is_some();
        let Some(log) = repository.log.ready().filter(|log| log.more && !busy) else {
            return;
        };
        let from = log.commits.len() as u32;
        let tips = repository.tips.clone();
        let (client, root) = (&repository.client, repository.root);
        let listed = client.list_commits(root, tips, None, from..from + PAGE, cx);
        repository.more_failed = false;
        repository.more_task = Some(cx.spawn(async move |this, cx| {
            let listed = listed.await;
            this.update(cx, |this, cx| {
                let Some(repository) = &mut this.repository else {
                    return;
                };
                repository.more_task = None;
                match (listed, &mut repository.log) {
                    (Ok(commits), Loaded::Ready(log)) => log.extend(commits),
                    (Err(error), _) => {
                        tracing::debug!(%error, "couldn't list more commits");
                        repository.more_failed = true;
                    }
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        self.found_scroll = UniformListScrollHandle::new();
        cx.notify();
        let Some(repository) = &mut self.repository else {
            return;
        };
        repository.search_task = None;
        repository.found = None;
        if query.is_empty() {
            return;
        }
        repository.found = Some(Loaded::Not);
        let (client, root) = (repository.client.clone(), repository.root);
        let tips = repository.tips.clone();
        repository.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            let found = cx.update(|cx| client.list_commits(root, tips, Some(query), 0..FOUND, cx));
            let found = found.await;
            this.update(cx, |this, cx| {
                if let Some(repository) = &mut this.repository {
                    repository.search_task = None;
                    repository.found = Some(match found {
                        Ok(found) => Loaded::Ready(Log::new(found)),
                        Err(error) => Loaded::Failed(message(error, &client)),
                    });
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn pick_tips(&mut self, tips: GitTips, cx: &mut Context<Self>) {
        let Some(repository) = &mut self.repository else {
            return;
        };
        if repository.tips == tips {
            return;
        }
        repository.tips = tips;
        repository.log = Loaded::Not;
        repository.more_task = None;
        self.scroll = UniformListScrollHandle::new();
        self.load(cx);
        self.search(cx);
    }

    // `None` follows the active tab.
    pub(crate) fn pick(
        &mut self,
        project: Option<ProjectRef>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picked = project;
        self.show(Page::Commits, window, cx);
        self.sync(cx);
    }

    pub(crate) fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        self.page = page;
        if page == Page::Repositories {
            self.load_overview(cx);
        }
        // The search field may have had it, and it's gone now.
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && self.page == Page::Commit {
            self.show(Page::Commits, window, cx);
            cx.stop_propagation();
        }
    }
}

// An error in the view's words.
pub(crate) fn message(error: ClientError, client: &Client) -> SharedString {
    match error {
        ClientError::Command(error) if error.code == ErrorCode::Unsupported => {
            format!("Update Kune on {} to see its history", client.host().name).into()
        }
        ClientError::Command(error) => error.message.into(),
        ClientError::Disconnected | ClientError::Refused(_) => {
            format!("{} can’t be reached", client.host().name).into()
        }
        error => error.to_string().into(),
    }
}

// In the middle of an empty page.
pub(crate) fn note(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px(px(24.))
        .text_center()
        .child(Text::new(text).size(TextSize::Small).color(Color::Muted))
}

impl Render for HistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        project_icon::prepare(window, cx);
        let page = match self.page {
            Page::Repositories => self.repositories_page(cx),
            Page::Commits => self.commits_page(cx),
            Page::Commit => self.details_page(cx),
        };
        div()
            .key_context("GitHistory")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(page)
    }
}
