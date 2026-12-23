mod inline;
mod shape;

use std::{
    cell::{Cell, RefCell},
    ops::{Range, RangeInclusive},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClipboardItem, Corners, CursorStyle, Div, ElementId,
    FocusHandle, HighlightStyle, Hitbox, HitboxBehavior, Hsla, InteractiveElement, IntoElement,
    KeyBinding, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, PathBuilder, Pixels, Point, SharedString, Styled, StyledText, TextAlign,
    TextLayout, Window, WrappedLineLayout, actions, canvas, div, fill, point, px,
};
use theme::ActiveTheme;

use crate::{
    ContextMenu, Menu, MenuItem, Tooltip, TooltipExt, kbd::keys_text, text_input::word_range,
};
use inline::Layout;
use shape::{Piece, Rect};

const CONTEXT: &str = "TextSelection";
const RADIUS: f32 = 3.;
const DRAG_THRESHOLD: f32 = 4.;
// Autoscroll while a drag is held past the list's edge: faster the farther, in px/s.
const SCROLL_GAIN: f32 = 12.;
const SCROLL_SPEED: Range<f32> = 24.0..1200.;
const SCROLL_STALL: Duration = Duration::from_millis(50);
// Copied between rows, which are set apart (a thread's messages).
const ROW_BREAK: &str = "\n\n";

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

