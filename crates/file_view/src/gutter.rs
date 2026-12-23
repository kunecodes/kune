use std::{ops::Range, time::Duration};

use client::{Client, ClientError, GitWatch};
use diff::{Change, Diff, DiffView, changes};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, canvas, div, px,
};
use gpui_base::input::{EditorState, GutterDecoration, GutterDecorationCollection, RopeExt};
use protocol::FileRoot;
use theme::{ActiveTheme, Theme};
use ui::{Align, Popover, ScrollMark, Side, TextSelection};

use crate::{endings::to_lf, view::ROW};

// To click on; what's drawn is narrower.
const STRIP: Pixels = px(10.);
// Of what's between two lines, where some were removed.
const BOUNDARY: Pixels = px(12.);
const MAX_WIDTH: Pixels = px(640.);
const MAX_HEIGHT: Pixels = px(320.);
const MAX_LINES: usize = 200;
// While typing.
const COMPARE_DELAY: Duration = Duration::from_millis(100);

struct Compared {
    committed: String,
    text: String,
    changes: Vec<Change>,
}

// A change's old lines over its new ones, in a popover.
struct Peek {
    ix: usize,
    // Closed, it stays while it fades.
    open: bool,
    diff: Diff,
    selection: TextSelection,
    _highlighting: Option<Task<()>>,
}

// Which lines differ from the last commit: marks in the editor's gutter and, drawn over it, what
// makes them clickable.
pub(crate) struct Marks {
    client: Client,
    root: FileRoot,
    path: String,
    editor: Entity<EditorState>,
    gutter: GutterDecorationCollection,
    committed: Option<String>,
    // The editor has none before that.
    has_text: bool,
    compared: Option<Compared>,
    peek: Option<Peek>,
    reading: Option<Task<()>>,
    comparing: Option<Task<()>>,
    _git: Entity<GitWatch>,
    _subscriptions: [Subscription; 3],
}

impl Marks {
    pub fn new(
        client: Client,
        root: FileRoot,
        path: String,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Made at once, as the gutter gets wider with them.
        let gutter = editor.update(cx, |editor, cx| {
            editor.create_gutter_decorations_collection(Vec::new(), cx)
        });
        let git = client.watch_git(root, cx);
        let _subscriptions = [
            cx.observe(&git, |this, _, cx| this.read(cx)),
            cx.observe(&editor, |_, _, cx| cx.notify()),
            cx.observe_global::<Theme>(|this, cx| this.mark(cx)),
        ];
        let mut this = Self {
            client,
            root,
            path,
            editor,
            gutter,
            committed: None,
            has_text: false,
            compared: None,
            peek: None,
            reading: None,
            comparing: None,
            _git: git,
            _subscriptions,
        };
        this.read(cx);
        this
    }

