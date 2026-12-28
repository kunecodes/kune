use client::{Client, ConnectionStatus, Hosts, ProjectRef};
use futures::StreamExt;
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use project_icon::ProjectIcon;
use protocol::{FileRoot, GitRepository, Timestamp};
use theme::ActiveTheme;
use ui::{
    Color, Icon, IconName, IconSize, Menu, MenuItem, Scrollbar, Text, TextSize, relative_time,
};

use crate::{
    commits::{copy_item, distance, link_item, muted, page, project_name, row_menu, subject},
    links::GitHub,
    view::{HistoryView, Loaded, message, note},
};

// Each is a few runs of git on its host.
const AT_ONCE: usize = 6;

impl HistoryView {
    pub(crate) fn load_overview(&mut self, cx: &mut Context<Self>) {
        let projects = projects(cx);
        self.overview
            .retain(|known, _| projects.iter().any(|(_, project)| project == known));
        let asked: Vec<_> = (projects.into_iter())
            .filter(|(client, _)| client.is_connected())
            .collect();
        self.overview_task = Some(cx.spawn(async move |this, cx| {
            let app = cx.clone();
            let mut answers = futures::stream::iter(asked)
                .map(|(client, project)| {
                    let app = app.clone();
                    async move {
                        let root = FileRoot {
                            project_id: project.project,
                            thread_id: None,
                        };
                        let answer = app.update(|cx| client.repository(root, cx)).await;
                        (project, answer.map_err(|error| message(error, &client)))
                    }
                })
                .buffer_unordered(AT_ONCE);
            while let Some((project, answer)) = answers.next().await {
                let set = this.update(cx, |this, cx| {
                    let known = this.overview.entry(project).or_insert(Loaded::Not);
                    known.set(answer);
                    cx.notify();
                });
                if set.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                this.overview_task = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(crate) fn repositories_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let header = self.repository_header(cx);
        let mut projects = projects(cx);
        if projects.is_empty() {
            return page(header, note("No projects yet"));
        }
        // The latest commit first; what isn't known, or has none, stays in the sidebar's order.
        let latest = |project: &ProjectRef| {
            let repository = self.overview.get(project)?.ready()?.as_ref()?;
            Some(repository.last_commit.as_ref()?.authored_at)
        };
        projects.sort_by_key(|(_, project)| std::cmp::Reverse(latest(project)));
        let several = Hosts::global(cx).read(cx).clients().count() > 1;
        let rows: Vec<AnyElement> = (projects.iter())
            .map(|(client, project)| self.repository_row(client, *project, several, cx))
            .collect();
        let list = div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("history-repositories")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.overview_scroll)
                    .flex()
                    .flex_col()
                    .px(px(8.))
                    .py(px(6.))
                    .children(rows),
            )
            .child(Scrollbar::vertical(&self.overview_scroll));
        page(header, list)
    }

    fn repository_row(
        &self,
        client: &Client,
        project: ProjectRef,
        several: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let hover = cx.theme().colors.hover;
        let id = SharedString::from(project.to_string());
        let marked = self.menu_for.as_ref() == Some(&id);
        let known = self.overview.get(&project);
        let repository = known.and_then(|known| known.ready()?.as_ref());
        let offline = !matches!(client.status().read(cx), ConnectionStatus::Connected { .. });
        let told: SharedString = match known {
            Some(Loaded::Failed(error)) => error.clone(),
            Some(Loaded::Ready(None)) => "Not a git repository".into(),
            Some(Loaded::Ready(Some(repository))) => match &repository.last_commit {
                Some(commit) => subject(commit),
                None => "No commits yet".into(),
            },
            _ if offline => "Offline".into(),
            _ => "Loading…".into(),
        };
        let has_commit = repository.is_some_and(|found| found.last_commit.is_some());
        let row = div()
            .id(SharedString::from(format!("repository-{id}")))
            .debug_selector(|| format!("repository-{}", project.project))
            .flex_none()
            .w_full()
            .px(px(6.))
            .py(px(9.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .when(marked, |row| row.bg(hover))
            .on_click(cx.listener(move |this, _, window, cx| this.pick(Some(project), window, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(ProjectIcon::new(project))
                            .child(
                                div().min_w_0().child(
                                    Text::new(project_name(project, cx).unwrap_or_default())
                                        .size(TextSize::Medium)
                                        .truncate(true),
                                ),
                            )
                            .when(several, |line| {
                                line.child(muted(client.host().name.clone()))
                            })
                            .children(repository.map(|repository| branch(&id, repository))),
                    )
                    .child(
                        div()
                            // Under the name, past the icon.
                            .pl(px(21.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div().min_w_0().child(
                                    Text::new(told)
                                        .size(TextSize::Small)
                                        .color(Color::Muted)
                                        .truncate(true),
                                ),
                            )
                            .when(has_commit, |line| {
                                let commit = repository.and_then(|r| r.last_commit.as_ref());
                                let at = commit.map_or(0, |commit| commit.authored_at.0);
                                let ago = relative_time(at, Timestamp::now().0);
                                line.child(muted("·")).child(muted(ago))
                            }),
                    ),
            )
            .children((repository.filter(|_| has_commit)).map(|found| activity(&found.weeks, cx)));
        let github = repository.and_then(GitHub::of);
        let branch = repository.and_then(|found| found.head.branch.clone());
        let menu = move |this: &gpui::WeakEntity<Self>, _: &App| {
            let this = this.clone();
            Menu::new()
                .item(
                    MenuItem::new("Show history")
                        .icon(IconName::History)
                        .on_click(move |window, cx| {
                            this.update(cx, |this, cx| this.pick(Some(project), window, cx))
                                .ok();
                        }),
                )
                .when_some(github.clone(), |menu, github| {
                    let url = github.repository().to_owned();
                    (menu.separator())
                        .item(link_item("Open on GitHub", url.clone()))
                        .item(copy_item("Copy link", url))
                })
                .when_some(branch.clone(), |menu, branch| {
                    menu.separator().item(copy_item("Copy branch name", branch))
                })
        };
        row_menu(id, row, menu, cx)
    }
}

// In the sidebar's order, this device's first.
fn projects(cx: &App) -> Vec<(Client, ProjectRef)> {
    (Hosts::global(cx).read(cx).clients())
        .flat_map(|client| {
            let store = client.host_store().read(cx);
            (store.projects().iter())
                .map(|project| (client.clone(), client.project_ref(project.id)))
        })
        .collect()
}

fn branch(id: &SharedString, repository: &GitRepository) -> impl IntoElement + use<> {
    let head = &repository.head;
    let name = head.branch.clone().or(head.commit.clone());
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(3.))
        .child(
            Icon::new(IconName::GitBranch)
                .icon_size(IconSize::XSmall)
                .color(Color::Muted),
        )
        .child(
            div().min_w_0().child(
                Text::new(name.unwrap_or_default())
                    .size(TextSize::XSmall)
                    .color(Color::Muted)
                    .truncate(true),
            ),
        )
        .children(
            (repository.upstream).map(|upstream| distance(format!("upstream-{id}"), upstream)),
        )
}

// A bar for each week, as high as it was busy.
fn activity(weeks: &[u32], cx: &App) -> impl IntoElement + use<> {
    const HEIGHT: f32 = 24.;
    let colors = &cx.theme().colors;
    let most = weeks.iter().copied().max().unwrap_or_default().max(1) as f32;
    let bars: Vec<_> = (weeks.iter())
        .map(|commits| {
            let (height, color) = match commits {
                0 => (2., colors.border),
                // Many more in one week would leave the others too low to see.
                n => (
                    3. + (HEIGHT - 3.) * (*n as f32 / most).sqrt(),
                    colors.success.opacity(0.75),
                ),
            };
            div().w(px(3.)).h(px(height)).rounded(px(1.)).bg(color)
        })
        .collect();
    div()
        .flex_none()
        .h(px(HEIGHT))
        .flex()
        .items_end()
        .gap(px(2.))
        .children(bars)
}