// For a control over selectable text (a button, a clickable row): a press on it stays its
// own and doesn't start a selection.
pub fn keep_press<E: InteractiveElement>(element: E) -> E {
    element.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

// Offsets index a row's texts laid end to end, each followed by its separator, in the
// order they were added. Texts are re-added every render, so offsets stay put while a
// streaming message only grows. An area without rows has them all in row 0.
#[derive(Clone, Default)]
pub struct TextSelection(Rc<RefCell<State>>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Pos {
    row: usize,
    offset: usize,
}

type RowText = Rc<dyn Fn(usize, &App) -> Option<RowContent>>;

// What a row the list hasn't drawn copies.
pub enum RowContent {
    Text(String),
    // Its texts, added to a selection of their own.
    Texts(TextSelection),
}

type PartTooltips = Vec<(Range<usize>, Tooltip)>;
pub type PaintIcon = Box<dyn FnOnce(Bounds<Pixels>, &mut Window, &mut App)>;

// Drawn over blank characters in a text, at the text's size.
pub struct InlineIcon {
    pub range: Range<usize>,
    pub paint: PaintIcon,
}

#[derive(Default)]
struct State {
    focus: Option<FocusHandle>,
    // In an active window, and in one at the back.
    colors: [Hsla; 2],
    segments: Vec<Segment>,
    // The row texts go into, its length so far, and which render of it this is: a list
    // renders a row more than once in a frame when it measures it before drawing it.
    row: usize,
    len: usize,
    pass: usize,
    range: Range<Pos>,
    reversed: bool,
    // Whether a press placed the selection, which a shift-press extends.
    anchored: bool,
    gesture: Option<Gesture>,
    mode: Mode,
    // The area as last laid out: the text in it is what shows.
    bounds: Option<Bounds<Pixels>>,
    list: Option<ListState>,
    row_text: Option<RowText>,
}

struct Gesture {
    // Where a plain press went down, until the pointer moves past the drag threshold: a
    // shaking hand or a trackpad's click selects nothing.
    press: Option<Point<Pixels>>,
    pointer: Point<Pixels>,
    // The autoscroll's last step.
    scrolled: Option<Instant>,
}

struct Segment {
    row: usize,
    pass: usize,
    start: usize,
    text: SharedString,
    separator: &'static str,
    copies: Vec<(Range<usize>, SharedString)>,
    layout: Layout,
    shown: Rc<Shown>,
}

#[derive(Default)]
struct Shown {
    // `TextLayout` panics when read before prepaint, e.g. a list row measured but not drawn.
    prepainted: Cell<bool>,
    align: Cell<TextAlign>,
    font_size: Cell<Pixels>,
}

impl Segment {
    fn end(&self) -> usize {
        self.start + self.text.len()
    }

    // A part that copies as something else does once it's all in `range`; one that copies as
    // nothing never shows up.
    fn copied(&self, range: Range<usize>) -> String {
        let mut out = String::new();
        let mut at = range.start;
        for (part, copy) in &self.copies {
            let whole = range.start <= part.start && part.end <= range.end;
            let overlaps = part.start < range.end && range.start < part.end;
            if !overlaps || !(whole || copy.is_empty()) {
                continue;
            }
            out.push_str(self.text.get(at..part.start).unwrap_or_default());
            out.push_str(copy);
            at = part.end;
        }
        out.push_str(self.text.get(at..range.end).unwrap_or_default());
        out
    }
}

// What a drag or a shift-press extends by: the unit the gesture's press selected.
#[derive(Clone, Default)]
enum Mode {
    #[default]
    Character,
    Word(Range<Pos>),
    Line(Range<Pos>),
    All,
}

impl TextSelection {
    pub fn area<E: IntoElement>(
        &self,
        id: impl Into<ElementId>,
        cx: &App,
        content: impl FnOnce(&Self) -> E,
    ) -> ContextMenu {
        let focus = self.focus_handle(cx);
        {
            let mut state = self.0.borrow_mut();
            state.segments.clear();
            state.row = 0;
            state.len = 0;
            state.pass += 1;
            let colors = &cx.theme().colors;
            state.colors = [colors.info.opacity(0.3), colors.muted.opacity(0.25)];
        }
        let content = content(self);
        let layout = self.clone();
        let listeners = self.clone();
        let menu = self.clone();
        ContextMenu::new(id)
            .relative()
            .track_focus(&focus)
            .key_context(CONTEXT)
            .on_action({
                let this = self.clone();
                move |_: &Copy, _, cx| this.copy(cx)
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
                    move |bounds, window, _| {
                        layout.0.borrow_mut().bounds = Some(bounds);
                        window.insert_hitbox(bounds, HitboxBehavior::Normal)
                    },
                    move |_, hitbox, window, _| {
                        listeners.paint_listeners(hitbox, window);
                        listeners.follow_pointer(window);
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(content)
            .menu(move |_, _| menu.menu())
    }

    // For an area over a list: texts added after this belong to its row `row`, until the
    // next row. Selections then span rows, and a drag past the list's edge scrolls it.
    pub fn row(&self, row: usize) {
        let mut state = self.0.borrow_mut();
        state.row = row;
        state.len = 0;
        state.pass += 1;
    }

    pub fn set_list(&self, list: ListState) {
        self.0.borrow_mut().list = Some(list);
    }

    // The text of a row the list hasn't drawn, for copying across it; offsets as the row's
    // texts take them, separators included.
    pub fn set_row_text(&self, text: impl Fn(usize, &App) -> Option<RowContent> + 'static) {
        self.0.borrow_mut().row_text = Some(Rc::new(text));
    }

    // After the list's rows moved: where each old row went, `None` if it's gone (which
    // clears a selection in it).
    pub fn remap_rows(&self, map: impl Fn(usize) -> Option<usize>) {
        let mut state = self.0.borrow_mut();
        if !state.anchored {
            return;
        }
        let pos = |pos: Pos| map(pos.row).map(|row| Pos { row, ..pos });
        let range = |range: &Range<Pos>| Some(pos(range.start)?..pos(range.end)?);
        let mode = match &state.mode {
            Mode::Word(word) => range(word).map(Mode::Word),
            Mode::Line(line) => range(line).map(Mode::Line),
            mode => Some(mode.clone()),
        };
        match (range(&state.range), mode) {
            (Some(range), Some(mode)) => {
                state.range = range;
                state.mode = mode;
            }
            _ => {
                drop(state);
                self.clear();
            }
        }
    }

    // `separator` follows the text when copying across it, e.g. "\n" between paragraphs.
    pub fn text(
        &self,
        text: impl Into<SharedString>,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
        separator: &'static str,
    ) -> SelectableText {
        self.text_copying(text, highlights, separator, Vec::new())
    }

    // `copies`, sorted and disjoint: what parts of the text copy as instead.
    pub fn text_copying(
        &self,
        text: impl Into<SharedString>,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
        separator: &'static str,
        copies: Vec<(Range<usize>, SharedString)>,
    ) -> SelectableText {
        let text = text.into();
        let mut state = self.0.borrow_mut();
        let (row, pass, start) = (state.row, state.pass, state.len);
        let end = start + text.len();
        state.len = end + separator.len();
        let selected = state.span(row, start, end).map_or(0..0, |(range, _)| range);
        let highlights = overlay(highlights, selected, text.len());
        let styled = StyledText::new(text.clone()).with_highlights(highlights);
        let shown = Rc::new(Shown::default());
        state.segments.push(Segment {
            row,
            pass,
            start,
            text,
            separator,
            copies,
            layout: Layout::Text(styled.layout().clone()),
            shown: shown.clone(),
        });
        SelectableText {
            styled,
            selection: self.clone(),
            row,
            start,
            shown,
            icons: Vec::new(),
            tooltips: None,
        }
    }

    // Between blocks set apart (paragraphs, a code block, a table): the last text copies
    // with a blank line after it instead of a line break.
    pub fn block_break(&self) {
        let mut state = self.0.borrow_mut();
        let (row, pass) = (state.row, state.pass);
        let Some(last) = (state.segments.last_mut()).filter(|s| s.row == row && s.pass == pass)
        else {
            return;
        };
        if last.separator == "\n" {
            last.separator = "\n\n";
            state.len += 1;
        }
    }

    // To focus it without a press, for its shortcuts.
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        let mut state = self.0.borrow_mut();
        (state.focus.get_or_insert_with(|| cx.focus_handle())).clone()
    }

    pub fn has_selection(&self) -> bool {
        let state = self.0.borrow();
        state.range.start < state.range.end
    }

    // The rows the selection has something of.
    pub fn selected_rows(&self) -> Option<RangeInclusive<usize>> {
        let Range { start, end } = self.0.borrow().range;
        if start >= end {
            return None;
        }
        let last = match end.offset {
            0 => end.row - 1,
            _ => end.row,
        };
        Some(start.row..=last)
    }

    pub fn selected_text(&self, cx: &App) -> Option<String> {
        let row_text = self.0.borrow().row_text.clone();
        self.selected_with(|row| row_text.as_ref().and_then(|text| text(row, cx)))
    }

    fn selected_with(&self, row_text: impl Fn(usize) -> Option<RowContent>) -> Option<String> {
        let range = self.0.borrow().range.clone();
        if range.start >= range.end {
            return None;
        }
        let mut pieces = Vec::new();
        for row in range.start.row..=range.end.row {
            let lo = if row == range.start.row {
                range.start.offset
            } else {
                0
            };
            let hi = if row == range.end.row {
                range.end.offset
            } else {
                usize::MAX
            };
            let shown = self.0.borrow().copy_row(row, lo, hi);
            let piece = match shown {
                Some(piece) => piece,
                None => match row_text(row) {
                    Some(RowContent::Text(text)) => slice(&text, lo, hi).to_owned(),
                    Some(RowContent::Texts(texts)) => {
                        let texts = texts.0.borrow();
                        texts.copy_row(texts.row, lo, hi).unwrap_or_default()
                    }
                    None => continue,
                },
            };
            if !piece.is_empty() {
                pieces.push(piece);
            }
        }
        Some(pieces.join(ROW_BREAK))
    }

    // Everything added to the current row, as it copies.
    pub fn contents(&self) -> String {
        let state = self.0.borrow();
        state.copy_row(state.row, 0, usize::MAX).unwrap_or_default()
    }

    pub fn clear(&self) -> bool {
        let mut state = self.0.borrow_mut();
        let had = state.range.start < state.range.end;
        state.range = Pos::default()..Pos::default();
        state.reversed = false;
        state.anchored = false;
        state.gesture = None;
        state.mode = Mode::Character;
        had
    }

    fn copy(&self, cx: &mut App) {
        if let Some(text) = self.selected_text(cx) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn select_all(&self) {
        let mut state = self.0.borrow_mut();
        let last_row = match &state.list {
            Some(list) => list.item_count().saturating_sub(1),
            None => state.segments.iter().map(|s| s.row).max().unwrap_or(0),
        };
        let end = Pos {
            row: last_row,
            offset: usize::MAX,
        };
        state.range = Pos::default()..end;
        state.reversed = false;
        state.anchored = true;
        state.mode = Mode::All;
    }

    // What the area's right-click menu has, for one with more in it.
    pub fn menu(&self) -> Menu {
        let copy = self.clone();
        let all = self.clone();
        Menu::new()
            .item(
                MenuItem::new("Copy")
                    .keybinding(keys_text("secondary-c"))
                    .disabled(!self.has_selection())
                    .on_click(move |_, cx| copy.copy(cx)),
            )
            .item(
                MenuItem::new("Select All")
                    .keybinding(keys_text("secondary-a"))
                    .on_click(move |window, _| {
                        all.select_all();
                        window.refresh();
                    }),
            )
    }

    fn paint_listeners(&self, hitbox: Hitbox, window: &mut Window) {
        window.on_mouse_event({
            let this = self.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if event.button != MouseButton::Left {
                    return;
                }
                let focus = this.0.borrow().focus.clone();
                if !hitbox.bounds.contains(&event.position) {
                    // A press in our open context menu (focused inside the area) keeps it.
                    let in_menu = focus.as_ref().is_some_and(|focus| {
                        focus.contains_focused(window, cx) && !focus.is_focused(window)
                    });
                    if phase.capture() && !in_menu && this.clear() {
                        window.refresh();
                    }
                    return;
                }
                // Anywhere in the area but on a control (or over something on top of it)
                // starts at the nearest text.
                if phase.bubble()
                    && hitbox.is_hovered(window)
                    && !window.default_prevented()
                    && this.begin(event.position, event.click_count, event.modifiers.shift)
                {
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
                    this.0.borrow_mut().gesture = None;
                }
            }
        });
    }

    fn begin(&self, position: Point<Pixels>, clicks: usize, shift: bool) -> bool {
        let mut state = self.0.borrow_mut();
        let Some(pos) = state.pos_at(position) else {
            return false;
        };
        let mut press = None;
        match clicks {
            // After a double or triple press, a shift-press extends by words or lines.
            _ if shift && state.anchored => {
                let by_unit = matches!(state.mode, Mode::Word(_) | Mode::Line(_));
                if !by_unit || state.range.start >= state.range.end {
                    state.mode = Mode::Character;
                }
                state.set_head(pos);
            }
            0 | 1 => {
                state.range = pos..pos;
                state.mode = Mode::Character;
                state.reversed = false;
                press = Some(position);
            }
            2 => {
                let range = state.word_range(pos);
                state.range = range.clone();
                state.mode = Mode::Word(range);
                state.reversed = false;
            }
            // A triple press's, and any after it in a row, as Chrome's.
            _ => {
                let range = state.line_range(pos);
                state.range = range.clone();
                state.mode = Mode::Line(range);
                state.reversed = false;
            }
        }
        state.anchored = true;
        if press.is_none() {
            state.stop_following();
        }
        state.gesture = Some(Gesture {
            press,
            pointer: position,
            scrolled: None,
        });
        true
    }

    fn drag(&self, position: Point<Pixels>, pressed: Option<MouseButton>) -> bool {
        let mut state = self.0.borrow_mut();
        let Some(gesture) = state.gesture.as_mut() else {
            return false;
        };
        if pressed != Some(MouseButton::Left) {
            state.gesture = None;
            return false;
        }
        gesture.pointer = position;
        if let Some(press) = gesture.press {
            let moved = position - press;
            if f32::from(moved.x).hypot(f32::from(moved.y)) < DRAG_THRESHOLD {
                return false;
            }
            gesture.press = None;
            // The text stays under the pointer while a reply streams in.
            state.stop_following();
        }
        let Some(head) = state.pos_at(position) else {
            return false;
        };
        let before = (state.range.clone(), state.reversed);
        state.set_head(head);
        (state.range.clone(), state.reversed) != before || state.scroll_speed(position) != 0.
    }

    // Each frame of a drag: scroll while the pointer is held past the list's edge, and
    // extend over the text that moved under it.
    fn follow_pointer(&self, window: &mut Window) {
        let mut state = self.0.borrow_mut();
        let Some(gesture) = state.gesture.as_ref().filter(|g| g.press.is_none()) else {
            return;
        };
        let (pointer, last) = (gesture.pointer, gesture.scrolled);
        let speed = state.scroll_speed(pointer);
        let now = Instant::now();
        let scrolled = (speed != 0.).then_some(now);
        if let Some(gesture) = state.gesture.as_mut() {
            gesture.scrolled = scrolled;
        }
        if speed != 0. {
            let elapsed = last.map_or(Duration::ZERO, |last| (now - last).min(SCROLL_STALL));
            if let Some(list) = &state.list {
                list.scroll_by(px(speed * elapsed.as_secs_f32()));
            }
            window.request_animation_frame();
        }
        if let Some(head) = state.pos_at(pointer) {
            state.set_head(head);
        }
    }

    fn paint_highlight(
        &self,
        row: usize,
        start: usize,
        layout: &Layout,
        shown: &Shown,
        window: &mut Window,
    ) {
        if !shown.prepainted.get() {
            return;
        }
        let (span, colors) = {
            let state = self.0.borrow();
            (state.span(row, start, start + layout.len()), state.colors)
        };
        let Some((selected, past_end)) = span else {
            return;
        };
        let rects = selection_rects(layout, shown.align.get(), selected, past_end);
        if rects.is_empty() {
            return;
        }
        let color = colors[usize::from(!window.is_window_active())];
        for piece in shape::pieces(&rects, RADIUS, window.scale_factor()) {
            paint_piece(piece, color, window);
        }
    }
}

impl State {
    fn tail(&self) -> Pos {
        if self.reversed {
            self.range.end
        } else {
            self.range.start
        }
    }

    fn set_head(&mut self, head: Pos) {
        match self.mode.clone() {
            Mode::Character | Mode::All => {
                let tail = self.tail();
                self.mode = Mode::Character;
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
        }
    }

    fn stop_following(&self) {
        if let Some(list) = &self.list {
            list.pause_following_tail();
        }
    }

    // Px/s to scroll the list by with the pointer at `pointer`: none inside it.
    fn scroll_speed(&self, pointer: Point<Pixels>) -> f32 {
        let (Some(_), Some(bounds)) = (&self.list, self.bounds) else {
            return 0.;
        };
        let past = if pointer.y < bounds.top() {
            pointer.y - bounds.top()
        } else if pointer.y > bounds.bottom() {
            pointer.y - bounds.bottom()
        } else {
            return 0.;
        };
        let past = f32::from(past);
        past.signum() * (past.abs() * SCROLL_GAIN).clamp(SCROLL_SPEED.start, SCROLL_SPEED.end)
    }

    // The part of row `row`'s text at `start..end` the selection covers, and whether it goes
    // on past `end`.
    fn span(&self, row: usize, start: usize, end: usize) -> Option<(Range<usize>, bool)> {
        let Range { start: lo, end: hi } = self.range;
        if lo >= hi || lo.row > row || hi.row < row {
            return None;
        }
        let lo = if lo.row == row { lo.offset } else { 0 };
        let hi = if hi.row == row { hi.offset } else { usize::MAX };
        if lo > end || hi < start {
            return None;
        }
        Some((lo.max(start) - start..hi.min(end) - start, hi > end))
    }

    // A row's texts from its latest drawn render, else its latest.
    fn row_segments(&self, row: usize) -> impl Iterator<Item = &Segment> {
        let in_row = || self.segments.iter().filter(move |s| s.row == row);
        let pass = (in_row()
            .filter(|s| s.shown.prepainted.get())
            .map(|s| s.pass)
            .max())
        .or_else(|| in_row().map(|s| s.pass).max());
        in_row().filter(move |s| Some(s.pass) == pass)
    }

    // `lo..hi` of a row's texts, `None` if it has none here; the last text's separator is
    // left off.
    fn copy_row(&self, row: usize, lo: usize, hi: usize) -> Option<String> {
        let segments: Vec<&Segment> = self.row_segments(row).collect();
        if segments.is_empty() {
            return None;
        }
        let mut out = String::new();
        for (ix, segment) in segments.iter().enumerate() {
            let end = segment.end();
            if end < lo {
                continue;
            }
            if segment.start >= hi {
                break;
            }
            let from = lo.max(segment.start) - segment.start;
            let to = hi.min(end) - segment.start;
            out.push_str(&segment.copied(from..to));
            let last = ix + 1 == segments.len();
            if !last && hi > end && hi >= end + segment.separator.len() {
                out.push_str(segment.separator);
            }
        }
        Some(out)
    }

    fn segment_at(&self, pos: Pos) -> Option<&Segment> {
        let mut segments = self.row_segments(pos.row).peekable();
        while let Some(segment) = segments.next() {
            if pos.offset <= segment.end() || segments.peek().is_none() {
                return Some(segment);
            }
        }
        None
    }

    fn word_range(&self, pos: Pos) -> Range<Pos> {
        let Some(segment) = self.segment_at(pos) else {
            return pos..pos;
        };
        let local = pos
            .offset
            .saturating_sub(segment.start)
            .min(segment.text.len());
        let range = segment
            .layout
            .pill_at(local)
            .unwrap_or_else(|| word_range(&segment.text, local));
        segment.pos(range.start)..segment.pos(range.end)
    }

    fn line_range(&self, pos: Pos) -> Range<Pos> {
        let Some(segment) = self.segment_at(pos) else {
            return pos..pos;
        };
        let text = segment.text.as_ref();
        let local = pos.offset.saturating_sub(segment.start).min(text.len());
        let start = text[..local].rfind('\n').map_or(0, |ix| ix + 1);
        let end = text[local..].find('\n').map_or(text.len(), |ix| local + ix);
        segment.pos(start)..segment.pos(end)
    }

    // The text position nearest `position`, as zgx finds it: the shown text closest by
    // rows, then across; on it where it shows, else at its start above it or its end
    // below it. Text the area clips is entered at its visible edge.
    fn pos_at(&self, position: Point<Pixels>) -> Option<Pos> {
        let area = self.bounds?;
        let distance = |at: Pixels, start: Pixels, end: Pixels| {
            if at < start {
                f32::from(start - at)
            } else if at >= end {
                f32::from(at - end) + 0.01
            } else {
                0.
            }
        };
        let mut best: Option<(&Segment, Bounds<Pixels>, (f32, f32))> = None;
        for segment in self.segments.iter().filter(|s| s.shown.prepainted.get()) {
            let visible = segment.layout.bounds().intersect(&area);
            if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
                continue;
            }
            let key = (
                distance(position.y, visible.top(), visible.bottom()),
                distance(position.x, visible.left(), visible.right()),
            );
            // Ties go to what's later, over the rest.
            if best.is_none_or(|(_, _, best)| key <= best) {
                best = Some((segment, visible, key));
            }
        }
        let (segment, visible, _) = best?;
        let bounds = segment.layout.bounds();
        let len = segment.text.len();
        let local = if position.y < visible.top() && bounds.top() >= visible.top() - px(0.5) {
            0
        } else if position.y >= visible.bottom() && bounds.bottom() <= visible.bottom() + px(0.5) {
            len
        } else {
            let x = position.x.max(visible.left()).min(visible.right());
            let bottom = (visible.bottom() - px(0.01)).max(visible.top());
            let y = position.y.max(visible.top()).min(bottom);
            index_at(&segment.layout, segment.shown.align.get(), point(x, y)).min(len)
        };
        Some(segment.pos(local))
    }
}

impl Segment {
    fn pos(&self, local: usize) -> Pos {
        Pos {
            row: self.row,
            offset: self.start + local,
        }
    }
}

// `text[lo..hi]`, the ends moved back to character boundaries.
fn slice(text: &str, lo: usize, hi: usize) -> &str {
    let floor = |ix: usize| {
        let mut ix = ix.min(text.len());
        while !text.is_char_boundary(ix) {
            ix -= 1;
        }
        ix
    };
    let (lo, hi) = (floor(lo), floor(hi));
    if lo < hi { &text[lo..hi] } else { "" }
}

// A visual row of a laid-out text: a logical line's wrapped piece.
struct Row {
    line: Arc<WrappedLineLayout>,
    // The line's offset in the text.
    base: usize,
    // The row's range in its line.
    start: usize,
    end: usize,
    top: Pixels,
    // Where x 0 of the line's unwrapped layout lands: rows start at their first glyph and
    // move by the text's alignment, as GPUI paints them.
    origin: Pixels,
    last_in_line: bool,
}

impl Row {
    fn x(&self, index: usize) -> Pixels {
        self.origin + self.line.unwrapped_layout.x_for_index(index)
    }
}

fn rows(layout: &Layout, align: TextAlign) -> Vec<Row> {
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let mut rows = Vec::new();
    let mut top = bounds.top();
    let mut base = 0;
    for line in layout.lines() {
        let unwrapped = &line.unwrapped_layout;
        let at = |ix: usize| {
            let boundary = line.wrap_boundaries[ix];
            let glyph = &unwrapped.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
            (glyph.index, glyph.position.x)
        };
        let count = line.wrap_boundaries.len() + 1;
        for row in 0..count {
            let (start, start_x) = if row == 0 { (0, px(0.)) } else { at(row - 1) };
            let last_in_line = row + 1 == count;
            let (end, end_x) = if last_in_line {
                (unwrapped.len, unwrapped.width)
            } else {
                at(row)
            };
            let width = end_x - start_x;
            let shift = match align {
                TextAlign::Left => px(0.),
                TextAlign::Center => (bounds.size.width - width) / 2.,
                TextAlign::Right => bounds.size.width - width,
            };
            rows.push(Row {
                line: line.clone(),
                base,
                start,
                end,
                top: top + line_height * row as f32,
                origin: bounds.left() + shift - start_x,
                last_in_line,
            });
        }
        top += line.size(line_height).height;
        base += line.len() + 1;
    }
    rows
}

// Like `TextLayout::index_for_position`, but rounding to the nearest character boundary and
// following the text's alignment.
fn index_at(layout: &Layout, align: TextAlign, position: Point<Pixels>) -> usize {
    let line_height = layout.line_height();
    let rows = rows(layout, align);
    let row = (rows.iter())
        .find(|row| position.y < row.top + line_height)
        .or(rows.last());
    let Some(row) = row else {
        return 0;
    };
    let x = position.x - row.origin;
    let index = row.line.unwrapped_layout.closest_index_for_x(x);
    row.base + index.clamp(row.start, row.end)
}

// One rect per row the range covers, each the full line height, in window coordinates. An
// empty line whose break is selected shows a sliver, as in an editor.
fn selection_rects(
    layout: &Layout,
    align: TextAlign,
    range: Range<usize>,
    past_end: bool,
) -> Vec<Rect> {
    let line_height = layout.line_height();
    let height = f32::from(line_height);
    let rows = rows(layout, align);
    let last_line = rows.last().map(|row| row.base);
    let mut rects = Vec::new();
    for row in &rows {
        let (row_start, row_end) = (row.base + row.start, row.base + row.end);
        let lo = range.start.max(row_start);
        let hi = range.end.min(row_end);
        let top = f32::from(row.top);
        if lo < hi {
            let left = f32::from(row.x(lo - row.base));
            let right = f32::from(row.x(hi - row.base));
            rects.push(Rect::new(left, top, right - left, height));
            continue;
        }
        let break_selected = row_end < range.end || (past_end && Some(row.base) == last_line);
        if row.last_in_line && row.line.len() == 0 && range.start <= row_end && break_selected {
            let left = f32::from(row.x(0));
            rects.push(Rect::new(left, top, height * 0.25, height));
        }
    }
    rects
}

fn paint_icons(
    icons: Vec<InlineIcon>,
    layout: &Layout,
    shown: &Shown,
    window: &mut Window,
    cx: &mut App,
) {
    if icons.is_empty() || !shown.prepainted.get() {
        return;
    }
    let rows = rows(layout, shown.align.get());
    let line_height = layout.line_height();
    for InlineIcon { range, paint } in icons {
        let row = (rows.iter())
            .find(|row| (row.base + row.start..row.base + row.end).contains(&range.start));
        let Some(row) = row else {
            continue;
        };
        let left = row.x(range.start - row.base);
        let room = row.x(range.end.min(row.base + row.end) - row.base) - left;
        let size = shown.font_size.get().min(room);
        let origin = point(left, row.top + (line_height - size) / 2.);
        paint(Bounds::new(origin, gpui::size(size, size)), window, cx);
    }
}

// One per row a part is on, each with its tooltip; presses go through to the text.
fn hover_areas(
    tooltips: PartTooltips,
    layout: &Layout,
    align: TextAlign,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let mut areas = Vec::new();
    for (range, tooltip) in tooltips {
        for rect in selection_rects(layout, align, range, false) {
            let mut area = div()
                .id(areas.len())
                .w(px(rect.width))
                .h(px(rect.height))
                .with_tooltip(tooltip.clone())
                .into_any_element();
            let origin = point(px(rect.x), px(rect.y));
            area.prepaint_as_root(origin, AvailableSpace::min_size(), window, cx);
            areas.push(area);
        }
    }
    areas
}

fn paint_piece(piece: Piece, color: Hsla, window: &mut Window) {
    let bounds = |r: Rect| {
        Bounds::new(
            point(px(r.x), px(r.y)),
            gpui::size(px(r.width), px(r.height)),
        )
    };
    match piece {
        Piece::Run { rect, radii } => {
            let [top_left, top_right, bottom_right, bottom_left] = radii.map(px);
            window.paint_quad(fill(bounds(rect), color).corner_radii(Corners {
                top_left,
                top_right,
                bottom_right,
                bottom_left,
            }));
        }
        Piece::Fillet { rect, centre, .. } => {
            // The square but for the quarter circle around `centre`, one of its corners.
            let (cx, cy) = centre;
            let far_x = if cx == rect.x {
                rect.x + rect.width
            } else {
                rect.x
            };
            let far_y = if cy == rect.y {
                rect.y + rect.height
            } else {
                rect.y
            };
            let p = |x: f32, y: f32| point(px(x), px(y));
            let (along_x, along_y) = ((far_x, cy), (cx, far_y));
            const K: f32 = 0.552_284_8;
            let mut path = PathBuilder::fill();
            path.move_to(p(along_x.0, along_x.1));
            path.line_to(p(far_x, far_y));
            path.line_to(p(along_y.0, along_y.1));
            path.cubic_bezier_to(
                p(along_x.0, along_x.1),
                p(along_y.0 + K * (along_x.0 - cx), along_y.1),
                p(along_x.0, along_x.1 + K * (along_y.1 - cy)),
            );
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    }
}

// The selected part drops its own background (inline code's), which would paint over the
// selection's.
fn overlay(
    highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    selected: Range<usize>,
    len: usize,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if selected.is_empty() {
        return highlights.into_iter().collect();
    }
    let mut out = Vec::new();
    for (range, style) in highlights {
        let range = range.start.min(len)..range.end.min(len);
        let pieces = [
            range.start..range.end.min(selected.start),
            range.start.max(selected.start)..range.end.min(selected.end),
            range.start.max(selected.end)..range.end,
        ];
        for (ix, piece) in pieces.into_iter().enumerate() {
            if piece.is_empty() {
                continue;
            }
            let style = match ix {
                1 => HighlightStyle {
                    background_color: None,
                    ..style
                },
                _ => style,
            };
            out.push((piece, style));
        }
    }
    out
}

pub struct SelectableText {
    styled: StyledText,
    selection: TextSelection,
    row: usize,
    start: usize,
    shown: Rc<Shown>,
    icons: Vec<InlineIcon>,
    tooltips: Option<(ElementId, PartTooltips)>,
}

impl SelectableText {
    // For parts of the text. `InteractiveText` has one tooltip for all of it, which stays as
    // the pointer moves from one part to the next.
    pub fn with_tooltips(
        mut self,
        id: impl Into<ElementId>,
        tooltips: Vec<(Range<usize>, Tooltip)>,
    ) -> Self {
        self.tooltips = Some((id.into(), tooltips));
        self
    }

    pub fn with_icons(mut self, icons: Vec<InlineIcon>) -> Self {
        self.icons = icons;
        self
    }

    pub fn with_font_family_overrides(
        mut self,
        overrides: impl IntoIterator<Item = (Range<usize>, SharedString)>,
    ) -> Self {
        self.styled = self.styled.with_font_family_overrides(overrides);
        self
    }

    // For wrapping the text in another element, e.g. an `InteractiveText` for links.
    pub fn wrap<E: IntoElement>(self, wrap: impl FnOnce(StyledText) -> E) -> Div {
        let Self {
            styled,
            selection,
            row,
            start,
            shown,
            icons,
            tooltips,
        } = self;
        let layout = Layout::Text(styled.layout().clone());
        let hovers = tooltips.map(|(id, tooltips)| {
            let (layout, shown) = (layout.clone(), shown.clone());
            let paint_id = id.clone();
            canvas(
                // After the text, so it's laid out.
                move |_, window, cx| {
                    let align = shown.align.get();
                    window.with_id(id, |window| {
                        hover_areas(tooltips, &layout, align, window, cx)
                    })
                },
                move |_, areas, window, cx| {
                    window.with_id(paint_id, |window| {
                        for mut area in areas {
                            area.paint(window, cx);
                        }
                    })
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        });
        let prepainted = shown.clone();
        let aligned = shown.clone();
        div()
            .relative()
            .on_children_prepainted(move |_, _, _| prepainted.prepainted.set(true))
            .child(
                canvas(
                    move |bounds, window, _| {
                        let style = window.text_style();
                        aligned.align.set(style.text_align);
                        let font_size = style.font_size.to_pixels(window.rem_size());
                        aligned.font_size.set(font_size);
                        window.insert_hitbox(bounds, HitboxBehavior::Normal)
                    },
                    move |_, hitbox, window, cx| {
                        window.set_cursor_style(CursorStyle::IBeam, &hitbox);
                        selection.paint_highlight(row, start, &layout, &shown, window);
                        paint_icons(icons, &layout, &shown, window, cx);
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(wrap(styled))
            .children(hovers)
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
    use gpui::{Context, Render, TestAppContext, hsla};

    use super::*;

    fn code() -> HighlightStyle {
        HighlightStyle {
            font_weight: Some(gpui::FontWeight::BOLD),
            background_color: Some(hsla(0., 0., 0.5, 1.)),
            ..HighlightStyle::default()
        }
    }

    fn at(row: usize, offset: usize) -> Pos {
        Pos { row, offset }
    }

    fn select(selection: &TextSelection, range: Range<Pos>) {
        let mut state = selection.0.borrow_mut();
        state.range = range;
        state.anchored = true;
    }

    #[test]
    fn overlay_drops_backgrounds_in_the_selection() {
        let out = overlay([(2..6, code())], 4..8, 10);
        let ranges: Vec<_> = out.iter().map(|(range, _)| range.clone()).collect();
        assert_eq!(ranges, [2..4, 4..6]);
        assert!(out[0].1.background_color.is_some());
        assert_eq!(out[1].1.background_color, None);
        assert_eq!(out[1].1.font_weight, Some(gpui::FontWeight::BOLD));
    }

    #[test]
    fn overlay_without_selection_keeps_highlights() {
        let out = overlay([(2..6, code())], 3..3, 10);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 2..6);
    }

    #[test]
    fn selected_text_joins_segments_with_separators() {
        let selection = TextSelection::default();
        for (text, separator) in [("hello world", "\n"), ("a", "\t"), ("b", "\n")] {
            selection.text(text, [], separator);
        }
        select(&selection, at(0, 6)..at(0, 15));
        let text = selection.selected_with(|_| None);
        assert_eq!(text.as_deref(), Some("world\na\tb"));
        select(&selection, at(0, 0)..at(0, 5));
        let text = selection.selected_with(|_| None);
        assert_eq!(text.as_deref(), Some("hello"));
    }

    #[test]
    fn selected_rows_leave_out_one_its_only_at_the_start_of() {
        let selection = TextSelection::default();
        assert_eq!(selection.selected_rows(), None);
        for (range, rows) in [
            (at(1, 2)..at(1, 4), 1..=1),
            (at(1, 2)..at(3, 4), 1..=3),
            (at(1, 2)..at(3, 0), 1..=2),
        ] {
            select(&selection, range);
            assert_eq!(selection.selected_rows(), Some(rows));
        }
    }

    #[test]
    fn block_breaks_copy_as_blank_lines() {
        let selection = TextSelection::default();
        selection.text("one", [], "\n");
        selection.block_break();
        selection.text("two", [], "\n");
        assert_eq!(selection.contents(), "one\n\ntwo");
    }

    #[test]
    fn copying_across_rows_fills_in_rows_not_drawn() {
        let selection = TextSelection::default();
        selection.row(0);
        selection.text("first row", [], "\n");
        selection.row(3);
        selection.text("last row", [], "\n");
        select(&selection, at(0, 6)..at(3, 4));
        let text = selection
            .selected_with(|row| (row == 1).then(|| RowContent::Text(format!("row {row}"))));
        assert_eq!(text.as_deref(), Some("row\n\nrow 1\n\nlast"));
    }

    fn linked(selection: &TextSelection) {
        let copies = vec![(3..4, "".into()), (4..12, "https://a.dev".into())];
        selection.text_copying("in _The page here", [], "\n", copies);
    }

    #[test]
    fn parts_copy_as_something_else_when_whole() {
        let selection = TextSelection::default();
        linked(&selection);
        let copy = |range: Range<usize>| {
            select(&selection, at(0, range.start)..at(0, range.end));
            selection.selected_with(|_| None).unwrap()
        };
        assert_eq!(copy(0..17), "in https://a.dev here");
        assert_eq!(copy(4..12), "https://a.dev");
        assert_eq!(copy(3..7), "The");
        assert_eq!(copy(8..17), "page here");
        assert_eq!(copy(0..3), "in ");
    }

    #[test]
    fn rows_not_drawn_copy_their_parts_too() {
        let selection = TextSelection::default();
        select(&selection, at(0, 0)..at(1, 7));
        let text = selection.selected_with(|_| {
            let texts = TextSelection::default();
            linked(&texts);
            Some(RowContent::Texts(texts))
        });
        assert_eq!(text.as_deref(), Some("in https://a.dev here\n\nin The"));
    }

    struct Tips(TextSelection);

    impl Render for Tips {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let area = self.0.area("area", cx, |selection| {
                let tips = vec![(0..5, Tooltip::new("a")), (10..15, Tooltip::new("b"))];
                selection
                    .text("first and other", [], "\n")
                    .with_tooltips("tips", tips)
                    .into_element()
                    .debug_selector(|| "text".into())
            });
            div()
                .size_full()
                .pt(px(100.))
                .pl(px(100.))
                .flex()
                .child(area)
        }
    }

    #[gpui::test]
    fn each_part_has_its_own_tooltip(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(theme::Theme::dark()));
        let (_, cx) = cx.add_window_view(|_, _| Tips(TextSelection::default()));
        let text = cx.debug_bounds("text").unwrap();
        let mut shown = |part: f32| {
            let x = text.left() + text.size.width * (part / 15.);
            let at = point(x, text.center().y);
            cx.simulate_mouse_move(at, None, Default::default());
            let mut seen = Vec::new();
            for wait in [0, 600] {
                cx.executor().advance_clock(Duration::from_millis(wait));
                cx.run_until_parked();
                cx.update(|window, _| window.refresh());
                cx.run_until_parked();
                seen.push(["tooltip-a", "tooltip-b"].map(|tip| cx.debug_bounds(tip)));
            }
            seen
        };
        let first = shown(2.5);
        assert!(
            matches!(first[..], [[None, None], [Some(_), None]]),
            "{first:?}"
        );
        let bubble = first[1][0].unwrap();
        assert!(bubble.bottom() <= text.top(), "above the text");
        let off = bubble.center().x - (text.left() + text.size.width / 6.);
        assert!(off.abs() < px(1.5), "centred on its part: {off:?}");

        let other = shown(12.5);
        assert!(
            matches!(other[..], [[None, None], [None, Some(_)]]),
            "{other:?}"
        );
        let between = shown(7.5);
        assert!(
            matches!(between[..], [[None, None], [None, None]]),
            "{between:?}"
        );
    }

    #[test]
    fn a_row_rendered_twice_copies_once() {
        let selection = TextSelection::default();
        for _ in 0..2 {
            selection.row(2);
            selection.text("again", [], "\n");
        }
        selection.row(2);
        assert_eq!(selection.contents(), "again");
    }

    #[test]
    fn remapping_rows_moves_the_selection_or_drops_it() {
        let selection = TextSelection::default();
        select(&selection, at(2, 1)..at(4, 3));
        selection.remap_rows(|row| Some(row + 1));
        assert_eq!(selection.0.borrow().range, at(3, 1)..at(5, 3));
        selection.remap_rows(|row| (row != 5).then_some(row));
        assert!(!selection.has_selection());
    }

    #[test]
    fn a_shift_press_after_a_word_selection_extends_by_words() {
        let selection = TextSelection::default();
        selection.text("alpha beta gamma", [], "\n");
        let mut state = selection.0.borrow_mut();
        let word = state.word_range(at(0, 7));
        state.range = word.clone();
        state.mode = Mode::Word(word);
        state.set_head(at(0, 13));
        assert_eq!(state.range, at(0, 6)..at(0, 16));
    }

    #[test]
    fn slices_stop_at_character_boundaries() {
        assert_eq!(slice("héllo", 0, 2), "h");
        assert_eq!(slice("abc", 1, usize::MAX), "bc");
        assert_eq!(slice("abc", 5, 9), "");
    }
}