    // What the last commit has.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        let read = (self.client).read_committed(self.root, self.path.clone(), cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let committed = match read.await {
                Ok(text) => text.map(|text| to_lf(&text).into_owned()),
                Err(ClientError::Disconnected | ClientError::Timeout) => return,
                // A host from before it could tell.
                Err(_) => None,
            };
            this.update(cx, |this, cx| {
                if this.committed != committed {
                    this.committed = committed;
                    this.compare(cx);
                }
            })
            .ok();
        }));
    }

    pub fn text_changed(&mut self, cx: &mut Context<Self>) {
        self.has_text = true;
        self.compare(cx);
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        if !self.has_text {
            return;
        }
        let Some(committed) = self.committed.clone() else {
            self.comparing = None;
            return self.set_compared(None, cx);
        };
        let delay =
            (self.compared.is_some()).then(|| cx.background_executor().timer(COMPARE_DELAY));
        self.comparing = Some(cx.spawn(async move |this, cx| {
            if let Some(delay) = delay {
                delay.await;
            }
            let Ok(text) = this.read_with(cx, |this, cx| this.editor.read(cx).text().clone())
            else {
                return;
            };
            let compared = cx.background_spawn(async move {
                let text = to_lf(&text.to_string()).into_owned();
                Compared {
                    changes: changes(&committed, &text),
                    committed,
                    text,
                }
            });
            let compared = compared.await;
            this.update(cx, |this, cx| this.set_compared(Some(compared), cx))
                .ok();
        }));
    }

    fn set_compared(&mut self, compared: Option<Compared>, cx: &mut Context<Self>) {
        if self.changes() != compared.as_ref().map_or(&[][..], |new| &new.changes)
            && let Some(peek) = &mut self.peek
        {
            peek.open = false;
        }
        self.compared = compared;
        self.mark(cx);
    }

    pub fn changes(&self) -> &[Change] {
        (self.compared.as_ref()).map_or(&[], |compared| &compared.changes)
    }

    fn mark(&self, cx: &mut Context<Self>) {
        let gutter = {
            let text = self.editor.read(cx).text();
            let rows = text.lines_len();
            let start = |row: usize| match row < rows {
                true => text.line_start_offset(row),
                false => text.len(),
            };
            (self.changes().iter())
                .map(|change| {
                    let range = start(change.new.start)..start(change.new.end);
                    GutterDecoration::new(range).with_color(color(change, cx))
                })
                .collect()
        };
        self.gutter.set(gutter, cx);
        cx.notify();
    }

    // For the scrollbar of an editor whose text is this high.
    pub fn scroll_marks(&self, height: Pixels, cx: &App) -> Vec<ScrollMark> {
        let at = |row: usize| ROW * row as f32 / height;
        (self.changes().iter())
            .map(|change| ScrollMark {
                range: at(change.new.start)..at(change.new.end),
                color: color(change, cx),
            })
            .collect()
    }

    fn peek(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(compared) = &self.compared else {
            return;
        };
        let Some(change) = compared.changes.get(ix) else {
            return;
        };
        let old = lines(&compared.committed, &change.old);
        let new = lines(&compared.text, &change.new);
        let mut diff = Diff::snippets(&self.path, [(old, new)]);
        let highlighting = diff.take_highlighting().map(|highlighting| {
            let highlights = cx.background_spawn(async move { highlighting.run() });
            cx.spawn(async move |this, cx| {
                let highlights = highlights.await;
                this.update(cx, |this: &mut Self, cx| {
                    if let Some(peek) = &mut this.peek {
                        peek.diff.set_highlights(highlights);
                        cx.notify();
                    }
                })
                .ok();
            })
        });
        self.peek = Some(Peek {
            ix,
            open: true,
            diff,
            selection: TextSelection::default(),
            _highlighting: highlighting,
        });
        cx.notify();
    }

    fn close(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(peek) = &mut self.peek else {
            return;
        };
        // A press in the code's own menu, which is outside of the popover.
        let focus = peek.selection.focus_handle(cx);
        if focus.contains_focused(window, cx) && !focus.is_focused(window) {
            return;
        }
        peek.open = false;
        cx.notify();
    }

    #[cfg(test)]
    pub fn peeked(&self) -> Option<Vec<String>> {
        let peek = self.peek.as_ref().filter(|peek| peek.open)?;
        let lines = peek.diff.hunks().iter().flat_map(|hunk| &hunk.lines);
        Some(lines.map(|line| line.text.to_string()).collect())
    }

    fn peek_content(&self, cx: &App) -> AnyElement {
        let Some(peek) = &self.peek else {
            return div().into_any_element();
        };
        let editor = self.editor.read(cx).input_bounds().size.width;
        div()
            .id("file-change")
            .w((editor - px(48.)).min(MAX_WIDTH).max(px(240.)))
            .max_h(MAX_HEIGHT)
            .overflow_y_scroll()
            .p(px(6.))
            .child(peek.selection.area("file-change-text", cx, |selection| {
                DiffView::new(&peek.diff, "file-change-diff")
                    .max_lines(MAX_LINES)
                    .selection(selection)
                    .render(cx)
            }))
            .into_any_element()
    }

    // Where a change is in the editor, from its top.
    fn place(&self, change: &Change, cx: &App) -> Option<Range<Pixels>> {
        let editor = self.editor.read(cx);
        let height = editor.input_bounds().size.height;
        let y = |row: usize| editor.scroll_offset().y + ROW * row as f32;
        let (top, bottom) = match change.new.is_empty() {
            true => {
                let at = y(change.new.start);
                (at - BOUNDARY / 2., at + BOUNDARY / 2.)
            }
            false => (y(change.new.start), y(change.new.end)),
        };
        (bottom > px(0.) && top < height).then(|| top.max(px(0.))..bottom.min(height))
    }

    fn strip(
        &self,
        ix: usize,
        place: Range<Pixels>,
        color: Hsla,
        cx: &Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let open = (self.peek.as_ref()).is_some_and(|peek| peek.ix == ix && peek.open);
        let shown = (self.peek.as_ref()).is_some_and(|peek| peek.ix == ix);
        let selector = SharedString::from(format!("file-change-{ix}"));
        let strip = div()
            .id(selector.clone())
            .debug_selector(move || selector.to_string())
            .w(STRIP)
            .h(place.end - place.start)
            .cursor_pointer()
            .hover(move |style| style.bg(color.opacity(0.4)));
        let mut popover = Popover::new(("file-change-popover", ix))
            .trigger(strip)
            .side(Side::Right)
            .align(Align::Start)
            .open(open)
            .on_open_change({
                let this = this.clone();
                move |open, window, cx| {
                    this.update(cx, |this, cx| match open {
                        true => this.peek(ix, cx),
                        false => this.close(window, cx),
                    })
                }
            });
        if shown {
            popover = popover.content(move |_, cx| this.read(cx).peek_content(cx));
        }
        div()
            .absolute()
            .left_0()
            .top(place.start)
            // Not on the strip, or the popover wouldn't get its click.
            .block_mouse_except_scroll()
            .child(popover)
            .into_any_element()
    }
}

