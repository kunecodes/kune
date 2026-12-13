use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    ops::Range,
    rc::Rc,
};

use gpui::{
    App, Bounds, ClipboardItem, CursorStyle, Div, ElementId, FocusHandle, HighlightStyle, Hitbox,
    HitboxBehavior, Hsla, InteractiveElement, IntoElement, KeyBinding, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, SharedString, Stateful, Styled,
    StyledText, TextLayout, Window, actions, canvas, div, point,
};
use theme::ActiveTheme;

use crate::text_input::word_range;

const CONTEXT: &str = "TextSelection";

actions!(text_selection, [Copy, SelectAll]);

#[cfg(target_os = "macos")]
const KEYS: [&str; 2] = ["cmd-c", "cmd-a"];
#[cfg(not(target_os = "macos"))]
const KEYS: [&str; 2] = ["ctrl-c", "ctrl-a"];

pub(crate) fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new(KEYS[0], Copy, context),
        KeyBinding::new(KEYS[1], SelectAll, context),
    ]);
}

// Offsets index the area's texts laid end to end, each followed by its separator, in the
// order they were added. Texts are re-added every render, so offsets stay put while a
// streaming message only grows.
#[derive(Clone, Default)]
pub struct TextSelection(Rc<RefCell<State>>);

#[derive(Default)]
struct State {
    focus: Option<FocusHandle>,
    color: Hsla,
    segments: Vec<Segment>,
    len: usize,
    range: Range<usize>,
    reversed: bool,
    pending: bool,
    mode: Mode,
}

struct Segment {
    start: usize,
    text: SharedString,
    separator: &'static str,
    layout: TextLayout,
    // `TextLayout` panics when read before prepaint, e.g. a list row measured but not drawn.
    prepainted: Rc<Cell<bool>>,
}

impl Segment {
    fn end(&self) -> usize {
        self.start + self.text.len()
    }
}

#[derive(Clone, Default)]
enum Mode {
    #[default]
    Character,
    Word(Range<usize>),
    Line(Range<usize>),
    All,
}

