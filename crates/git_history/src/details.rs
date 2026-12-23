use std::{collections::HashMap, rc::Rc};

use client::CommitDetails;
use diff::{Diff, DiffView};
use gpui::{
    AnyElement, App, Context, Hsla, InteractiveElement, IntoElement, ListAlignment, ListState,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Task, WeakEntity, Window, div,
    img, list, prelude::FluentBuilder, px,
};
use protocol::{GitCommit, GitCommitFile, GitLines, GitStatus, Timestamp};
use settings::Settings;
use theme::ActiveTheme;
use ui::{
    Avatar, Button, ButtonSize, ButtonVariant, Color, CopyButton, DropdownMenu, Icon, IconName,
    IconSize, Menu, MenuItem, Scrollbar, Spinner, Text, TextSelection, TextSize, Tooltip,
    TooltipExt, relative_time_long,
};
use workspace::{Mention, OpenFile, Workspace};

use crate::{
    commits::{
        chips, commit_items, copy_item, header, link_item, loading, muted, page, row_menu, short,
        subject,
    },
    view::{HistoryEvent, HistoryView, Loaded, Page, message},
};

const FIRST_LINES: usize = 400;

pub(crate) struct Details {
    pub commit: Rc<GitCommit>,
    pub loaded: Loaded<CommitDetails>,
    // The files that are open, by their place in the list.
    pub open: HashMap<usize, OpenDiff>,
    list: ListState,
    selection: TextSelection,
    _load: Task<()>,
}

pub(crate) struct OpenDiff {
    pub diff: Loaded<Diff>,
    all_lines: bool,
    _load: Task<()>,
}