impl Marks {
    // Lines that are only new have nothing more to show.
    fn strips(&self, cx: &Context<Self>) -> AnyElement {
        let strips: Vec<_> = (self.changes().iter().enumerate())
            .filter(|(_, change)| !change.old.is_empty())
            .filter_map(|(ix, change)| {
                let place = self.place(change, cx)?;
                Some(self.strip(ix, place, color(change, cx), cx))
            })
            .collect();
        div()
            .relative()
            .size_full()
            .children(strips)
            .into_any_element()
    }
}

impl Render for Marks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        // The editor scrolls as it's laid out, so only after that is it known where they go.
        canvas(
            move |bounds, window, cx| {
                let mut strips = this.update(cx, |this, cx| this.strips(cx));
                strips.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                strips
            },
            |_, mut strips, window, cx| strips.paint(window, cx),
        )
        .absolute()
        .top_0()
        .left_0()
        .w(STRIP)
        .h_full()
    }
}

fn color(change: &Change, cx: &App) -> Hsla {
    let theme = cx.theme();
    match (change.old.is_empty(), change.new.is_empty()) {
        (true, _) => theme.syntax.inserted,
        (_, true) => theme.syntax.deleted,
        _ => theme.colors.info,
    }
}

fn lines<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
    let mut starts = (text.split_inclusive('\n')).scan(0, |at, line| {
        let start = *at;
        *at += line.len();
        Some(start)
    });
    let start = starts.nth(range.start).unwrap_or(text.len());
    let end = match range.len() {
        0 => start,
        lines => starts.nth(lines - 1).unwrap_or(text.len()),
    };
    &text[start..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_cut_out_with_their_ends() {
        let text = "a\nb\nc";
        for (range, cut) in [
            (0..1, "a\n"),
            (1..3, "b\nc"),
            (0..0, ""),
            (3..3, ""),
            (1..1, ""),
        ] {
            assert_eq!(lines(text, &range), cut, "{range:?}");
        }
    }
}