impl TextSelection {
    pub fn area<E: IntoElement>(
        &self,
        id: impl Into<ElementId>,
        cx: &App,
        content: impl FnOnce(&Self) -> E,
    ) -> Stateful<Div> {
        let focus = {
            let mut state = self.0.borrow_mut();
            state.segments.clear();
            state.len = 0;
            state.color = cx.theme().colors.info.opacity(0.3);
            state.focus.get_or_insert_with(|| cx.focus_handle()).clone()
        };
        let content = content(self);
        let listeners = self.clone();
        div()
            .id(id)
            .relative()
            .track_focus(&focus)
            .key_context(CONTEXT)
            .on_action({
                let this = self.clone();
                move |_: &Copy, _, cx| {
                    if let Some(text) = this.selected_text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
            })
            .on_action({
                let this = self.clone();
                move |_: &SelectAll, window, _| {
                    this.select_all();
                    window.refresh();
                }
            })
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_, hitbox, window, _| listeners.paint_listeners(hitbox, window),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(content)
    }

    // `separator` follows the text when copying across it, e.g. "\n" between paragraphs.
    pub fn text(
        &self,
        text: impl Into<SharedString>,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
        separator: &'static str,
    ) -> SelectableText {
        let text = text.into();
        let mut state = self.0.borrow_mut();
        let start = state.len;
        let end = start + text.len();
        state.len = end + separator.len();
        let selected =
            state.range.start.clamp(start, end) - start..state.range.end.clamp(start, end) - start;
        let highlights = overlay(highlights, selected, text.len(), state.color);
        let styled = StyledText::new(text.clone()).with_highlights(highlights);
        let prepainted = Rc::new(Cell::new(false));
        state.segments.push(Segment {
            start,
            text,
            separator,
            layout: styled.layout().clone(),
            prepainted: prepainted.clone(),
        });
        SelectableText { styled, prepainted }
    }

    pub fn has_selection(&self) -> bool {
        !self.0.borrow().range.is_empty()
    }

    pub fn selected_text(&self) -> Option<String> {
        let state = self.0.borrow();
        let range = state.range.clone();
        if range.is_empty() {
            return None;
        }
        let mut out = String::new();
        for segment in &state.segments {
            let end = segment.end();
            if end < range.start {
                continue;
            }
            if segment.start >= range.end {
                break;
            }
            let lo = range.start.max(segment.start) - segment.start;
            let hi = range.end.min(end) - segment.start;
            out.push_str(segment.text.get(lo..hi).unwrap_or_default());
            if range.end > end && range.end >= end + segment.separator.len() {
                out.push_str(segment.separator);
            }
        }
        Some(out)
    }

    pub fn clear(&self) -> bool {
        let mut state = self.0.borrow_mut();
        let had = !state.range.is_empty();
        state.range = 0..0;
        state.pending = false;
        state.mode = Mode::Character;
        had
    }

    fn select_all(&self) {
        let mut state = self.0.borrow_mut();
        state.range = 0..state.end();
        state.reversed = false;
        state.mode = Mode::All;
    }

    fn paint_listeners(&self, hitbox: Hitbox, window: &mut Window) {
        window.set_cursor_style(CursorStyle::IBeam, &hitbox);
        window.on_mouse_event({
            let this = self.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if event.button != MouseButton::Left {
                    return;
                }
                if !hitbox.is_hovered(window) {
                    if phase.capture() && this.clear() {
                        window.refresh();
                    }
                    return;
                }
                if phase.bubble()
                    && this.begin(event.position, event.click_count, event.modifiers.shift)
                {
                    let focus = this.0.borrow().focus.clone();
                    if let Some(focus) = focus {
                        window.focus(&focus, cx);
                    }
                    window.refresh();
                }
            }
        });
        window.on_mouse_event({
            let this = self.clone();
            move |event: &MouseMoveEvent, phase, window, _| {
                if phase.bubble() && this.drag(event.position, event.pressed_button) {
                    window.refresh();
                }
            }
        });
        window.on_mouse_event({
            let this = self.clone();
            move |_: &MouseUpEvent, phase, _, _| {
                if phase.capture() {
                    this.0.borrow_mut().pending = false;
                }
            }
        });
    }

    fn begin(&self, position: Point<Pixels>, clicks: usize, shift: bool) -> bool {
        let mut state = self.0.borrow_mut();
        let Some(offset) = state.offset_for_position(position) else {
            return false;
        };
        let (range, mode, reversed) = match clicks {
            1 if shift => {
                let tail = state.tail();
                if offset < tail {
                    (offset..tail, Mode::Character, true)
                } else {
                    (tail..offset, Mode::Character, false)
                }
            }
            1 => (offset..offset, Mode::Character, false),
            2 => {
                let range = state.word_range(offset);
                (range.clone(), Mode::Word(range), false)
            }
            3 => {
                let range = state.line_range(offset);
                (range.clone(), Mode::Line(range), false)
            }
            _ => (0..state.end(), Mode::All, false),
        };
        state.range = range;
        state.mode = mode;
        state.reversed = reversed;
        state.pending = true;
        true
    }

    fn drag(&self, position: Point<Pixels>, pressed: Option<MouseButton>) -> bool {
        let mut state = self.0.borrow_mut();
        if !state.pending {
            return false;
        }
        if pressed != Some(MouseButton::Left) {
            state.pending = false;
            return false;
        }
        let Some(head) = state.offset_for_position(position) else {
            return false;
        };
        let before = (state.range.clone(), state.reversed);
        state.set_head(head);
        (state.range.clone(), state.reversed) != before
    }
}

impl State {
    fn end(&self) -> usize {
        self.segments.last().map_or(0, Segment::end)
    }