impl HistoryView {
    pub(crate) fn open_commit(
        &mut self,
        commit: Rc<GitCommit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repository) = &self.repository else {
            return;
        };
        let same = |details: &Details| {
            details.commit.id == commit.id && !matches!(details.loaded, Loaded::Failed(_))
        };
        if !self.details.as_ref().is_some_and(same) {
            let client = repository.client.clone();
            let loaded = client.commit_details(repository.root, commit.id.clone(), cx);
            let id = commit.id.clone();
            let load = cx.spawn(async move |this, cx| {
                let loaded = loaded.await;
                this.update(cx, |this, cx| {
                    let details = this.details.as_mut();
                    if let Some(details) = details.filter(|details| details.commit.id == id) {
                        let loaded = loaded.map_err(|error| message(error, &client));
                        details.loaded.set(loaded);
                        let files = (details.loaded.ready()).map_or(0, |found| found.files.len());
                        // The message is the first row.
                        details.list.reset(files + 1);
                    }
                    cx.notify();
                })
                .ok();
            });
            self.details = Some(Details {
                commit,
                loaded: Loaded::Not,
                open: HashMap::new(),
                list: ListState::new(0, ListAlignment::Top, px(600.)),
                selection: TextSelection::default(),
                _load: load,
            });
        }
        self.show(Page::Commit, window, cx);
    }

    pub(crate) fn toggle_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        let (Some(repository), Some(details)) = (&self.repository, &mut self.details) else {
            return;
        };
        let Some(file) = details.loaded.ready().and_then(|found| found.files.get(ix)) else {
            return;
        };
        details.list.remeasure_items(ix + 1..ix + 2);
        cx.notify();
        if details.open.remove(&ix).is_some() {
            return;
        }
        let client = repository.client.clone();
        let id = details.commit.id.clone();
        let read = client.read_commit_file(repository.root, id.clone(), file, cx);
        let file = file.clone();
        let load = cx.spawn(async move |this, cx| {
            let made = match read.await {
                Ok(texts) => diff_of(&file, texts),
                Err(error) => Err(message(error, &client)),
            };
            let (diff, highlighting) = match made {
                Ok(mut diff) => {
                    let highlighting = diff.take_highlighting();
                    (Loaded::Ready(diff), highlighting)
                }
                Err(told) => (Loaded::Failed(told), None),
            };
            let set = this.update(cx, |this, cx| {
                this.with_diff(&id, ix, cx, |open| open.diff = diff)
            });
            let (Ok(()), Some(highlighting)) = (set, highlighting) else {
                return;
            };
            let highlights = (cx.background_executor())
                .spawn(async move { highlighting.run() })
                .await;
            this.update(cx, |this, cx| {
                this.with_diff(&id, ix, cx, |open| {
                    if let Loaded::Ready(diff) = &mut open.diff {
                        diff.set_highlights(highlights);
                    }
                })
            })
            .ok();
        });
        details.open.insert(
            ix,
            OpenDiff {
                diff: Loaded::Not,
                all_lines: false,
                _load: load,
            },
        );
    }

    fn with_diff(
        &mut self,
        commit: &str,
        ix: usize,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut OpenDiff),
    ) {
        let details = self.details.as_mut();
        if let Some(details) = details.filter(|details| details.commit.id == commit)
            && let Some(open) = details.open.get_mut(&ix)
        {
            change(open);
            details.list.remeasure_items(ix + 1..ix + 2);
            cx.notify();
        }
    }

    pub(crate) fn details_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let back = Button::new("history-back")
            .icon(IconName::ArrowLeft)
            .size(ButtonSize::Small)
            .variant(ButtonVariant::Ghost)
            .with_tooltip(Tooltip::new("Back to the commits"))
            .on_click(cx.listener(|this, _, window, cx| this.show(Page::Commits, window, cx)));
        let Some(details) = &self.details else {
            return page(header(cx).child(back), div());
        };
        let commit = details.commit.clone();
        let github = (self.repository.as_ref())
            .and_then(|repository| repository.github())
            .filter(|_| !commit.unpushed);
        let this = cx.entity().downgrade();
        let header = header(cx)
            .child(back)
            .child(
                Text::new(short(&commit.id).to_owned())
                    .size(TextSize::Small)
                    .monospace(true),
            )
            .child(
                CopyButton::new(
                    SharedString::from(format!("history-copy-{}", commit.id)),
                    commit.id.clone(),
                )
                .size(ButtonSize::Small)
                .tooltip("Copy commit ID"),
            )
            .child(div().flex_1())
            .children(github.map(|github| {
                let url = github.commit(&commit.id);
                Button::new("history-commit-github")
                    .icon(IconName::Github)
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .with_tooltip(Tooltip::new("Open on GitHub"))
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }))
            .child(
                DropdownMenu::new("history-commit-menu")
                    .align(ui::Align::End)
                    .trigger_with(|open| {
                        let button = Button::new("history-commit-menu-trigger")
                            .icon(IconName::MenuDots)
                            .size(ButtonSize::Small)
                            .variant(ButtonVariant::Ghost);
                        // It would be over the menu.
                        match open {
                            true => button.into_any_element(),
                            false => button.with_tooltip(Tooltip::new("More")).into_any_element(),
                        }
                    })
                    .menu(move |_, cx| commit_items(&this, &commit, cx)),
            );
        let body = match &details.loaded {
            Loaded::Not => loading().into_any_element(),
            Loaded::Failed(error) => crate::view::note(error.clone()).into_any_element(),
            Loaded::Ready(_) => div()
                .relative()
                .size_full()
                .child(list(details.list.clone(), cx.processor(Self::details_row)).size_full())
                .child(Scrollbar::vertical(&details.list))
                .into_any_element(),
        };
        page(header, body)
    }

    fn details_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(details) = &self.details else {
            return div().into_any_element();
        };
        let Some(found) = details.loaded.ready() else {
            return div().into_any_element();
        };
        match ix.checked_sub(1) {
            None => self.message(details, found, cx),
            Some(ix) => match found.files.get(ix) {
                Some(file) => self.file(ix, file, details, ix + 1 == found.files.len(), cx),
                None => div().into_any_element(),
            },
        }
    }

    fn message(&self, details: &Details, found: &CommitDetails, cx: &Context<Self>) -> AnyElement {
        let commit = &details.commit;
        let body = (found.message.split_once('\n')).map_or("", |(_, body)| body.trim());
        let head = (self.repository.as_ref()).and_then(|repository| repository.head());
        let now = Timestamp::now();
        let time = div()
            .id("history-commit-time")
            .flex_none()
            .with_tooltip(Tooltip::new(thread_view::clock(
                commit.authored_at,
                now,
                cx.settings().time_format,
            )))
            .child(
                Text::new(relative_time_long(commit.authored_at.0, now.0))
                    .size(TextSize::Small)
                    .color(Color::Muted),
            );
        let text = details
            .selection
            .area("history-commit-message", cx, |selection| {
                let colors = &cx.theme().colors;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(TextSize::Large.px())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(selection.text(subject(commit), [], "\n")),
                    )
                    .when(!body.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(TextSize::Small.px())
                                .text_color(colors.muted)
                                .child(selection.text(body.to_owned(), [], "\n")),
                        )
                    })
            });
        let refs = chips(&commit.refs, head, usize::MAX, cx);
        let files = match (found.files.len(), found.more) {
            (0, _) => "No files changed".to_owned(),
            (1, _) => "1 file changed".to_owned(),
            (n, false) => format!("{n} files changed"),
            (n, true) => format!("The first {n} files changed"),
        };
        let lines = found.files.iter().filter_map(|file| file.lines).fold(
            GitLines {
                added: 0,
                removed: 0,
            },
            |sum, lines| GitLines {
                added: sum.added + lines.added,
                removed: sum.removed + lines.removed,
            },
        );
        div()
            .w_full()
            .px(px(14.))
            .pt(px(14.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(Avatar::new(commit.author.clone()).size(px(18.)))
                    .child(
                        div().min_w_0().child(
                            Text::new(commit.author.clone())
                                .size(TextSize::Small)
                                .truncate(true),
                        ),
                    )
                    .child(time)
                    .when(commit.unpushed, |line| {
                        line.child(
                            Text::new("· not pushed yet")
                                .size(TextSize::Small)
                                .color(Color::Muted),
                        )
                    }),
            )
            .when(!refs.is_empty(), |el| {
                el.child(div().flex().flex_wrap().gap(px(5.)).children(refs))
            })
            .child(
                div()
                    .pt(px(10.))
                    .border_t_1()
                    .border_color(cx.theme().colors.border)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Text::new(files).size(TextSize::Small).color(Color::Muted))
                    .child(counts(lines, cx)),
            )
            .into_any_element()
    }

    fn file(
        &self,
        ix: usize,
        file: &GitCommitFile,
        details: &Details,
        last: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let hover = cx.theme().colors.hover;
        let open = details.open.get(&ix);
        let (folder, name) = split(&file.path);
        let id = SharedString::from(format!("{}:{}", details.commit.id, file.path));
        let marked = self.menu_for.as_ref() == Some(&id);
        let color = match file.status {
            GitStatus::New => Color::Success,
            GitStatus::Deleted => Color::Danger,
            _ => Color::Default,
        };
        let renamed = (file.from.as_ref()).map(|from| format!("{from} → {}", file.path));
        let row = div()
            .id(("history-file", ix))
            .debug_selector(|| format!("file-{ix}"))
            .h(px(28.))
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(6.))
            .pr(px(8.))
            .rounded(px(5.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .when(marked, |row| row.bg(hover))
            .when_some(renamed.filter(|_| !marked), |row, renamed| {
                row.with_tooltip(Tooltip::new(renamed))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_file(ix, cx)))
            .child(
                Icon::new(match open {
                    Some(_) => IconName::ChevronDown,
                    None => IconName::ChevronRight,
                })
                .icon_size(IconSize::XSmall)
                .color(Color::Muted),
            )
            .child(
                img(assets::file_icon(name, false))
                    .size(px(16.))
                    .flex_none(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div().flex_none().max_w_full().child(
                            Text::new(name.to_owned())
                                .size(TextSize::Small)
                                .color(color)
                                .strikethrough(file.status == GitStatus::Deleted)
                                .truncate(true),
                        ),
                    )
                    .child(
                        div().min_w_0().child(
                            Text::new(folder.to_owned())
                                .size(TextSize::XSmall)
                                .color(Color::Muted)
                                .truncate(true),
                        ),
                    ),
            )
            .children(file.lines.map(|lines| counts(lines, cx)));
        let row = {
            let file = file.clone();
            let commit = details.commit.clone();
            row_menu(
                id,
                row,
                move |this, cx| file_items(this, &commit, &file, cx),
                cx,
            )
        };
        div()
            .w_full()
            .px(px(8.))
            .when(last, |el| el.pb(px(12.)))
            .child(row)
            .children(open.map(|open| (div().py(px(6.))).child(self.diff(ix, open, cx))))
            .into_any_element()
    }

    fn diff(&self, ix: usize, open: &OpenDiff, cx: &Context<Self>) -> AnyElement {
        let diff = match &open.diff {
            Loaded::Not => return (div().p(px(8.)).child(Spinner::new())).into_any_element(),
            Loaded::Failed(told) => {
                return (div().px(px(26.)).py(px(4.)))
                    .child(muted(told.clone()))
                    .into_any_element();
            }
            Loaded::Ready(diff) => diff,
        };
        let view = DiffView::new(diff, format!("history-diff-{ix}"));
        if open.all_lines {
            return view.render(cx);
        }
        let this = cx.entity().downgrade();
        let id = self
            .details
            .as_ref()
            .map(|details| details.commit.id.clone());
        view.max_lines(FIRST_LINES)
            .on_show_all(move |_, cx| {
                this.update(cx, |this, cx| {
                    let id = id.clone().unwrap_or_default();
                    this.with_diff(&id, ix, cx, |open| open.all_lines = true);
                })
                .ok();
            })
            .render(cx)
    }

    // The file's path in the root. `None` for one above it, which can't be opened.
    pub(crate) fn path_in_root(&self, path: &str) -> Option<String> {
        let info = self.repository.as_ref()?.info.ready()?.as_ref()?;
        Some(path.strip_prefix(&info.prefix)?.to_owned())
    }

    pub(crate) fn open_file(&self, path: String, cx: &mut Context<Self>) {
        let Some(repository) = &self.repository else {
            return;
        };
        let file = OpenFile {
            client: repository.client.clone(),
            root: repository.root,
            path,
            line: None,
        };
        Workspace::global(cx).update(cx, |workspace, cx| workspace.open_file(file, cx));
    }

    fn add_to_chat(&self, path: String, cx: &mut Context<Self>) {
        let Some(repository) = &self.repository else {
            return;
        };
        cx.emit(HistoryEvent::AddToChat(Mention {
            client: repository.client.clone(),
            root: repository.root,
            path,
            directory: false,
            lines: None,
        }));
    }
}

