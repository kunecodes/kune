use std::{ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, Div, ElementId, HighlightStyle, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window, div, img,
    prelude::FluentBuilder, px,
};
use markdown::token_style;
use theme::{ActiveTheme, Theme};
use ui::{
    Icon, IconName, IconSize, MONOSPACE, Scrollbar, ScrollbarSize, TextSelection, TextSize,
    keep_press,
};

use crate::{Diff, Hunk, Line, LineKind};

const ROW: Pixels = px(20.);
const GAP_ROW: Pixels = px(26.);
const RADIUS: Pixels = px(9.);
// Geist Mono's advance at the numbers' 11px.
const DIGIT: f32 = 6.6;
const TINT: f32 = 0.1;
const CHANGED: f32 = 0.24;

type OnShowAll = Box<dyn Fn(&mut Window, &mut App)>;
type OnAddLine = Rc<dyn Fn(u32, &mut Window, &mut App)>;

/// Draws a `Diff` as one column, removed lines over added ones. `id` must be unique among its
/// siblings.
pub struct DiffView<'a> {
    diff: &'a Diff,
    id: SharedString,
    header: Option<SharedString>,
    max_lines: Option<usize>,
    on_show_all: Option<OnShowAll>,
    on_add_line: Option<OnAddLine>,
    selection: Option<&'a TextSelection>,
}

impl<'a> DiffView<'a> {
    pub fn new(diff: &'a Diff, id: impl Into<SharedString>) -> Self {
        Self {
            diff,
            id: id.into(),
            header: None,
            max_lines: None,
            on_show_all: None,
            on_add_line: None,
            selection: None,
        }
    }

    /// A bar with the file's path and counts, for a diff that nothing else names.
    pub fn header(mut self, path: impl Into<SharedString>) -> Self {
        self.header = Some(path.into());
        self
    }

    /// Cuts the diff to its first lines, over a "N more lines" bar.
    pub fn max_lines(mut self, max: usize) -> Self {
        self.max_lines = Some(max);
        self
    }

    /// Makes that bar a button; the caller then renders without `max_lines`.
    pub fn on_show_all(mut self, on_show_all: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_show_all = Some(Box::new(on_show_all));
        self
    }

    /// Puts a button by the numbers of the lines the new file has, shown while pointed at.
    pub fn on_add_line(
        mut self,
        on_add_line: impl Fn(u32, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_add_line = Some(Rc::new(on_add_line));
        self
    }

    /// Its text goes into this selection, an area around more than the diff (a thread).
    pub fn selection(mut self, selection: &'a TextSelection) -> Self {
        self.selection = Some(selection);
        self
    }

    pub fn render(self, cx: &App) -> AnyElement {
        let colors = &cx.theme().colors;
        let header = self.header.clone().map(|path| header(path, self.diff, cx));
        let total: usize = (self.diff.hunks.iter()).map(|hunk| hunk.lines.len()).sum();
        let shown = self.max_lines.map_or(total, |max| max.min(total));
        let body = match self.selection {
            Some(selection) => self.body(shown, selection, cx).into_any_element(),
            None => (self.diff.selection)
                .area(self.element_id("selection"), cx, |selection| {
                    self.body(shown, selection, cx)
                })
                .into_any_element(),
        };
        let more = (total > shown).then(|| {
            let id = self.element_id("show-all");
            show_all(id, total - shown, self.on_show_all, cx)
        });
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .rounded(RADIUS)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .overflow_hidden()
            .children(header)
            .child(body)
            .children(more)
            .into_any_element()
    }

    fn element_id(&self, part: &str) -> ElementId {
        ElementId::Name(format!("{}-{part}", self.id).into())
    }

    // The gutter stays put while the code scrolls sideways, so they're two columns of rows of
    // the same heights.
    fn body(&self, shown: usize, selection: &TextSelection, cx: &App) -> Div {
        let theme = cx.theme();
        let numbers = (self.diff.hunks.iter())
            .flat_map(|hunk| &hunk.lines)
            .filter_map(|line| line.number)
            .max()
            .map(|max| px(max.to_string().len().max(2) as f32 * DIGIT));
        let mut gutter = Vec::new();
        let mut code = Vec::new();
        let mut left = shown;
        for (ix, hunk) in self.diff.hunks.iter().enumerate() {
            if left == 0 {
                break;
            }
            if ix > 0 {
                let (mark, label) = gap(hunk, theme);
                gutter.push(mark);
                code.push(label);
            }
            for line in hunk.lines.iter().take(left) {
                let tint = self.tint(line.kind, theme);
                gutter.push(
                    gutter_row(line, numbers, theme)
                        .when_some(tint, |row, tint| row.bg(tint))
                        .map(|row| self.with_add(row, line, theme)),
                );
                code.push(
                    code_row(line, selection, theme).when_some(tint, |row, tint| row.bg(tint)),
                );
            }
            left = left.saturating_sub(hunk.lines.len());
        }
        div()
            .relative()
            .flex()
            .py(px(6.))
            .font_family(MONOSPACE)
            .text_size(TextSize::Small.px())
            .line_height(ROW)
            .whitespace_nowrap()
            .child(div().flex_none().flex().flex_col().children(gutter))
            .child(
                div()
                    .id(self.element_id("code"))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.diff.scroll)
                    .child(
                        div()
                            .flex_none()
                            .min_w_full()
                            .flex()
                            .flex_col()
                            .children(code),
                    ),
            )
            .child(Scrollbar::horizontal(&self.diff.scroll).size(ScrollbarSize::Small))
    }

