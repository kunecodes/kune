use std::{collections::HashMap, f32::consts::FRAC_PI_2};

use client::{ChangedFiles, Client, ClientError, FilePlace};
use diff::{Diff, DiffView};
use gpui::{
    AnyElement, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Task, Transformation, div, img,
    prelude::FluentBuilder, px, radians,
};
use protocol::{GitCommitFile, GitStatus, TurnChanges, TurnId};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, Icon, IconName, IconSize, Spinner, Text, TextSize,
    Tooltip, TooltipExt, keep_press,
};

use crate::{
    ThreadView,
    blocks::Fold,
    timeline::{MAX_LINES, NOTE, Timeline, counts},
    tools::Change,
};

const ROW: Pixels = px(28.);
// A turn can change thousands, and all that show are drawn each frame.
const FIRST: usize = 20;
const MORE: usize = 100;

// What finished turns changed, as far as it was opened.
#[derive(Default)]
pub(crate) struct Changes(HashMap<TurnId, Opened>);

struct Opened {
    files: Loaded<ChangedFiles>,
    shown: usize,
    // By the file's place in the list.
    diffs: HashMap<usize, OpenDiff>,
    _load: Task<()>,
}

struct OpenDiff {
    diff: Loaded<Diff>,
    whole: bool,
    _load: Task<()>,
}

enum Loaded<T> {
    Not,
    Failed(SharedString),
    Ready(T),
}

impl<T> From<Result<T, SharedString>> for Loaded<T> {
    fn from(result: Result<T, SharedString>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(told) => Self::Failed(told),
        }
    }
}

impl Changes {
    // The diffs that show, as they're drawn. `shows` says which files are open.
    pub fn text(&self, turn: TurnId, shows: impl Fn(Fold) -> bool) -> Option<String> {
        let opened = self.0.get(&turn).filter(|_| shows(Fold::Changes(turn)))?;
        let texts: Vec<String> = (0..opened.shown)
            .filter(|ix| shows(Fold::File(turn, *ix)))
            .filter_map(|ix| {
                let open = opened.diffs.get(&ix)?;
                match &open.diff {
                    Loaded::Ready(diff) => Some(diff.text((!open.whole).then_some(MAX_LINES))),
                    _ => None,
                }
            })
            .collect();
        (!texts.is_empty()).then(|| texts.join("\n"))
    }
}

impl ThreadView {
    fn toggle_changes(&mut self, turn: TurnId, cx: &mut Context<Self>) {
        let opened = self.changes.0.get(&turn);
        if opened.is_none_or(|opened| matches!(opened.files, Loaded::Failed(_)))
            && let Some(thread_id) = self.thread_id()
        {
            let client = self.client().clone();
            let found = client.turn_changes(thread_id, turn, cx);
            let load = cx.spawn(async move |this, cx| {
                let files = found.await.map_err(|error| told(error, &client));
                this.update(cx, |this, cx| {
                    if let Some(opened) = this.changes.0.get_mut(&turn) {
                        opened.files = files.into();
                        this.changes_resized(turn, cx);
                    }
                })
                .ok();
            });
            let opened = Opened {
                files: Loaded::Not,
                shown: FIRST,
                diffs: HashMap::new(),
                _load: load,
            };
            self.changes.0.insert(turn, opened);
        }
        self.toggle(Fold::Changes(turn), cx);
    }