fn file_items(
    this: &WeakEntity<HistoryView>,
    commit: &Rc<GitCommit>,
    file: &GitCommitFile,
    cx: &App,
) -> Menu {
    let Some(view) = this.upgrade() else {
        return Menu::new();
    };
    let view = view.read(cx);
    let deleted = file.status == GitStatus::Deleted;
    let path = view.path_in_root(&file.path).filter(|_| !deleted);
    let github = (view.repository.as_ref()).and_then(|repository| repository.github());
    let action = |f: fn(&HistoryView, String, &mut Context<HistoryView>)| {
        let (this, path) = (this.clone(), path.clone());
        move |_: &mut Window, cx: &mut App| {
            if let Some(path) = path.clone() {
                this.update(cx, |this, cx| f(this, path, cx)).ok();
            }
        }
    };
    Menu::new()
        .item(
            MenuItem::new("Open file")
                .icon(IconName::File)
                .disabled(path.is_none())
                .on_click(action(HistoryView::open_file)),
        )
        .item(
            MenuItem::new("Add to chat")
                .icon(IconName::ChatRound)
                .disabled(path.is_none())
                .on_click(action(HistoryView::add_to_chat)),
        )
        .when_some(github, |menu, github| {
            let url = github.file(&commit.id, &file.path);
            menu.separator()
                .item(link_item("Open on GitHub", url).disabled(deleted || commit.unpushed))
        })
        .separator()
        .item(copy_item("Copy path", file.path.clone()))
}

// Or why there's none to show.
fn diff_of(file: &GitCommitFile, [old, new]: [Option<String>; 2]) -> Result<Diff, SharedString> {
    let diff = match (file.status, old, new) {
        (GitStatus::New, _, Some(new)) => Diff::created(&file.path, &new),
        (GitStatus::Deleted, Some(old), _) => Diff::between(&file.path, &old, ""),
        (_, Some(old), Some(new)) => Diff::between(&file.path, &old, &new),
        _ => return Err("Not a text file, or too large to show".into()),
    };
    match diff.hunks().is_empty() {
        false => Ok(diff),
        true if file.from.is_some() => Err("Only renamed".into()),
        true => Err("No lines changed".into()),
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn counts(lines: GitLines, cx: &App) -> impl IntoElement + use<> {
    let syntax = &cx.theme().syntax;
    let count = |sign: &str, n: u32, color: Hsla| {
        (n > 0).then(|| div().text_color(color).child(format!("{sign}{n}")))
    };
    div()
        .flex_none()
        .flex()
        .gap(px(5.))
        .text_size(TextSize::XSmall.px())
        .children(count("+", lines.added, syntax.inserted))
        .children(count("−", lines.removed, syntax.deleted))
}
