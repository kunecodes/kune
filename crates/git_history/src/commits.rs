use std::{ops::Range, rc::Rc};

use client::{Hosts, ProjectRef};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, InteractiveElement, IntoElement, ParentElement,
    Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder, px, uniform_list,
};
use project_icon::ProjectIcon;
use protocol::{GitCommit, GitRef, GitRefKind, GitTips, GitUpstream, Timestamp};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, DropdownMenu, Icon, IconName, IconSize,
    Menu, MenuItem, Scrollbar, Spinner, Text, TextSize, Tooltip, TooltipExt, relative_time,
};

use crate::{
    graph,
    links::{GitHub, pull_request},
    view::{Ask, HEADER, HistoryEvent, HistoryView, Loaded, Log, Page, Repository, note},
};

const ROW: Pixels = px(46.);
const MENU_HEIGHT: Pixels = px(420.);
// In the branch menu, of each kind.
const MAX_BRANCHES: usize = 50;
const SHOWN_REFS: usize = 2;

type Action = fn(&mut HistoryView, &mut Window, &mut Context<HistoryView>);

impl HistoryView {
    pub(crate) fn commits_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let header = self.repository_header(cx);
        let Some(repository) = &self.repository else {
            return page(header, note("No project open"));
        };
        match &repository.info {
            Loaded::Ready(None) => return page(header, note("Not a git repository")),
            Loaded::Failed(error) if repository.log.ready().is_none() => {
                return page(header, note(error.clone()));
            }
            _ => {}
        }
        let searching = repository.found.is_some();
        let shown = repository.found.as_ref().unwrap_or(&repository.log);
        let list = match shown {
            Loaded::Not => loading().into_any_element(),
            Loaded::Failed(error) => note(error.clone()).into_any_element(),
            Loaded::Ready(log) if log.commits.is_empty() => note(match searching {
                true => "No matching commits",
                false => "No commits yet",
            })
            .into_any_element(),
            Loaded::Ready(log) => self.list(log, searching, cx).into_any_element(),
        };
        let bar = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(6.))
            .child(self.branch_menu(repository, cx))
            .child(div().flex_1().min_w_0().child(self.input.clone()));
        let body = (div().size_full().flex().flex_col())
            .child(bar)
            .child(div().flex_1().min_h_0().child(list));
        page(header, body)
    }

    // The repository's name, to pick another, and what can be done with it.
    pub(crate) fn repository_header(&self, cx: &mut Context<Self>) -> Div {
        let repository = (self.repository.as_ref()).filter(|_| self.page != Page::Repositories);
        let info = repository.and_then(|repository| repository.info.ready()?.as_ref());
        let upstream = info.and_then(|info| info.upstream);
        let github = repository.and_then(Repository::github);
        let loading = match self.page {
            Page::Repositories => self.overview_task.is_some(),
            _ => repository.is_some_and(Repository::is_loading),
        };
        header(cx)
            .child(self.repository_menu(cx))
            .child(div().flex_1())
            .children(upstream.map(|upstream| distance("history-upstream", upstream)))
            .children(github.map(|github| {
                Button::new("history-github")
                    .icon(IconName::Github)
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .with_tooltip(Tooltip::new("Open on GitHub"))
                    .on_click(move |_, _, cx| cx.open_url(github.repository()))
            }))
            .child(
                Button::new("history-refresh")
                    .icon(IconName::Refresh)
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .loading(loading)
                    .with_tooltip(Tooltip::new("Refresh"))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
    }

    fn repository_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        let project = (self.repository.as_ref())
            .filter(|_| self.page != Page::Repositories)
            .map(Repository::project);
        let (icon, label) = match project {
            Some(project) => (
                ProjectIcon::new(project).into_any_element(),
                project_name(project, cx).unwrap_or_default(),
            ),
            None => (
                Icon::new(IconName::Layers)
                    .icon_size(IconSize::Small)
                    .color(Color::Muted)
                    .into_any_element(),
                "All projects".into(),
            ),
        };
        let hover = cx.theme().colors.hover;
        DropdownMenu::new("history-repository")
            .trigger_with(move |open| picker("project-picker", icon, label, px(170.), open, hover))
            .menu(move |_, cx| repository_items(&this, cx))
    }

    fn branch_menu(&self, repository: &Repository, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        let label: SharedString = match &repository.tips {
            GitTips::Branch { name } => name.clone().into(),
            GitTips::All => "All branches".into(),
            GitTips::Head | GitTips::Unknown => {
                let info = repository.info.ready().and_then(Option::as_ref);
                match info.map(|info| (&info.head.branch, &info.head.commit)) {
                    Some((Some(branch), _)) => branch.clone().into(),
                    Some((None, Some(commit))) => commit.clone().into(),
                    _ => "Branch".into(),
                }
            }
        };
        let icon = Icon::new(IconName::GitBranch)
            .icon_size(IconSize::Small)
            .color(Color::Muted)
            .into_any_element();
        let hover = cx.theme().colors.hover;
        DropdownMenu::new("history-branch")
            .trigger_with(move |open| picker("branch-picker", icon, label, px(130.), open, hover))
            .menu(move |_, cx| branch_items(&this, cx))
    }

    fn list(&self, log: &Log, searching: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (id, scroll) = match searching {
            true => ("history-found", &self.found_scroll),
            false => ("history-commits", &self.scroll),
        };
        // One more to say that the rest is coming.
        let count = log.commits.len() + usize::from(log.more);
        let rows = uniform_list(
            id,
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let log = this.repository.as_ref().and_then(|repository| {
                    let shown = repository.found.as_ref().unwrap_or(&repository.log);
                    shown.ready()
                });
                let len = log.map_or(0, |log| log.commits.len());
                let failed = (this.repository.as_ref()).is_some_and(|found| found.more_failed);
                // Before the end is on screen.
                if !searching && !failed && range.end + 20 > len {
                    this.load_more(cx);
                }
                range.map(|ix| this.row(ix, searching, cx)).collect()
            }),
        )
        .track_scroll(scroll)
        .size_full()
        .px(px(8.))
        .pb(px(6.));
        div()
            .relative()
            .size_full()
            .child(rows)
            .child(Scrollbar::vertical(&scroll.0.borrow().base_handle))
    }

    fn row(&self, ix: usize, searching: bool, cx: &Context<Self>) -> AnyElement {
        let found = self.repository.as_ref().and_then(|repository| {
            let shown = repository.found.as_ref().unwrap_or(&repository.log);
            Some((repository, shown.ready()?))
        });
        let Some((repository, log)) = found else {
            return div().h(ROW).into_any_element();
        };
        let Some(commit) = log.commits.get(ix) else {
            return last_row(searching, log.commits.len(), repository.more_failed, cx);
        };
        let theme = cx.theme();
        let hover = theme.colors.hover;
        let hollow = commit.unpushed.then_some(theme.colors.bg);
        let time = relative_time(commit.authored_at.0, Timestamp::now().0);
        let marked = self.menu_for.as_ref().is_some_and(|id| **id == *commit.id);
        let line = div()
            .id(("commit", ix))
            .debug_selector(|| format!("commit-{ix}"))
            .h(ROW)
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .pr(px(8.))
            .when(searching, |line| line.pl(px(6.)))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .when(marked, |line| line.bg(hover))
            .on_click({
                let commit = commit.clone();
                cx.listener(move |this, _, window, cx| this.open_commit(commit.clone(), window, cx))
            })
            // What was found has gaps that no line can cross.
            .when(!searching, |line| {
                line.child(
                    div()
                        .id(("graph", ix))
                        .flex_none()
                        .h_full()
                        .w(log.width)
                        .when(commit.unpushed, |graph| graph.with_tooltip(not_pushed()))
                        .child(graph::draw(&log.rows[ix], hollow, theme)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Text::new(subject(commit))
                                        .size(TextSize::Small)
                                        .truncate(true),
                                ),
                            )
                            .child(muted(time)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .children(chips(&commit.refs, repository.head(), SHOWN_REFS, cx))
                            .child(
                                div().min_w_0().child(
                                    Text::new(commit.author.clone())
                                        .size(TextSize::XSmall)
                                        .color(Color::Muted)
                                        .truncate(true),
                                ),
                            )
                            .child(muted("·"))
                            .child(muted(short(&commit.id).to_owned()))
                            // Without a graph there's no hollow dot to say it.
                            .when(searching && commit.unpushed, |line| {
                                line.child(unpushed_mark(ix))
                            }),
                    ),
            );
        commit_menu(line, commit, cx)
    }
}