    fn toggle_changed_file(&mut self, turn: TurnId, ix: usize, cx: &mut Context<Self>) {
        let (Some(opened), Some(thread_id)) = (self.changes.0.get(&turn), self.thread_id()) else {
            return;
        };
        let Loaded::Ready(found) = &opened.files else {
            return;
        };
        let Some(file) = found.files.get(ix).cloned() else {
            return;
        };
        let open = opened.diffs.get(&ix);
        if open.is_none_or(|open| matches!(open.diff, Loaded::Failed(_))) {
            let client = self.client().clone();
            let read = client.read_turn_file(thread_id, turn, &file, cx);
            let load = cx.spawn(async move |this, cx| {
                let made = match read.await {
                    Ok(texts) => file_diff(&file, texts),
                    Err(error) => Err(told(error, &client)),
                };
                let (made, highlighting) = match made {
                    Ok(mut diff) => {
                        let highlighting = diff.take_highlighting();
                        (Ok(diff), highlighting)
                    }
                    Err(told) => (Err(told), None),
                };
                let set = this.update(cx, |this, cx| {
                    this.with_diff(turn, ix, cx, |open| open.diff = made.into())
                });
                let (Ok(()), Some(highlighting)) = (set, highlighting) else {
                    return;
                };
                let highlights = (cx.background_executor())
                    .spawn(async move { highlighting.run() })
                    .await;
                this.update(cx, |this, cx| {
                    this.with_diff(turn, ix, cx, |open| {
                        if let Loaded::Ready(diff) = &mut open.diff {
                            diff.set_highlights(highlights);
                        }
                    })
                })
                .ok();
            });
            let open = OpenDiff {
                diff: Loaded::Not,
                whole: false,
                _load: load,
            };
            if let Some(opened) = self.changes.0.get_mut(&turn) {
                opened.diffs.insert(ix, open);
            }
        }
        self.toggle(Fold::File(turn, ix), cx);
    }

    fn with_diff(
        &mut self,
        turn: TurnId,
        ix: usize,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut OpenDiff),
    ) {
        let opened = self.changes.0.get_mut(&turn);
        if let Some(open) = opened.and_then(|opened| opened.diffs.get_mut(&ix)) {
            change(open);
            self.changes_resized(turn, cx);
        }
    }

    fn show_more_files(&mut self, turn: TurnId, cx: &mut Context<Self>) {
        if let Some(opened) = self.changes.0.get_mut(&turn) {
            opened.shown += MORE;
            self.changes_resized(turn, cx);
        }
    }
}

fn told(error: ClientError, client: &Client) -> SharedString {
    match error {
        ClientError::Command(error) => error.message.into(),
        ClientError::Disconnected | ClientError::Refused(_) => {
            format!("{} can’t be reached", client.host().name).into()
        }
        error => error.to_string().into(),
    }
}

// Of a file's text before and after, or why there's none to show.
pub fn file_diff(
    file: &GitCommitFile,
    [old, new]: [Option<String>; 2],
) -> Result<Diff, SharedString> {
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

// The line under a finished turn's answer, and the files it opens onto.
pub(crate) fn render(
    turn: TurnId,
    changes: TurnChanges,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let idle = colors.muted.opacity(0.85);
    let hovered = colors.text.opacity(0.8);
    let fold = Fold::Changes(turn);
    let id = SharedString::from(format!("changes-{turn}"));
    let label = match changes.files {
        1 => "1 file changed".to_owned(),
        files => format!("{files} files changed"),
    };
    let chevron = Icon::new(IconName::ChevronRight)
        .icon_size(IconSize::XSmall)
        .text_color(idle)
        .group_hover(id.clone(), move |style| style.text_color(hovered))
        .transform(Transformation::rotate(radians(
            FRAC_PI_2 * timeline.openness(fold),
        )));
    let head = keep_press(div().id(ElementId::Name(id.clone())))
        .debug_selector({
            let id = id.clone();
            move || id.to_string()
        })
        .group(id)
        .h(px(24.))
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .text_size(NOTE)
        .text_color(idle)
        .hover(move |style| style.text_color(hovered))
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_changes(turn, cx)))
        .child(label)
        .child(counts(lines(changes.added, changes.removed), cx))
        .child(chevron);
    let body = timeline.body(fold, || {
        let list = div()
            .ml(px(5.))
            .pl(px(8.))
            .border_l_1()
            .border_color(colors.border)
            .child(files(turn, changes, timeline, cx));
        // Not a margin, which the height a reveal measures leaves out.
        div().pt(px(4.)).pb(px(4.)).child(list).into_any_element()
    });
    div()
        .pt(px(4.))
        .child(div().flex().child(head))
        .children(body)
        .into_any_element()
}