    fn with_add(&self, row: Div, line: &Line, theme: &Theme) -> Div {
        let number = line.number.filter(|_| line.kind != LineKind::Removed);
        let Some((on_add, number)) = self.on_add_line.clone().zip(number) else {
            return row;
        };
        let id = SharedString::from(format!("{}-add-{number}", self.id));
        let selector = id.clone();
        let button = keep_press(div().id(ElementId::Name(id.clone())))
            .debug_selector(move || selector.to_string())
            .absolute()
            .left(px(4.))
            .top(px(1.))
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .bg(theme.colors.accent)
            .cursor_pointer()
            .invisible()
            .group_hover(id.clone(), |style| style.visible())
            .on_click(move |_, window, cx| on_add(number as u32, window, cx))
            .child(
                Icon::new(IconName::Plus)
                    .icon_size(IconSize::XSmall)
                    .text_color(theme.colors.accent_fg),
            );
        row.relative().group(id).child(button)
    }

    fn tint(&self, kind: LineKind, theme: &Theme) -> Option<Hsla> {
        match self.diff.created {
            true => None,
            false => side_color(kind, theme).map(|color| color.opacity(TINT)),
        }
    }
}

fn side_color(kind: LineKind, theme: &Theme) -> Option<Hsla> {
    match kind {
        LineKind::Context => None,
        LineKind::Added => Some(theme.syntax.inserted),
        LineKind::Removed => Some(theme.syntax.deleted),
    }
}

fn gutter_row(line: &Line, numbers: Option<Pixels>, theme: &Theme) -> Div {
    let side = side_color(line.kind, theme);
    let sign = match line.kind {
        LineKind::Context => "",
        LineKind::Added => "+",
        LineKind::Removed => "−",
    };
    div()
        .h(ROW)
        .flex()
        .pl(px(12.))
        .children(numbers.map(|width| {
            div()
                .w(width)
                .mr(px(10.))
                .flex()
                .justify_end()
                .text_size(TextSize::XSmall.px())
                .text_color(side.unwrap_or(theme.colors.muted).opacity(0.6))
                .children(line.number.map(|number| number.to_string()))
        }))
        .child(
            div()
                .w(px(16.))
                .text_color(side.unwrap_or(theme.colors.muted))
                .child(sign),
        )
}

fn code_row(line: &Line, selection: &TextSelection, theme: &Theme) -> Div {
    let changed = side_color(line.kind, theme).map(|color| color.opacity(CHANGED));
    let highlights = highlights(line, changed, theme);
    div()
        .h(ROW)
        .pr(px(12.))
        .text_color(theme.colors.text)
        .child(selection.text(line.text.clone(), highlights, "\n"))
}

// The lines left out between two hunks: how many, if that's known.
fn gap(hunk: &Hunk, theme: &Theme) -> (Div, Div) {
    let row = || {
        div()
            .h(GAP_ROW)
            .my(px(4.))
            .flex()
            .items_center()
            .bg(theme.colors.hover.opacity(0.5))
            .text_size(TextSize::XSmall.px())
            .text_color(theme.colors.muted)
    };
    let label = hunk.skipped.map(|skipped| match skipped {
        1 => "1 unchanged line".to_owned(),
        _ => format!("{skipped} unchanged lines"),
    });
    (
        row().pl(px(12.)).child("⋯"),
        row().font_family(ui::SANS).children(label),
    )
}