    fn tail(&self) -> usize {
        if self.reversed {
            self.range.end
        } else {
            self.range.start
        }
    }

    fn set_head(&mut self, head: usize) {
        match self.mode.clone() {
            Mode::Character => {
                let tail = self.tail();
                self.reversed = head < tail;
                self.range = if self.reversed {
                    head..tail
                } else {
                    tail..head
                };
            }
            Mode::Word(original) | Mode::Line(original) => {
                let around = if matches!(self.mode, Mode::Word(_)) {
                    self.word_range(head)
                } else {
                    self.line_range(head)
                };
                if head < original.start {
                    self.range = around.start..original.end;
                    self.reversed = true;
                } else if head >= original.end {
                    self.range = original.start..around.end;
                    self.reversed = false;
                } else {
                    self.range = original;
                    self.reversed = false;
                }
            }
            Mode::All => {}
        }
    }

    fn segment_at(&self, offset: usize) -> Option<&Segment> {
        self.segments.iter().find(|segment| offset <= segment.end())
    }

    fn word_range(&self, offset: usize) -> Range<usize> {
        let Some(segment) = self.segment_at(offset) else {
            return offset..offset;
        };
        let local = offset.saturating_sub(segment.start);
        let range = word_range(&segment.text, local);
        segment.start + range.start..segment.start + range.end
    }

    fn line_range(&self, offset: usize) -> Range<usize> {
        let Some(segment) = self.segment_at(offset) else {
            return offset..offset;
        };
        let text = segment.text.as_ref();
        let local = offset.saturating_sub(segment.start).min(text.len());
        let start = text[..local].rfind('\n').map_or(0, |ix| ix + 1);
        let end = text[local..].find('\n').map_or(text.len(), |ix| local + ix);
        segment.start + start..segment.start + end
    }

    // The nearest text position: inside a text, else on the same row (table cells, list
    // markers), else the start of the next text below, else the end of the last one.
    fn offset_for_position(&self, position: Point<Pixels>) -> Option<usize> {
        let laid_out: Vec<(&Segment, Bounds<Pixels>)> = (self.segments.iter())
            .filter(|segment| segment.prepainted.get())
            .map(|segment| (segment, segment.layout.bounds()))
            .collect();
        if let Some((segment, bounds)) = laid_out.iter().find(|(_, b)| b.contains(&position)) {
            return Some(segment.start + index_in(segment, *bounds, position));
        }
        let distance = |bounds: &Bounds<Pixels>| {
            if position.x < bounds.left() {
                bounds.left() - position.x
            } else {
                (position.x - bounds.right()).max(Pixels::ZERO)
            }
        };
        let row = (laid_out.iter())
            .filter(|(_, b)| position.y >= b.top() && position.y < b.bottom())
            .min_by(|(_, a), (_, b)| {
                distance(a)
                    .partial_cmp(&distance(b))
                    .unwrap_or(Ordering::Equal)
            });
        if let Some((segment, bounds)) = row {
            return Some(segment.start + index_in(segment, *bounds, position));
        }
        if let Some((segment, _)) = laid_out.iter().find(|(_, b)| position.y < b.top()) {
            return Some(segment.start);
        }
        laid_out.last().map(|(segment, _)| segment.end())
    }
}

// Like `TextLayout::index_for_position`, but rounding to the nearest character boundary.
fn index_in(segment: &Segment, bounds: Bounds<Pixels>, position: Point<Pixels>) -> usize {
    let layout = &segment.layout;
    let line_height = layout.line_height();
    let x = position.x - bounds.left();
    let mut top = bounds.top();
    let mut start = 0;
    for line in layout.line_layouts() {
        let height = line.size(line_height).height;
        if position.y >= top + height {
            top += height;
            start += line.len() + 1;
            continue;
        }
        let y = (position.y - top).max(Pixels::ZERO);
        let (Ok(ix) | Err(ix)) = line.closest_index_for_position(point(x, y), line_height);
        return (start + ix).min(segment.text.len());
    }
    segment.text.len()
}