pub(crate) fn page(header: Div, body: impl IntoElement) -> AnyElement {
    (div().size_full().flex().flex_col())
        .child(header)
        .child(div().flex_1().min_h_0().child(body))
        .into_any_element()
}

pub(crate) fn header(cx: &App) -> Div {
    div()
        .flex_none()
        .h(HEADER)
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(8.))
        .border_b_1()
        .border_color(cx.theme().colors.border)
}

pub(crate) fn loading() -> impl IntoElement {
    (div().size_full().flex().items_center().justify_center()).child(Spinner::new())
}

pub(crate) fn muted(text: impl Into<SharedString>) -> impl IntoElement {
    (div().flex_none()).child(Text::new(text).size(TextSize::XSmall).color(Color::Muted))
}

pub(crate) fn short(id: &str) -> &str {
    id.get(..7).unwrap_or(id)
}

pub(crate) fn subject(commit: &GitCommit) -> SharedString {
    match commit.subject.as_str() {
        "" => "No message".into(),
        subject => subject.to_owned().into(),
    }
}

pub(crate) fn project_name(project: ProjectRef, cx: &App) -> Option<SharedString> {
    let client = client::Client::for_host(project.host, cx)?;
    let store = client.host_store().read(cx);
    Some(store.project(project.project)?.name.clone().into())
}