fn header(path: SharedString, diff: &Diff, cx: &App) -> Div {
    let theme = cx.theme();
    let path = path.replace('\\', "/");
    let (folder, name) = match path.rfind('/') {
        Some(slash) => path.split_at(slash + 1),
        None => ("", path.as_str()),
    };
    let count = |sign: &str, n: usize, color: Hsla| {
        (n > 0).then(|| {
            div()
                .flex_none()
                .text_color(color)
                .child(format!("{sign}{n}"))
        })
    };
    div()
        .h(px(34.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme.colors.border)
        .text_size(TextSize::Small.px())
        .whitespace_nowrap()
        .child(
            img(assets::file_icon(name, false))
                .flex_none()
                .size(px(14.)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.colors.muted)
                        .child(folder.to_owned()),
                )
                .child(div().flex_none().child(name.to_owned())),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .gap(px(6.))
                .children(count("+", diff.added(), theme.syntax.inserted))
                .children(count("−", diff.removed(), theme.syntax.deleted)),
        )
}

fn show_all(id: ElementId, hidden: usize, on_click: Option<OnShowAll>, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let noun = if hidden == 1 { "line" } else { "lines" };
    let bar = div()
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(6.))
        // GPUI doesn't clip children to rounded corners, so its hover fill needs its own,
        // inside the box's border.
        .rounded_b(RADIUS - px(1.))
        .border_t_1()
        .border_color(colors.border)
        .text_size(TextSize::Small.px())
        .text_color(colors.muted);
    let Some(on_click) = on_click else {
        return bar
            .child(format!("{hidden} more {noun}"))
            .into_any_element();
    };
    let (hover, text) = (colors.hover, colors.text);
    keep_press(bar.id(id.clone()))
        .debug_selector(move || id.to_string())
        .group("show-all")
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(text))
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            Icon::new(IconName::ChevronDown)
                .icon_size(IconSize::XSmall)
                .text_color(colors.muted)
                .group_hover("show-all", move |style| style.text_color(text)),
        )
        .child(format!("Show {hidden} more {noun}"))
        .into_any_element()
}

// Tokens color the text and changed words its background; the two overlap freely, but
// `TextSelection::text` wants disjoint ranges, so they're cut at each other's edges.
fn highlights(
    line: &Line,
    changed: Option<Hsla>,
    theme: &Theme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let ranges = || (line.tokens.iter().map(|(range, _)| range)).chain(&line.changed);
    let mut edges: Vec<usize> = ranges()
        .flat_map(|range| [range.start, range.end])
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let (mut token, mut word) = (0, 0);
    (edges.windows(2))
        .filter_map(|edge| {
            let range = edge[0]..edge[1];
            while (line.tokens.get(token)).is_some_and(|(token, _)| token.end <= range.start) {
                token += 1;
            }
            while (line.changed.get(word)).is_some_and(|word| word.end <= range.start) {
                word += 1;
            }
            let style = (line.tokens.get(token))
                .filter(|(token, _)| token.start <= range.start)
                .map(|(_, token)| token_style(*token, &theme.syntax));
            let background = (line.changed.get(word))
                .filter(|word| word.start <= range.start)
                .and(changed);
            (style.is_some() || background.is_some()).then(|| {
                let style = HighlightStyle {
                    background_color: background,
                    ..style.unwrap_or_default()
                };
                (range, style)
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_changed_words_are_cut_at_each_others_edges() {
        let theme = Theme::dark();
        let line = Line {
            kind: LineKind::Added,
            number: None,
            text: "let wait = 10;".into(),
            tokens: vec![
                (0..3, markdown::Token::Keyword),
                (11..13, markdown::Token::Number),
            ],
            changed: vec![(2..8), (11..12)],
        };
        let tint = theme.syntax.inserted;
        let found: Vec<_> = (highlights(&line, Some(tint), &theme).into_iter())
            .map(|(range, style)| (range, style.color, style.background_color))
            .collect();
        let (keyword, number) = (Some(theme.syntax.keyword), Some(theme.syntax.number));
        assert_eq!(
            found,
            [
                (0..2, keyword, None),
                (2..3, keyword, Some(tint)),
                (3..8, None, Some(tint)),
                (11..12, number, Some(tint)),
                (12..13, number, None),
            ]
        );
    }
}