// Splits the (sorted, disjoint) highlights at the selection's edges and gives the selected
// part a background.
fn overlay(
    highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    selected: Range<usize>,
    len: usize,
    color: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if selected.is_empty() {
        return highlights.into_iter().collect();
    }
    let background = HighlightStyle {
        background_color: Some(color),
        ..HighlightStyle::default()
    };
    let mut out = Vec::new();
    let mut push = |range: Range<usize>, style: Option<HighlightStyle>| {
        let pieces = [
            range.start..range.end.min(selected.start),
            range.start.max(selected.start)..range.end.min(selected.end),
            range.start.max(selected.end)..range.end,
        ];
        for (ix, piece) in pieces.into_iter().enumerate() {
            if piece.is_empty() {
                continue;
            }
            let style = if ix == 1 {
                Some(style.unwrap_or_default().highlight(background))
            } else {
                style
            };
            if let Some(style) = style {
                out.push((piece, style));
            }
        }
    };
    let mut pos = 0;
    for (range, style) in highlights {
        let start = range.start.max(pos);
        if start >= range.end {
            continue;
        }
        if start > pos {
            push(pos..start, None);
        }
        push(start..range.end, Some(style));
        pos = range.end;
    }
    if pos < len {
        push(pos..len, None);
    }
    out
}

pub struct SelectableText {
    styled: StyledText,
    prepainted: Rc<Cell<bool>>,
}

impl SelectableText {
    pub fn with_font_family_overrides(
        mut self,
        overrides: impl IntoIterator<Item = (Range<usize>, SharedString)>,
    ) -> Self {
        self.styled = self.styled.with_font_family_overrides(overrides);
        self
    }

    // For wrapping the text in another element, e.g. an `InteractiveText` for links.
    pub fn wrap<E: IntoElement>(self, wrap: impl FnOnce(StyledText) -> E) -> Div {
        let prepainted = self.prepainted;
        div()
            .on_children_prepainted(move |_, _, _| prepainted.set(true))
            .child(wrap(self.styled))
    }
}

impl IntoElement for SelectableText {
    type Element = Div;

    fn into_element(self) -> Div {
        self.wrap(|text| text)
    }
}

#[cfg(test)]
mod tests {
    use gpui::hsla;

    use super::*;

    fn bold() -> HighlightStyle {
        HighlightStyle {
            font_weight: Some(gpui::FontWeight::BOLD),
            ..HighlightStyle::default()
        }
    }

    #[test]
    fn overlay_splits_highlights_at_selection() {
        let color = hsla(0., 0., 0., 0.3);
        let out = overlay([(2..6, bold())], 4..8, 10, color);
        let ranges: Vec<_> = out.iter().map(|(range, _)| range.clone()).collect();
        assert_eq!(ranges, [2..4, 4..6, 6..8]);
        assert_eq!(out[0].1.background_color, None);
        assert_eq!(out[1].1.background_color, Some(color));
        assert_eq!(out[1].1.font_weight, Some(gpui::FontWeight::BOLD));
        assert_eq!(out[2].1.font_weight, None);
    }

    #[test]
    fn overlay_without_selection_keeps_highlights() {
        let out = overlay([(2..6, bold())], 3..3, 10, hsla(0., 0., 0., 0.3));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 2..6);
    }

    #[test]
    fn selected_text_joins_segments_with_separators() {
        let selection = TextSelection::default();
        for (text, separator) in [("hello world", "\n"), ("a", "\t"), ("b", "\n")] {
            selection.text(text, [], separator);
        }
        selection.0.borrow_mut().range = 6..15;
        assert_eq!(selection.selected_text().as_deref(), Some("world\na\tb"));
        selection.0.borrow_mut().range = 0..5;
        assert_eq!(selection.selected_text().as_deref(), Some("hello"));
    }
}
