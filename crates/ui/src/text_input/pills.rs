use std::{ops::Range, sync::Arc};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, Font, IndentAdjustment, InteractiveElement,
    IntoElement, LineFragment, LineLayout, ParentElement, Pixels, Point, SharedString, Styled,
    Window, WrapBoundary, WrappedLine, WrappedLineLayout, div, img, px, size,
};
use theme::ActiveTheme;

use super::{EditKind, TextInput, TextLayout, plain_run};
use crate::{Color, Icon, IconName, Text, TextSize};

const ICON: Pixels = px(16.);
const GAP: Pixels = px(4.);
const LEFT: Pixels = px(5.);
const RIGHT: Pixels = px(7.);
const LABEL: TextSize = TextSize::Medium;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillIcon {
    Image(&'static str),
    Icon(IconName),
}

impl From<&'static str> for PillIcon {
    fn from(path: &'static str) -> Self {
        Self::Image(path)
    }
}

impl From<IconName> for PillIcon {
    fn from(name: IconName) -> Self {
        Self::Icon(name)
    }
}

// A range of spaces in the text, and the width an inline element takes there.
pub(super) type Span = (Range<usize>, Pixels);

#[derive(Clone)]
pub struct Pill {
    pub(crate) range: Range<usize>,
    label: SharedString,
    icon: PillIcon,
}