fn not_pushed() -> Tooltip {
    Tooltip::new("Not pushed yet")
}

fn unpushed_mark(ix: usize) -> impl IntoElement {
    div()
        .id(("unpushed", ix))
        .flex_none()
        .with_tooltip(not_pushed())
        .child(
            Icon::new(IconName::CloudUpload)
                .icon_size(IconSize::XSmall)
                .color(Color::Muted),
        )
}

// How far a branch is from the one it tracks, if at all.
pub(crate) fn distance(id: impl Into<SharedString>, upstream: GitUpstream) -> AnyElement {
    let GitUpstream { ahead, behind } = upstream;
    let commits = |n: u32| match n {
        1 => "1 commit".to_owned(),
        n => format!("{n} commits"),
    };
    let told = match (ahead, behind) {
        (0, 0) => return div().into_any_element(),
        (ahead, 0) => format!("{} to push", commits(ahead)),
        (0, behind) => format!("{} to pull", commits(behind)),
        (ahead, behind) => format!("{} to push, {} to pull", commits(ahead), commits(behind)),
    };
    let count = |icon, n: u32| {
        (n > 0).then(|| {
            div()
                .flex()
                .items_center()
                .child(
                    Icon::new(icon)
                        .icon_size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .child(muted(n.to_string()))
        })
    };
    div()
        .id(id.into())
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(4.))
        .with_tooltip(Tooltip::new(told))
        .children(count(IconName::ArrowUp, ahead))
        .children(count(IconName::ArrowDown, behind))
        .into_any_element()
}

pub(crate) fn picker(
    id: &'static str,
    icon: AnyElement,
    label: SharedString,
    width: Pixels,
    open: bool,
    hover: gpui::Hsla,
) -> AnyElement {
    div()
        // GPUI only draws a hover right away on an element with an ID.
        .id(id)
        .debug_selector(|| id.into())
        .h(px(26.))
        .max_w(width)
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .when(open, |el| el.bg(hover))
        .child(icon)
        .child(
            div()
                .min_w_0()
                .child(Text::new(label).size(TextSize::Small).truncate(true)),
        )
        .child(
            Icon::new(IconName::ChevronDown)
                .icon_size(IconSize::XSmall)
                .color(Color::Muted),
        )
        .into_any_element()
}

// After the last commit, when there are more.
fn last_row(searching: bool, len: usize, failed: bool, cx: &Context<HistoryView>) -> AnyElement {
    let row = div().h(ROW).w_full().flex().items_center().justify_center();
    match (searching, failed) {
        (true, _) => row.child(muted(format!("Only the latest {len} are listed"))),
        (false, true) => row.child(
            Button::new("history-more")
                .label("Couldn’t load more, try again")
                .size(ButtonSize::Small)
                .variant(ButtonVariant::Ghost)
                .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
        ),
        (false, false) => row.child(Spinner::new()),
    }
    .into_any_element()
}

// The branches and tags at a commit, the current one first. A remote's branch only if the local one
// by its name is elsewhere.
fn ordered<'a>(refs: &'a [GitRef], head: Option<&str>) -> Vec<&'a GitRef> {
    let is_local = |name: &str| {
        (refs.iter()).any(|other| other.kind == GitRefKind::Branch && other.name == name)
    };
    let mut shown: Vec<&GitRef> = (refs.iter())
        .filter(|found| match found.kind {
            GitRefKind::Remote => {
                (found.name.split_once('/')).is_none_or(|(_, name)| !is_local(name))
            }
            GitRefKind::Unknown => false,
            _ => true,
        })
        .collect();
    shown.sort_by_key(|found| match found.kind {
        GitRefKind::Branch if Some(found.name.as_str()) == head => 0,
        GitRefKind::Branch => 1,
        GitRefKind::Tag => 2,
        _ => 3,
    });
    shown
}

