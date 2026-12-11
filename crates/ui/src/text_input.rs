use std::{
    ops::Range,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, InspectorElementId, InteractiveElement, IntoElement, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, ParentElement, Pixels,
    Point, Render, ShapedLine, SharedString, Style, Styled, Task, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::FluentBuilder, px,
    relative, size,
};
use theme::ActiveTheme;
use unicode_segmentation::UnicodeSegmentation;

use crate::{Color, Icon, IconName, IconSize};

const CONTEXT: &str = "TextInput";
const BULLET: char = '•';
const CARET_WIDTH: Pixels = px(2.);
/// Keeps the caret off the placeholder's first letter.
const PLACEHOLDER_GAP: Pixels = px(3.);
const BLINK_INTERVAL: Duration = Duration::from_millis(530);
/// Keystrokes closer together than this undo as one step.
const UNDO_GROUP_WINDOW: Duration = Duration::from_secs(1);
const UNDO_LIMIT: usize = 200;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToStart,
        Left,
        Right,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        Home,
        End,
        SelectToStart,
        SelectToEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Submit,
        Cancel,
        FocusNext,
        FocusPrev,
        ShowCharacterPalette,
    ]
);

// `KeyBinding::new` can't resolve `secondary-`, so pick the platform's modifier here.
#[cfg(target_os = "macos")]
macro_rules! secondary {
    ($key:literal) => {
        concat!("cmd-", $key)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! secondary {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("shift-backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("shift-home", SelectToStart, context),
        KeyBinding::new("shift-end", SelectToEnd, context),
        KeyBinding::new("enter", Submit, context),
        KeyBinding::new("escape", Cancel, context),
        KeyBinding::new("tab", FocusNext, context),
        KeyBinding::new("shift-tab", FocusPrev, context),
        KeyBinding::new(secondary!("a"), SelectAll, context),
        KeyBinding::new(secondary!("c"), Copy, context),
        KeyBinding::new(secondary!("x"), Cut, context),
        KeyBinding::new(secondary!("v"), Paste, context),
        KeyBinding::new(secondary!("z"), Undo, context),
        KeyBinding::new(secondary!("shift-z"), Redo, context),
    ];
    if cfg!(target_os = "macos") {
        bindings.extend([
            KeyBinding::new("alt-left", WordLeft, context),
            KeyBinding::new("alt-right", WordRight, context),
            KeyBinding::new("alt-shift-left", SelectWordLeft, context),
            KeyBinding::new("alt-shift-right", SelectWordRight, context),
            KeyBinding::new("alt-backspace", DeleteWordLeft, context),
            KeyBinding::new("alt-delete", DeleteWordRight, context),
            KeyBinding::new("cmd-backspace", DeleteToStart, context),
            KeyBinding::new("cmd-left", Home, context),
            KeyBinding::new("cmd-right", End, context),
            KeyBinding::new("cmd-shift-left", SelectToStart, context),
            KeyBinding::new("cmd-shift-right", SelectToEnd, context),
            KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, context),
        ]);
    } else {
        bindings.extend([
            KeyBinding::new("ctrl-left", WordLeft, context),
            KeyBinding::new("ctrl-right", WordRight, context),
            KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
            KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
            KeyBinding::new("ctrl-backspace", DeleteWordLeft, context),
            KeyBinding::new("ctrl-delete", DeleteWordRight, context),
            KeyBinding::new("ctrl-y", Redo, context),
            KeyBinding::new("ctrl-insert", Copy, context),
            KeyBinding::new("shift-delete", Cut, context),
            KeyBinding::new("shift-insert", Paste, context),
        ]);
    }
    bindings
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextInputSize {
    XSmall,
    Small,
    #[default]
    Medium,
    Large,
}

struct Metrics {
    height: Pixels,
    padding_x: Pixels,
    gap: Pixels,
    radius: Pixels,
    text: Pixels,
    line_height: Pixels,
    icon: IconSize,
}

impl TextInputSize {
    fn metrics(self) -> Metrics {
        let (height, padding_x, gap, radius, text, line_height, icon) = match self {
            TextInputSize::XSmall => (20., 6., 4., 4., 12., 16., IconSize::XSmall),
            TextInputSize::Small => (24., 8., 6., 5., 12., 16., IconSize::XSmall),
            TextInputSize::Medium => (28., 10., 6., 6., 13., 18., IconSize::Small),
            TextInputSize::Large => (32., 12., 8., 7., 14., 20., IconSize::Medium),
        };
        Metrics {
            height: px(height),
            padding_x: px(padding_x),
            gap: px(gap),
            radius: px(radius),
            text: px(text),
            line_height: px(line_height),
            icon,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextInputEvent {
    /// The user changed the text (typing, deleting, pasting, undo). Not emitted by
    /// [`TextInput::set_text`].
    Changed,
    /// Enter.
    Submitted,
    /// Escape. The keystroke also goes on to the input's parents.
    Cancelled,
    Focused,
    Blurred,
}

#[derive(Clone)]
struct Snapshot {
    content: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Typing,
    Deleting,
    /// IME composition: the snapshot was taken when it began.
    Composing,
    Other,
}

struct LastEdit {
    kind: EditKind,
    at: Instant,
    cursor: usize,
}

/// A single-line text input. It holds its own text, selection and focus, so it lives in an
/// entity: `cx.new(|cx| TextInput::new(window, cx).placeholder("Search"))`.
pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    size: TextInputSize,
    bordered: bool,
    filled: bool,
    start_icon: Option<IconName>,
    disabled: bool,
    invalid: bool,
    masked: bool,
    max_length: Option<usize>,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    is_selecting: bool,
    /// The word (or whole text) a double (or triple) click took; dragging extends by whole units.
    unit_drag: Option<Range<usize>>,
    focused: bool,
    caret_visible: bool,
    blink: Option<Task<()>>,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    last_edit: Option<LastEdit>,
    scroll_x: Pixels,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle().tab_stop(true);
        cx.on_focus(&focus_handle, window, |this, _, cx| {
            this.set_focused(true, cx);
        })
        .detach();
        cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.set_focused(false, cx);
        })
        .detach();
        // A background window shows no caret, so it shouldn't keep a timer waking it either.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.restart_blink(cx);
            } else {
                this.stop_blink();
            }
        })
        .detach();

        Self {
            focus_handle,
            content: SharedString::default(),
            placeholder: SharedString::default(),
            size: TextInputSize::default(),
            bordered: true,
            filled: true,
            start_icon: None,
            disabled: false,
            invalid: false,
            masked: false,
            max_length: None,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            is_selecting: false,
            unit_drag: None,
            focused: false,
            caret_visible: true,
            blink: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit: None,
            scroll_x: px(0.),
            last_layout: None,
            last_bounds: None,
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.replace_content(text.into());
        self
    }

    pub fn size(mut self, size: TextInputSize) -> Self {
        self.size = size;
        self
    }

    pub fn bordered(mut self, bordered: bool) -> Self {
        self.bordered = bordered;
        self
    }

    /// Draws the raised background. Turn off for an input that sits on something already framed.
    pub fn filled(mut self, filled: bool) -> Self {
        self.filled = filled;
        self
    }

    pub fn start_icon(mut self, icon: IconName) -> Self {
        self.start_icon = Some(icon);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// Shows a bullet per character and blocks copy and cut, for passwords.
    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    /// Most characters the input accepts; longer typing and pastes are cut off.
    pub fn max_length(mut self, max_length: usize) -> Self {
        self.max_length = Some(max_length);
        let content = self.content.clone();
        self.replace_content(content);
        self
    }

    pub fn value(&self) -> &SharedString {
        &self.content
    }

    /// Replaces the text, puts the caret at its end and clears undo history.
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.replace_content(text.into());
        cx.notify();
    }

    pub fn set_disabled(&mut self, disabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.disabled = disabled;
        if disabled && self.focus_handle.is_focused(window) {
            window.blur(cx);
        }
        cx.notify();
    }

    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        self.invalid = invalid;
        cx.notify();
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.masked = masked;
        cx.notify();
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    fn replace_content(&mut self, text: SharedString) {
        let text = clip_to_max_length("", 0..0, &text, self.max_length);
        self.content = text.to_owned().into();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_edit = None;
    }

    fn set_focused(&mut self, focused: bool, cx: &mut Context<Self>) {
        if self.focused == focused {
            return;
        }
        self.focused = focused;
        if focused {
            self.restart_blink(cx);
            cx.emit(TextInputEvent::Focused);
        } else {
            self.is_selecting = false;
            self.stop_blink();
            cx.emit(TextInputEvent::Blurred);
            cx.notify();
        }
    }

    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_visible = true;
        if !self.focused || self.disabled {
            self.blink = None;
            return;
        }
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let beat = this.update(cx, |input, cx| {
                    input.caret_visible = !input.caret_visible;
                    cx.notify();
                });
                if beat.is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn stop_blink(&mut self) {
        self.blink = None;
        self.caret_visible = true;
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.previous_word_start(self.cursor_offset()), window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.next_word_end(self.cursor_offset()), window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.previous_word_start(self.cursor_offset()), window, cx);
    }

    fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.next_word_end(self.cursor_offset()), window, cx);
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn select_to_start(&mut self, _: &SelectToStart, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, window, cx);
    }

    fn select_to_end(&mut self, _: &SelectToEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.select_range(0..self.content.len(), false, window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), window, cx)
        }
        self.delete_selection(window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), window, cx)
        }
        self.delete_selection(window, cx);
    }

    fn delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_word_start(self.cursor_offset()), window, cx)
        }
        self.delete_selection(window, cx);
    }

    fn delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_word_end(self.cursor_offset()), window, cx)
        }
        self.delete_selection(window, cx);
    }

    fn delete_to_start(&mut self, _: &DeleteToStart, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(0, window, cx)
        }
        self.delete_selection(window, cx);
    }

    fn delete_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(
            self.selected_range.clone(),
            "",
            EditKind::Deleting,
            window,
            cx,
        );
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        // Nothing selected here: let the keystroke reach whatever else might copy.
        if self.selected_range.is_empty() {
            cx.propagate();
            return;
        }
        if !self.masked {
            let text = self.content[self.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.masked && !self.selected_range.is_empty() {
            let text = self.content[self.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.edit(self.selected_range.clone(), "", EditKind::Other, window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let line = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
            let range = self
                .marked_range
                .clone()
                .unwrap_or(self.selected_range.clone());
            self.edit(range, &line, EditKind::Other, window, cx);
        }
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.undo_stack.pop() {
            self.redo_stack.push(self.snapshot());
            self.restore(snapshot, window, cx);
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.redo_stack.pop() {
            self.undo_stack.push(self.snapshot());
            self.restore(snapshot, window, cx);
        }
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submitted);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Cancelled);
        cx.propagate();
    }

    fn focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        window.focus_next(cx);
    }

    fn focus_prev(&mut self, _: &FocusPrev, window: &mut Window, cx: &mut Context<Self>) {
        window.focus_prev(cx);
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.is_selecting = true;
        let offset = self.index_for_mouse_position(event.position);
        match event.click_count {
            0 | 1 => {
                self.unit_drag = None;
                if event.modifiers.shift {
                    self.select_to(offset, window, cx);
                } else {
                    self.move_to(offset, window, cx);
                }
            }
            2 => {
                let word = self.word_range(offset);
                self.unit_drag = Some(word.clone());
                self.select_range(word, false, window, cx);
            }
            _ => {
                self.unit_drag = Some(0..self.content.len());
                self.select_range(0..self.content.len(), false, window, cx);
            }
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
        self.unit_drag = None;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_selecting {
            return;
        }
        // The button came up somewhere we weren't told about.
        if event.pressed_button != Some(MouseButton::Left) {
            self.is_selecting = false;
            self.unit_drag = None;
            return;
        }
        let offset = self.index_for_mouse_position(event.position);
        match self.unit_drag.clone() {
            Some(origin) => {
                let unit = self.word_range(offset);
                let range = origin.start.min(unit.start)..origin.end.max(unit.end);
                self.select_range(range, unit.start < origin.start, window, cx);
            }
            None => self.select_to(offset, window, cx),
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.select_range(offset..offset, false, window, cx);
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let mut range = self.selected_range.clone();
        let mut reversed = self.selection_reversed;
        if reversed {
            range.start = offset
        } else {
            range.end = offset
        };
        if range.end < range.start {
            reversed = !reversed;
            range = range.end..range.start;
        }
        self.select_range(range, reversed, window, cx);
    }

    fn select_range(
        &mut self,
        range: Range<usize>,
        reversed: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = range;
        self.selection_reversed = reversed;
        window.notify_text_selection_changed(&self.focus_handle);
        self.restart_blink(cx);
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
            selection_reversed: self.selection_reversed,
        }
    }

    fn restore(&mut self, snapshot: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        self.content = snapshot.content;
        self.selected_range = snapshot.selected_range;
        self.selection_reversed = snapshot.selection_reversed;
        self.marked_range = None;
        self.last_edit = None;
        window.notify_text_input_changed(&self.focus_handle);
        self.restart_blink(cx);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    /// Replaces `range` with `text`, recording an undo step unless the edit continues the
    /// previous one (typing on, or deleting on, within a second).
    fn edit(
        &mut self,
        range: Range<usize>,
        text: &str,
        kind: EditKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = clip_to_max_length(&self.content, range.clone(), text, self.max_length);
        if range.is_empty() && text.is_empty() {
            return;
        }

        let continues = match (kind, &self.last_edit) {
            (EditKind::Composing, _) => true,
            (EditKind::Typing, Some(last)) => {
                last.kind == EditKind::Typing
                    && last.at.elapsed() < UNDO_GROUP_WINDOW
                    && range.is_empty()
                    && range.start == last.cursor
                    && !text.starts_with(char::is_whitespace)
            }
            (EditKind::Deleting, Some(last)) => {
                last.kind == EditKind::Deleting
                    && last.at.elapsed() < UNDO_GROUP_WINDOW
                    && (range.end == last.cursor || range.start == last.cursor)
            }
            _ => false,
        };
        if !continues {
            self.undo_stack.push(self.snapshot());
            if self.undo_stack.len() > UNDO_LIMIT {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();

        self.content = format!(
            "{}{}{}",
            &self.content[..range.start],
            text,
            &self.content[range.end..]
        )
        .into();
        let cursor = range.start + text.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        self.last_edit = matches!(kind, EditKind::Typing | EditKind::Deleting).then(|| LastEdit {
            kind,
            at: Instant::now(),
            cursor,
        });
        window.notify_text_input_changed(&self.focus_handle);
        self.restart_blink(cx);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.content.len())
    }

    fn previous_word_start(&self, offset: usize) -> usize {
        if self.masked {
            return 0;
        }
        previous_word_start(&self.content, offset)
    }

    fn next_word_end(&self, offset: usize) -> usize {
        if self.masked {
            return self.content.len();
        }
        next_word_end(&self.content, offset)
    }

    /// The word, run of spaces or punctuation at `offset`; the whole text when masked.
    fn word_range(&self, offset: usize) -> Range<usize> {
        if self.masked {
            return 0..self.content.len();
        }
        word_range(&self.content, offset)
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.last_bounds, self.last_layout.as_ref()) else {
            return 0;
        };
        if self.content.is_empty() || line.text != self.display_text() {
            return 0;
        }
        let display = line.closest_index_for_x(position.x - bounds.left() + self.scroll_x);
        self.content_offset(display)
    }

    /// The text as drawn: the content, or a bullet per character when masked.
    fn display_text(&self) -> SharedString {
        if self.masked {
            BULLET
                .to_string()
                .repeat(self.content.chars().count())
                .into()
        } else {
            self.content.clone()
        }
    }

    fn display_offset(&self, offset: usize) -> usize {
        if self.masked {
            masked_offset(&self.content, offset)
        } else {
            offset
        }
    }

    fn content_offset(&self, offset: usize) -> usize {
        if self.masked {
            unmasked_offset(&self.content, offset)
        } else {
            offset
        }
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.range_from_utf16(&range_utf16);
        self.select_range(range, false, window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let kind = if self.marked_range.is_some() {
            EditKind::Composing
        } else {
            EditKind::Typing
        };
        self.edit(range, new_text, kind, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let kind = if self.marked_range.is_some() {
            EditKind::Composing
        } else {
            EditKind::Other
        };
        let new_text = clip_to_max_length(&self.content, range.clone(), new_text, self.max_length);
        self.edit(range.clone(), new_text, kind, window, cx);

        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let start_utf16 = self.offset_to_utf16(range.start);
        let len_utf16 = new_text.encode_utf16().count();
        if let Some(selected) = new_selected_range_utf16 {
            self.selected_range = self.range_from_utf16(
                &(start_utf16 + selected.start.min(len_utf16)
                    ..start_utf16 + selected.end.min(len_utf16)),
            );
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.last_layout.as_ref()?;
        if line.text != self.display_text() {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        let left = bounds.left() - self.scroll_x;
        Some(Bounds::from_corners(
            point(
                left + line.x_for_index(self.display_offset(range.start)),
                bounds.top(),
            ),
            point(
                left + line.x_for_index(self.display_offset(range.end)),
                bounds.bottom(),
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.last_bounds?.localize(&point)?;
        let line = self.last_layout.as_ref()?;
        if line.text != self.display_text() {
            return None;
        }
        let display = line.closest_index_for_x(local.x + self.scroll_x);
        Some(self.offset_to_utf16(self.content_offset(display)))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI skips `on_focus` for focus given before the input's first frame.
        self.set_focused(self.focus_handle.is_focused(window), cx);
        let m = self.size.metrics();
        let colors = &cx.theme().colors;
        let enabled = !self.disabled;
        let border = if self.invalid {
            colors.danger
        } else {
            colors.border
        };
        let focus_border = if self.invalid {
            colors.danger
        } else {
            colors.muted
        };

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(m.gap)
            .h(m.height)
            .px(m.padding_x)
            .rounded(m.radius)
            .text_size(m.text)
            .line_height(m.line_height)
            .text_color(colors.text)
            .when(self.filled, |this| this.bg(colors.raised))
            .when(self.bordered, |this| this.border_1().border_color(border))
            .when(self.disabled, |this| this.opacity(0.5))
            .when(enabled, |this| {
                this.key_context(CONTEXT)
                    .track_focus(&self.focus_handle)
                    .cursor(CursorStyle::IBeam)
                    .when(self.bordered, |this| {
                        this.focus(move |style| style.border_color(focus_border))
                    })
                    .on_action(cx.listener(Self::backspace))
                    .on_action(cx.listener(Self::delete))
                    .on_action(cx.listener(Self::delete_word_left))
                    .on_action(cx.listener(Self::delete_word_right))
                    .on_action(cx.listener(Self::delete_to_start))
                    .on_action(cx.listener(Self::left))
                    .on_action(cx.listener(Self::right))
                    .on_action(cx.listener(Self::word_left))
                    .on_action(cx.listener(Self::word_right))
                    .on_action(cx.listener(Self::select_left))
                    .on_action(cx.listener(Self::select_right))
                    .on_action(cx.listener(Self::select_word_left))
                    .on_action(cx.listener(Self::select_word_right))
                    .on_action(cx.listener(Self::home))
                    .on_action(cx.listener(Self::end))
                    .on_action(cx.listener(Self::select_to_start))
                    .on_action(cx.listener(Self::select_to_end))
                    .on_action(cx.listener(Self::select_all))
                    .on_action(cx.listener(Self::copy))
                    .on_action(cx.listener(Self::cut))
                    .on_action(cx.listener(Self::paste))
                    .on_action(cx.listener(Self::undo))
                    .on_action(cx.listener(Self::redo))
                    .on_action(cx.listener(Self::submit))
                    .on_action(cx.listener(Self::cancel))
                    .on_action(cx.listener(Self::focus_next))
                    .on_action(cx.listener(Self::focus_prev))
                    .on_action(cx.listener(Self::show_character_palette))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
            })
            .children(
                self.start_icon
                    .map(|icon| Icon::new(icon).icon_size(m.icon).color(Color::Muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(TextElement { input: cx.entity() }),
            )
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: ShapedLine,
    origin: Point<Pixels>,
    scroll_x: Pixels,
    caret: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> PrepaintState {
        let input = self.input.read(cx);
        let colors = &cx.theme().colors;
        let style = window.text_style();
        let empty = input.content.is_empty();

        let (text, color) = if empty {
            (input.placeholder.clone(), colors.muted)
        } else {
            (input.display_text(), style.color)
        };
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match input.marked_range.as_ref().filter(|_| !empty) {
            Some(marked) => {
                let start = input.display_offset(marked.start);
                let end = input.display_offset(marked.end);
                vec![
                    TextRun {
                        len: start,
                        ..run.clone()
                    },
                    TextRun {
                        len: end - start,
                        underline: Some(UnderlineStyle {
                            color: Some(color),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        ..run.clone()
                    },
                    TextRun {
                        len: text.len() - end,
                        ..run
                    },
                ]
                .into_iter()
                .filter(|run| run.len > 0)
                .collect()
            }
            None => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(text, font_size, &runs, None);

        let x_for = |offset: usize| {
            if empty {
                px(0.)
            } else {
                line.x_for_index(input.display_offset(offset))
            }
        };
        let caret_x = x_for(input.cursor_offset());

        // Scroll just enough to keep the caret in view, and no further than the text's end.
        let width = bounds.size.width;
        let text_width = if empty { px(0.) } else { line.width() };
        let mut scroll_x = input.scroll_x;
        if caret_x < scroll_x {
            scroll_x = caret_x;
        } else if caret_x + CARET_WIDTH > scroll_x + width {
            scroll_x = caret_x + CARET_WIDTH - width;
        }
        scroll_x = scroll_x
            .min((text_width + CARET_WIDTH - width).max(px(0.)))
            .max(px(0.));

        let left = bounds.left() - scroll_x;
        let selection = (!input.selected_range.is_empty()).then(|| {
            fill(
                Bounds::from_corners(
                    point(left + x_for(input.selected_range.start), bounds.top()),
                    point(left + x_for(input.selected_range.end), bounds.bottom()),
                ),
                colors.info.opacity(0.3),
            )
        });
        let caret = (input.selected_range.is_empty() && input.caret_visible).then(|| {
            fill(
                Bounds::new(
                    point(left + caret_x, bounds.top()),
                    size(CARET_WIDTH, bounds.size.height),
                ),
                colors.text,
            )
        });
        let text_left = if empty { left + PLACEHOLDER_GAP } else { left };

        PrepaintState {
            line,
            origin: point(text_left, bounds.top()),
            scroll_x,
            caret,
            selection,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = self.input.read(cx);
        let focus_handle = input.focus_handle.clone();
        let enabled = !input.disabled;
        let focused = enabled && focus_handle.is_focused(window) && window.is_window_active();
        if enabled {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.input.clone()),
                cx,
            );
        }

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if focused && let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection);
            }
            prepaint
                .line
                .paint(
                    prepaint.origin,
                    window.line_height(),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .ok();
            if focused && let Some(caret) = prepaint.caret.take() {
                window.paint_quad(caret);
            }
        });

        let line = prepaint.line.clone();
        let scroll_x = prepaint.scroll_x;
        self.input.update(cx, |input, _| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
            input.scroll_x = scroll_x;
        });
    }
}

/// `text` cut so that replacing `range` of `content` with it stays within `max` characters.
fn clip_to_max_length<'a>(
    content: &str,
    range: Range<usize>,
    text: &'a str,
    max: Option<usize>,
) -> &'a str {
    let Some(max) = max else {
        return text;
    };
    let kept = content.chars().count() - content[range].chars().count();
    match text.char_indices().nth(max.saturating_sub(kept)) {
        Some((index, _)) => &text[..index],
        None => text,
    }
}

fn masked_offset(content: &str, offset: usize) -> usize {
    content[..offset].chars().count() * BULLET.len_utf8()
}

fn unmasked_offset(content: &str, offset: usize) -> usize {
    content
        .char_indices()
        .nth(offset / BULLET.len_utf8())
        .map_or(content.len(), |(index, _)| index)
}

fn previous_word_start(content: &str, offset: usize) -> usize {
    content
        .unicode_word_indices()
        .rev()
        .find_map(|(index, _)| (index < offset).then_some(index))
        .unwrap_or(0)
}

fn next_word_end(content: &str, offset: usize) -> usize {
    content
        .unicode_word_indices()
        .find_map(|(index, word)| {
            let end = index + word.len();
            (end > offset).then_some(end)
        })
        .unwrap_or(content.len())
}

fn word_range(content: &str, offset: usize) -> Range<usize> {
    let mut last = 0..0;
    for (start, segment) in content.split_word_bound_indices() {
        let range = start..start + segment.len();
        if offset < range.end {
            return range;
        }
        last = range;
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_bindings_parse() {
        assert!(!key_bindings().is_empty());
    }

    #[test]
    fn max_length_cuts_inserted_text() {
        assert_eq!(clip_to_max_length("abc", 3..3, "defg", Some(5)), "de");
        assert_eq!(clip_to_max_length("abc", 0..3, "defg", Some(5)), "defg");
        assert_eq!(clip_to_max_length("abcde", 5..5, "f", Some(5)), "");
        assert_eq!(clip_to_max_length("", 0..0, "🙂🙂🙂", Some(2)), "🙂🙂");
        assert_eq!(clip_to_max_length("abc", 3..3, "defg", None), "defg");
    }

    #[test]
    fn masked_offsets_map_one_bullet_per_char() {
        let content = "a🙂é";
        assert_eq!(masked_offset(content, 0), 0);
        assert_eq!(masked_offset(content, 1), 3);
        assert_eq!(masked_offset(content, 5), 6);
        assert_eq!(masked_offset(content, content.len()), 9);
        assert_eq!(unmasked_offset(content, 3), 1);
        assert_eq!(unmasked_offset(content, 6), 5);
        assert_eq!(unmasked_offset(content, 9), content.len());
    }

    #[test]
    fn word_movement_skips_spaces_and_punctuation() {
        let text = "hello, big world";
        assert_eq!(previous_word_start(text, text.len()), 11);
        assert_eq!(previous_word_start(text, 11), 7);
        assert_eq!(previous_word_start(text, 3), 0);
        assert_eq!(next_word_end(text, 0), 5);
        assert_eq!(next_word_end(text, 5), 10);
        assert_eq!(next_word_end(text, 12), text.len());
    }

    #[test]
    fn double_click_takes_the_word_or_gap_under_the_pointer() {
        let text = "hello big world";
        assert_eq!(word_range(text, 2), 0..5);
        assert_eq!(word_range(text, 5), 5..6);
        assert_eq!(word_range(text, 7), 6..9);
        assert_eq!(word_range(text, text.len()), 10..15);
        assert_eq!(word_range("", 0), 0..0);
    }
}