impl Pill {
    pub fn new(
        range: Range<usize>,
        label: impl Into<SharedString>,
        icon: impl Into<PillIcon>,
    ) -> Self {
        Self {
            range,
            label: label.into(),
            icon: icon.into(),
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    pub fn icon(&self) -> PillIcon {
        self.icon
    }

    pub(super) fn apply_edit(&mut self, edit: &Range<usize>, len: usize) -> bool {
        if edit.end <= self.range.start {
            self.range = self.range.start - edit.len() + len..self.range.end - edit.len() + len;
            true
        } else {
            edit.start >= self.range.end
        }
    }

    pub(super) fn span(&self, font: &Font, limit: Option<Pixels>, window: &Window) -> Span {
        (self.range.clone(), self.width(font, limit, window))
    }

    fn width(&self, font: &Font, limit: Option<Pixels>, window: &Window) -> Pixels {
        let run = plain_run(self.label.len(), font.clone(), gpui::black());
        let label = window
            .text_system()
            .shape_line(self.label.clone(), LABEL.px(), &[run], None);
        (label.width.ceil() + LEFT + ICON + GAP + RIGHT)
            .min(px(220.))
            .min(limit.unwrap_or(px(220.)))
    }
}

impl TextInput {
    pub(super) fn pill_aligned(&self, mut range: Range<usize>) -> Range<usize> {
        for pill in &self.pills {
            if pill.range.start >= range.end {
                break;
            }
            if pill.range.end <= range.start {
                continue;
            }
            if range.is_empty() {
                return pill.range.start..pill.range.start;
            }
            range.start = range.start.min(pill.range.start);
            range.end = range.end.max(pill.range.end);
        }
        range
    }

    // What's before the caret, or the selection that's typed over.
    pub fn text_before(&self) -> &str {
        &self.content[..self.selected_range.start]
    }

    pub fn insert_pill(
        &mut self,
        text: &str,
        label: &str,
        icon: impl Into<PillIcon>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = (self.marked_range.clone()).unwrap_or(self.selected_range.clone());
        self.replace_with_pill(range, text, label, icon, window, cx);
    }

    pub fn replace_with_pill(
        &mut self,
        range: Range<usize>,
        text: &str,
        label: &str,
        icon: impl Into<PillIcon>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled
            || text.is_empty()
            || text.contains(['\n', '\r'])
            || label.contains(['\n', '\r'])
        {
            return;
        }
        let start = range.start;
        self.edit(range, &format!("{text} "), EditKind::Other, window, cx);
        if self.cursor_offset() >= start + text.len() {
            let at = self.pills.partition_point(|p| p.range.start < start);
            self.pills.insert(
                at,
                Pill::new(start..start + text.len(), label.to_owned(), icon),
            );
        }
    }

    pub(super) fn visible_pills(&self) -> &[Pill] {
        if self.masked { &[] } else { &self.pills }
    }
}

pub(crate) fn display_text(text: &str, pills: &[Pill]) -> String {
    let mut display = text.to_owned();
    for pill in pills {
        display.replace_range(pill.range.clone(), &" ".repeat(pill.range.len()));
    }
    display
}

// Keep the original byte offsets for IME and selection. Each element's spaces become one
// blank glyph with the measured width, so hit testing can only land on either side.
pub(super) fn layout(
    lines: &mut [WrappedLine],
    mut inline: &[Span],
    font: Font,
    font_size: Pixels,
    limit: Option<Pixels>,
    window: &Window,
) {
    let mut start = 0;
    for line in lines {
        let end = start + line.len();
        let count = inline.partition_point(|(range, _)| range.start < end);
        if count > 0 {
            let mut fragments = Vec::new();
            let mut spans = Vec::new();
            let mut offset = 0;
            for (range, width) in &inline[..count] {
                let (range, width) = (range.start - start..range.end - start, *width);
                fragments.push(LineFragment::text(&line.text[offset..range.start]));
                fragments.push(LineFragment::element(width, range.len()));
                offset = range.end;
                spans.push((range, width));
            }
            fragments.push(LineFragment::text(&line.text[offset..]));
            let mut breaks = Vec::new();
            if let Some(width) = limit {
                let mut wrapper = window.text_system().line_wrapper(font.clone(), font_size);
                breaks.extend(
                    wrapper
                        .wrap_line(&fragments, width, IndentAdjustment::NoIndent)
                        .map(|b| b.ix),
                );
            }
            let old = &line.unwrapped_layout;
            let mut runs = old.runs.clone();
            let mut shift = px(0.);
            let mut boundaries = Vec::new();
            let mut breaks = breaks.into_iter().peekable();
            for (run_ix, run) in runs.iter_mut().enumerate() {
                let mut glyphs = std::mem::take(&mut run.glyphs).into_vec();
                glyphs.retain_mut(|glyph| {
                    let i = spans.partition_point(|(range, _)| range.end <= glyph.index);
                    let span = spans
                        .get(i)
                        .filter(|(range, _)| range.contains(&glyph.index));
                    if let Some((range, width)) = span {
                        if glyph.index != range.start {
                            return false;
                        }
                        let original = old.x_for_index(range.end) - glyph.position.x;
                        glyph.position.x += shift;
                        shift += *width - original;
                    } else {
                        glyph.position.x += shift;
                    }
                    true
                });
                for (glyph_ix, glyph) in glyphs.iter().enumerate() {
                    if breaks.next_if_eq(&glyph.index).is_some() {
                        boundaries.push(WrapBoundary { run_ix, glyph_ix });
                    }
                }
                run.glyphs = glyphs.into_iter().collect();
            }
            **line = Arc::new(WrappedLineLayout {
                unwrapped_layout: Arc::new(LineLayout {
                    width: old.width + shift,
                    runs,
                    len: old.len,
                    font_size,
                    ascent: old.ascent,
                    descent: old.descent,
                }),
                wrap_boundaries: boundaries.into_iter().collect(),
                wrap_width: limit,
            });
            inline = &inline[count..];
        }
        start = end + 1;
    }
}

pub(crate) fn prepaint(
    pills: &[Pill],
    layout: &TextLayout,
    origin: Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let mut elements = Vec::new();
    for pill in pills {
        let pos = origin + layout.position(pill.range.start);
        if pos.y + layout.line_height <= bounds.top() || pos.y >= bounds.bottom() {
            continue;
        }
        let Some(line) = layout
            .lines
            .iter()
            .rev()
            .find(|line| line.start <= pill.range.start)
        else {
            continue;
        };
        let shaped = &line.line.unwrapped_layout;
        let width = shaped.x_for_index(pill.range.end - line.start)
            - shaped.x_for_index(pill.range.start - line.start);
        let colors = &cx.theme().colors;
        let mut el = div()
            .debug_selector(|| format!("input-pill-{}", pill.range.start))
            .flex()
            .items_center()
            .gap(GAP)
            .pl(LEFT)
            .pr(RIGHT)
            .w(width)
            .h(layout.line_height)
            .rounded(px(5.))
            .overflow_hidden()
            .bg(colors.hover)
            .child(match pill.icon {
                PillIcon::Image(path) => img(path).size(ICON).flex_none().into_any_element(),
                PillIcon::Icon(name) => Icon::new(name)
                    .size(ICON)
                    .color(Color::Muted)
                    .into_any_element(),
            })
            .child(
                div()
                    .min_w_0()
                    .child(Text::new(pill.label.clone()).size(LABEL).truncate(true)),
            )
            .into_any_element();
        el.prepaint_as_root(
            pos,
            size(
                AvailableSpace::Definite(width),
                AvailableSpace::Definite(layout.line_height),
            ),
            window,
            cx,
        );
        elements.push(el);
    }
    elements
}