pub(crate) fn chips(refs: &[GitRef], head: Option<&str>, max: usize, cx: &App) -> Vec<AnyElement> {
    let refs = ordered(refs, head);
    let chip = |icon: Option<IconName>, text: String, color: Color| {
        div()
            .min_w(px(40.))
            .max_w(px(220.))
            .h(px(16.))
            .flex()
            .items_center()
            .gap(px(3.))
            .px(px(5.))
            .rounded(px(4.))
            .bg(color.hsla(cx).opacity(0.12))
            .children(icon.map(|icon| Icon::new(icon).icon_size(IconSize::XSmall).color(color)))
            .child(
                div().min_w_0().child(
                    Text::new(text)
                        .size(TextSize::XSmall)
                        .color(color)
                        .truncate(true),
                ),
            )
    };
    let hidden = refs.len().saturating_sub(max);
    (refs.iter().take(max))
        .map(|found| match found.kind {
            GitRefKind::Tag => {
                chip(Some(IconName::Tag), found.name.clone(), Color::Warning).into_any_element()
            }
            GitRefKind::Branch if Some(found.name.as_str()) == head => chip(
                Some(IconName::GitBranch),
                found.name.clone(),
                Color::Default,
            )
            .id("current-branch")
            .with_tooltip(Tooltip::new("Current branch"))
            .into_any_element(),
            GitRefKind::Branch => {
                chip(Some(IconName::GitBranch), found.name.clone(), Color::Info).into_any_element()
            }
            _ => chip(None, found.name.clone(), Color::Muted).into_any_element(),
        })
        .chain(
            (hidden > 0).then(|| chip(None, format!("+{hidden}"), Color::Muted).into_any_element()),
        )
        .collect()
}