fn files(
    turn: TurnId,
    changes: TurnChanges,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let Some(opened) = timeline.changes.0.get(&turn) else {
        return div().into_any_element();
    };
    let found = match &opened.files {
        // As high as they will be, so nothing jumps when they come.
        Loaded::Not => {
            let rows = (changes.files as usize).min(FIRST);
            return div().h(ROW * rows as f32).into_any_element();
        }
        Loaded::Failed(told) => return note(told.clone()),
        Loaded::Ready(found) => found,
    };
    let left = found.files.len().saturating_sub(opened.shown);
    let hover = cx.theme().colors.hover;
    let more = (left > 0).then(|| {
        keep_press(div().id(ElementId::Name(format!("changes-{turn}-more").into())))
            .debug_selector(move || format!("changes-{turn}-more"))
            .h(ROW)
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(5.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| this.show_more_files(turn, cx)))
            .child(
                Text::new(format!("Show {} more", left.min(MORE)))
                    .size(TextSize::Small)
                    .color(Color::Muted),
            )
    });
    let cut = (left == 0 && found.more)
        .then(|| note(format!("Only the first {} are listed", found.files.len())));
    let rows = (found.files.iter().enumerate())
        .take(opened.shown)
        .map(|(ix, file)| {
            let diff = timeline.body(Fold::File(turn, ix), || match opened.diffs.get(&ix) {
                Some(open) => file_body(turn, ix, open, timeline, cx),
                None => div().into_any_element(),
            });
            div()
                .child(file_row(turn, ix, file, &found.prefix, cx))
                .children(diff)
        });
    div()
        .flex()
        .flex_col()
        .children(rows)
        .children(more)
        .children(cut)
        .into_any_element()
}

fn file_row(
    turn: TurnId,
    ix: usize,
    file: &GitCommitFile,
    prefix: &str,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
    let id = SharedString::from(format!("changed-{turn}-{ix}"));
    let hover = cx.theme().colors.hover;
    let color = match file.status {
        GitStatus::New => Color::Success,
        GitStatus::Deleted => Color::Danger,
        _ => Color::Default,
    };
    let renamed = (file.from.as_ref()).map(|from| format!("{from} → {}", file.path));
    // One above the project's folder can't be opened.
    let path = file.path.strip_prefix(prefix).map(str::to_owned);
    let open = path
        .filter(|_| file.status != GitStatus::Deleted)
        .map(|path| {
            let button = Button::new(ElementId::Name(format!("{id}-open").into()))
                .icon(IconName::OpenNewTab)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::XSmall)
                .with_tooltip(Tooltip::new("Open file"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let path = path.clone();
                    this.open_file(FilePlace { path, line: None }, cx);
                }));
            let selector = format!("{id}-open");
            div()
                .debug_selector(move || selector)
                .flex_none()
                .opacity(0.)
                .group_hover(id.clone(), |style| style.opacity(1.))
                .child(keep_press(button))
        });
    keep_press(div().id(ElementId::Name(id.clone())))
        .debug_selector({
            let id = id.clone();
            move || id.to_string()
        })
        .group(id)
        .h(ROW)
        .w_full()
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .when_some(renamed, |row, renamed| {
            row.with_tooltip(Tooltip::new(renamed))
        })
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_changed_file(turn, ix, cx)))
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
        .children(open)
        .children((file.lines).map(|found| counts(lines(found.added, found.removed), cx)))
        .into_any_element()
}

fn file_body(
    turn: TurnId,
    ix: usize,
    open: &OpenDiff,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let diff = match &open.diff {
        Loaded::Not => return div().p(px(8.)).child(Spinner::new()).into_any_element(),
        Loaded::Failed(told) => return note(told.clone()),
        Loaded::Ready(diff) => diff,
    };
    let mut view =
        DiffView::new(diff, format!("changed-diff-{turn}-{ix}")).selection(timeline.selection);
    if !open.whole {
        let this = cx.entity().downgrade();
        view = view.max_lines(MAX_LINES).on_show_all(move |_, cx| {
            this.update(cx, |this, cx| {
                this.with_diff(turn, ix, cx, |open| open.whole = true)
            })
            .ok();
        });
    }
    div()
        .pt(px(4.))
        .pb(px(8.))
        .child(view.render(cx))
        .into_any_element()
}

fn note(text: impl Into<SharedString>) -> AnyElement {
    div()
        .px(px(8.))
        .py(px(5.))
        .child(Text::new(text).size(TextSize::Small).color(Color::Muted))
        .into_any_element()
}

fn lines(added: u32, removed: u32) -> Change {
    Change {
        added: added as usize,
        removed: removed as usize,
    }
}