fn on(
    this: &WeakEntity<HistoryView>,
    f: impl Fn(&mut HistoryView, &mut Window, &mut Context<HistoryView>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let this = this.clone();
    move |window, cx| {
        this.update(cx, |this, cx| f(this, window, cx)).ok();
    }
}

fn repository_items(this: &WeakEntity<HistoryView>, cx: &App) -> Menu {
    let Some(view) = this.upgrade() else {
        return Menu::new();
    };
    let view = view.read(cx);
    let all = view.page == Page::Repositories;
    let clients: Vec<_> = Hosts::global(cx).read(cx).clients().cloned().collect();
    let follow: Action = |this, window, cx| this.pick(None, window, cx);
    let overview: Action = |this, window, cx| this.show(Page::Repositories, window, cx);
    let mut menu = Menu::new()
        .min_width(px(200.))
        .max_height(MENU_HEIGHT)
        .item(
            MenuItem::new("All projects")
                .icon(IconName::Layers)
                .checked(all)
                .on_click(on(this, overview)),
        )
        .item(
            MenuItem::new("Follow the open chat")
                .icon(IconName::ChatRound)
                .checked(!all && view.picked.is_none())
                .on_click(on(this, follow)),
        )
        .separator();
    for client in &clients {
        let store = client.host_store().read(cx);
        if store.projects().is_empty() {
            continue;
        }
        if clients.len() > 1 {
            menu = menu.header(client.host().name.clone());
        }
        for project in store.projects() {
            let picked = client.project_ref(project.id);
            menu = menu.item(
                MenuItem::new(project.name.clone())
                    .icon_element(move |_, _| ProjectIcon::new(picked).into_any_element())
                    .checked(!all && view.picked == Some(picked))
                    .on_click(on(this, move |this, window, cx| {
                        this.pick(Some(picked), window, cx)
                    })),
            );
        }
    }
    menu
}

fn branch_items(this: &WeakEntity<HistoryView>, cx: &App) -> Menu {
    let menu = Menu::new().max_height(MENU_HEIGHT);
    let Some(view) = this.upgrade() else {
        return menu;
    };
    let Some(repository) = &view.read(cx).repository else {
        return menu;
    };
    let item = |label: SharedString, tips: GitTips| {
        MenuItem::new(label)
            .checked(repository.tips == tips)
            .on_click(on(this, move |this, _, cx| {
                this.pick_tips(tips.clone(), cx)
            }))
    };
    let mut menu = menu
        .item(item("Current branch".into(), GitTips::Head))
        .item(item("All branches".into(), GitTips::All));
    let (remote, local): (Vec<_>, Vec<_>) =
        (repository.branches.iter()).partition(|branch| branch.remote);
    for (title, branches) in [("Local", local), ("Remote", remote)] {
        if branches.is_empty() {
            continue;
        }
        menu = menu.separator().header(title);
        for branch in branches.iter().take(MAX_BRANCHES) {
            let name = branch.name.clone();
            menu = menu.item(item(name.clone().into(), GitTips::Branch { name }));
        }
        if branches.len() > MAX_BRANCHES {
            let more = format!("{} older ones", branches.len() - MAX_BRANCHES);
            menu = menu.item(MenuItem::new(more).disabled(true));
        }
    }
    menu
}

pub(crate) fn copy_item(label: &'static str, text: impl Into<String>) -> MenuItem {
    let text = text.into();
    MenuItem::new(label)
        .icon(IconName::Copy)
        .on_click(move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

pub(crate) fn link_item(label: impl Into<SharedString>, url: String) -> MenuItem {
    MenuItem::new(label)
        .icon(IconName::Github)
        .on_click(move |_, cx| cx.open_url(&url))
}

// Keeps the row lit while its menu is open.
pub(crate) fn row_menu(
    id: SharedString,
    row: Stateful<Div>,
    menu: impl Fn(&WeakEntity<HistoryView>, &App) -> Menu + 'static,
    cx: &Context<HistoryView>,
) -> AnyElement {
    let this = cx.entity().downgrade();
    let opened = this.clone();
    ContextMenu::new(SharedString::from(format!("history-menu:{id}")))
        .w_full()
        .child(row)
        .on_open_change(move |open, _, cx| {
            (opened.update(cx, |this, cx| {
                if open {
                    this.menu_for = Some(id.clone());
                } else if this.menu_for.as_ref() == Some(&id) {
                    this.menu_for = None;
                }
                cx.notify();
            }))
            .ok();
        })
        .menu(move |_, cx| menu(&this, cx))
        .into_any_element()
}

fn commit_menu(
    row: Stateful<Div>,
    commit: &Rc<GitCommit>,
    cx: &Context<HistoryView>,
) -> AnyElement {
    let commit = commit.clone();
    let id = SharedString::from(commit.id.clone());
    row_menu(id, row, move |this, cx| commit_items(this, &commit, cx), cx)
}

pub(crate) fn commit_items(
    this: &WeakEntity<HistoryView>,
    commit: &Rc<GitCommit>,
    cx: &App,
) -> Menu {
    let view = this.upgrade();
    let github = (view.as_ref())
        .and_then(|view| view.read(cx).repository.as_ref())
        .and_then(Repository::github);
    let asked = commit.clone();
    Menu::new()
        .item(
            MenuItem::new("Ask in a new chat")
                .icon(IconName::ChatRound)
                .on_click(on(this, move |this, _, cx| this.ask(&asked, cx))),
        )
        .when_some(github, |menu: Menu, github: GitHub| {
            let pull = pull_request(&commit.subject);
            menu.separator()
                .item(
                    link_item("Open on GitHub", github.commit(&commit.id))
                        .disabled(commit.unpushed),
                )
                .when_some(pull, |menu, number| {
                    let label = format!("Open pull request #{number}");
                    menu.item(link_item(label, github.pull_request(number)))
                })
                .item(copy_item("Copy link", github.commit(&commit.id)).disabled(commit.unpushed))
        })
        .separator()
        .item(copy_item("Copy commit ID", commit.id.clone()))
        .item(copy_item("Copy short ID", short(&commit.id)))
        .item(copy_item("Copy subject", commit.subject.clone()))
}

impl HistoryView {
    pub(crate) fn ask(&self, commit: &GitCommit, cx: &mut Context<Self>) {
        let Some(repository) = &self.repository else {
            return;
        };
        let text = format!(
            "Look at commit {} (“{}”) and ",
            short(&commit.id),
            subject(commit)
        );
        cx.emit(HistoryEvent::Ask(Ask {
            project: repository.project(),
            text: text.into(),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_current_branch_comes_first_and_hides_its_remote() {
        let refs: Vec<GitRef> = [
            ("origin/main", GitRefKind::Remote),
            ("origin/other", GitRefKind::Remote),
            ("v1", GitRefKind::Tag),
            ("aside", GitRefKind::Branch),
            ("main", GitRefKind::Branch),
        ]
        .map(|(name, kind)| GitRef {
            name: name.into(),
            kind,
        })
        .into();
        let names = |head| {
            (ordered(&refs, head).into_iter())
                .map(|found| found.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(Some("main")), ["main", "aside", "v1", "origin/other"]);
        assert_eq!(names(None), ["aside", "main", "v1", "origin/other"]);
    }
}
