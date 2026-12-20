mod hint;
pub(crate) mod pills;
pub use pills::{Pill, PillIcon};

use std::{
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, AvailableSpace, Bounds, ClipboardEntry, ClipboardItem, ContentMask, Context, CursorStyle,
    Element, ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, Font, GlobalElementId, InspectorElementId, InteractiveElement, IntoElement,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    ParentElement, Pixels, Point, Render, ScrollEvent, SharedString, Size, Style, Styled, Task,
    TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill,
    point, prelude::FluentBuilder, px, relative, size,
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
const UNDO_GROUP_WINDOW: Duration = Duration::from_secs(1);
const UNDO_LIMIT: usize = 200;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToLineStart,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        Home,
        End,
        SelectHome,
        SelectEnd,
        TextStart,
        TextEnd,
        SelectToTextStart,
        SelectToTextEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Enter,
        Newline,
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
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("shift-home", SelectHome, context),
        KeyBinding::new("shift-end", SelectEnd, context),
        KeyBinding::new("enter", Enter, context),
        KeyBinding::new("shift-enter", Newline, context),
        KeyBinding::new(secondary!("enter"), Submit, context),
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
            KeyBinding::new("cmd-backspace", DeleteToLineStart, context),
            KeyBinding::new("cmd-left", Home, context),
            KeyBinding::new("cmd-right", End, context),
            KeyBinding::new("cmd-shift-left", SelectHome, context),
            KeyBinding::new("cmd-shift-right", SelectEnd, context),
            KeyBinding::new("cmd-up", TextStart, context),
            KeyBinding::new("cmd-down", TextEnd, context),
            KeyBinding::new("cmd-shift-up", SelectToTextStart, context),
            KeyBinding::new("cmd-shift-down", SelectToTextEnd, context),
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
            KeyBinding::new("ctrl-home", TextStart, context),
            KeyBinding::new("ctrl-end", TextEnd, context),
            KeyBinding::new("ctrl-shift-home", SelectToTextStart, context),
            KeyBinding::new("ctrl-shift-end", SelectToTextEnd, context),
            KeyBinding::new("ctrl-y", Redo, context),
            KeyBinding::new("ctrl-insert", Copy, context),
            KeyBinding::new("shift-delete", Cut, context),
            KeyBinding::new("shift-insert", Paste, context),
        ]);
    }
    bindings
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputSize {
    XSmall,
    Small,
    #[default]
    Medium,
    Large,
}

pub(crate) struct Metrics {
    pub(crate) height: Pixels,
    pub(crate) padding_x: Pixels,
    pub(crate) gap: Pixels,
    pub(crate) radius: Pixels,
    pub(crate) text: Pixels,
    pub(crate) line_height: Pixels,
    pub(crate) icon: IconSize,
}

impl InputSize {
    pub(crate) fn metrics(self) -> Metrics {
        let (height, padding_x, gap, radius, text, line_height, icon) = match self {
            InputSize::XSmall => (20., 6., 4., 4., 12., 16., IconSize::XSmall),
            InputSize::Small => (24., 8., 6., 5., 12., 16., IconSize::XSmall),
            InputSize::Medium => (28., 10., 6., 6., 13., 18., IconSize::Small),
            InputSize::Large => (32., 12., 8., 7., 14., 20., IconSize::Medium),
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
    /// A trigger character was typed at a word's start; it's in the text, at this offset.
    WordTriggered {
        trigger: char,
        at: usize,
    },
    /// Enter in a single-line input; see [`TextInput::submit_on_enter`] for multi-line ones.
    Submitted,
    /// Escape. The keystroke also goes on to the input's parents.
    Cancelled,
    /// A click on the keys after the placeholder; see [`TextInput::set_placeholder_hint`].
    HintClicked,
    Focused,
    Blurred,
}

#[derive(Clone)]
pub struct InputSnapshot {
    content: SharedString,
    pills: Vec<Pill>,
    selected_range: Range<usize>,
    selection_reversed: bool,
}

impl InputSnapshot {
    // With the caret at the end. The pills in order, over `text`.
    pub fn new(text: impl Into<SharedString>, pills: Vec<Pill>) -> Self {
        let content = text.into();
        Self {
            selected_range: content.len()..content.len(),
            content,
            pills,
            selection_reversed: false,
        }
    }

    pub fn pill_ranges(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.pills.iter().map(|pill| pill.range.clone())
    }

    pub fn value(&self) -> &str {
        &self.content
    }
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

#[derive(Clone, Copy)]
enum Unit {
    Word,
    Line,
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    pills: Vec<Pill>,
    placeholder: SharedString,
    placeholder_hint: Option<SharedString>,
    size: InputSize,
    padding_x: Option<Pixels>,
    bordered: bool,
    filled: bool,
    start_icon: Option<IconName>,
    clearable: bool,
    disabled: bool,
    invalid: bool,
    masked: bool,
    max_length: Option<usize>,
    multiline: bool,
    min_rows: usize,
    max_rows: usize,
    submit_on_enter: bool,
    word_triggers: Vec<char>,
    start_trigger: Option<char>,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    is_selecting: bool,
    /// What a double or triple click took; dragging then extends by whole words or lines.
    unit_drag: Option<(Unit, Range<usize>)>,
    /// The x that up and down aim for, so passing a short line doesn't lose the column.
    goal_x: Option<Pixels>,
    focused: bool,
    caret_visible: bool,
    blink: Option<Task<()>>,
    undo_stack: Vec<InputSnapshot>,
    redo_stack: Vec<InputSnapshot>,
    last_edit: Option<LastEdit>,
    scroll: Point<Pixels>,
    /// Scroll the caret into view on the next paint; set when it moves or the text changes.
    autoscroll: bool,
    last_layout: Option<Rc<TextLayout>>,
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
            pills: Vec::new(),
            placeholder: SharedString::default(),
            placeholder_hint: None,
            size: InputSize::default(),
            padding_x: None,
            bordered: true,
            filled: true,
            start_icon: None,
            clearable: false,
            disabled: false,
            invalid: false,
            masked: false,
            max_length: None,
            multiline: false,
            min_rows: 3,
            max_rows: 10,
            submit_on_enter: false,
            word_triggers: Vec::new(),
            start_trigger: None,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            is_selecting: false,
            unit_drag: None,
            goal_x: None,
            focused: false,
            caret_visible: true,
            blink: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit: None,
            scroll: Point::default(),
            autoscroll: true,
            last_layout: None,
            last_bounds: None,
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.replace_content(text.into());
        self
    }

    pub fn size(mut self, size: InputSize) -> Self {
        self.size = size;
        self
    }

    pub fn padding_x(mut self, padding: Pixels) -> Self {
        self.padding_x = Some(padding);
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

    /// An × at the end, while there's text, that clears it (one undo step). Default `false`.
    pub fn clearable(mut self, clearable: bool) -> Self {
        self.clearable = clearable;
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

    /// Shows a bullet per character and blocks copy and cut, for passwords. Masked inputs are
    /// always single-line.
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

    /// Wraps long lines and takes newlines. The input grows with its text from
    /// [`min_rows`](Self::min_rows) to [`max_rows`](Self::max_rows), then scrolls.
    pub fn multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        self
    }

    /// Rows a multi-line input shows when (nearly) empty. Default 3.
    pub fn min_rows(mut self, rows: usize) -> Self {
        self.min_rows = rows.max(1);
        self
    }

    /// Rows a multi-line input grows to before it scrolls. Default 10.
    pub fn max_rows(mut self, rows: usize) -> Self {
        self.max_rows = rows.max(1);
        self
    }

    /// In a multi-line input, enter submits and shift-enter adds a line (chat-style). Off by
    /// default: enter adds a line and ctrl/cmd-enter submits.
    pub fn submit_on_enter(mut self, submit_on_enter: bool) -> Self {
        self.submit_on_enter = submit_on_enter;
        self
    }

    pub fn set_submit_on_enter(&mut self, submit_on_enter: bool) {
        self.submit_on_enter = submit_on_enter;
    }

    pub fn word_trigger(mut self, trigger: char) -> Self {
        self.word_triggers.push(trigger);
        self
    }

    pub fn start_trigger(mut self, trigger: char) -> Self {
        self.start_trigger = Some(trigger);
        self
    }

    pub fn value(&self) -> &SharedString {
        &self.content
    }

    // The text from `start` to the caret. `None` across lines or pills, or with a selection.
    pub fn typed_since(&self, start: usize) -> Option<&str> {
        let caret = self.cursor_offset();
        let pill = (self.pills.iter()).any(|p| p.range.start < caret && start < p.range.end);
        if pill || !self.selected_range.is_empty() {
            return None;
        }
        (self.content.get(start..caret)).filter(|text| !text.contains('\n'))
    }

    pub fn line_width(&self, window: &mut Window) -> Option<Pixels> {
        let font = window.text_style().font();
        let measured = self.measured(&font, window);
        if measured.text.contains('\n') {
            return None;
        }
        let lines = measured.shape(font, self.size.metrics().text, None, window);
        let width = (lines.first()).map_or(px(0.), |line| line.unwrapped_layout.width);
        Some(width + measured.inset)
    }

    // Ignores the start icon and the clear button.
    pub fn height_at(&self, width: Pixels, window: &mut Window) -> Pixels {
        let m = self.size.metrics();
        if !self.is_multiline() {
            return m.height;
        }
        let border = if self.bordered { px(1.) } else { px(0.) };
        let padding_y = (m.height - m.line_height) / 2. - border;
        let padding_x = self.padding_x.unwrap_or(m.padding_x);
        let font = window.text_style().font();
        let measured = self.measured(&font, window);
        let wrap_width = (width - (padding_x + border) * 2. - measured.inset).max(px(1.));
        let rows: usize = (measured.shape(font, m.text, Some(wrap_width), window))
            .iter()
            .map(|line| line.wrap_boundaries.len() + 1)
            .sum();
        let rows = rows.clamp(self.min_rows, self.max_rows.max(self.min_rows));
        m.line_height * rows as f32 + (padding_y + border) * 2.
    }

    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.replace_content(text.into());
        cx.notify();
    }

    pub fn set_snapshot(&mut self, snapshot: InputSnapshot, cx: &mut Context<Self>) {
        self.replace_content(snapshot.content.clone());
        if self.content == snapshot.content {
            self.pills = snapshot.pills;
            self.selected_range = snapshot.selected_range;
            self.selection_reversed = snapshot.selection_reversed;
        }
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
        self.autoscroll = true;
        cx.notify();
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    fn is_multiline(&self) -> bool {
        self.multiline && !self.masked
    }

    fn replace_content(&mut self, text: SharedString) {
        self.pills.clear();
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = clip_to_max_length("", 0..0, &text, self.max_length);
        self.content = text.to_owned().into();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.goal_x = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_edit = None;
        self.autoscroll = true;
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

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(-1., false, window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(1., false, window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(-1., true, window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(1., true, window, cx);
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
        self.move_to(line_start(&self.content, self.cursor_offset()), window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(line_end(&self.content, self.cursor_offset()), window, cx);
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(line_start(&self.content, self.cursor_offset()), window, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(line_end(&self.content, self.cursor_offset()), window, cx);
    }

    fn text_start(&mut self, _: &TextStart, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn text_end(&mut self, _: &TextEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn select_to_text_start(
        &mut self,
        _: &SelectToTextStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(0, window, cx);
    }

    fn select_to_text_end(
        &mut self,
        _: &SelectToTextEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            self.select_to(line_start(&self.content, self.cursor_offset()), window, cx)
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

    // Files, and images without text, go on to the input's parents, which may attach them.
    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let files =
            (item.entries().iter()).any(|entry| matches!(entry, ClipboardEntry::ExternalPaths(_)));
        let text = item.text().filter(|_| !files);
        if text.is_none() {
            cx.propagate();
        }
        if let Some(text) = text {
            self.insert_text(&text, window, cx);
        }
    }

    pub fn insert_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = if self.is_multiline() {
            text
        } else {
            text.replace('\n', " ")
        };
        let range = self
            .marked_range
            .clone()
            .unwrap_or(self.selected_range.clone());
        self.edit(range, &text, EditKind::Other, window, cx);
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

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_multiline() && !self.submit_on_enter {
            self.insert_newline(window, cx);
        } else {
            cx.emit(TextInputEvent::Submitted);
        }
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_multiline() {
            self.insert_newline(window, cx);
        } else {
            cx.emit(TextInputEvent::Submitted);
        }
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submitted);
    }

    fn insert_newline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let range = self
            .marked_range
            .clone()
            .unwrap_or(self.selected_range.clone());
        self.edit(range, "\n", EditKind::Typing, window, cx);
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
        let unit = match event.click_count {
            0 | 1 => None,
            2 => Some(Unit::Word),
            _ => Some(Unit::Line),
        };
        match unit {
            None => {
                self.unit_drag = None;
                if event.modifiers.shift {
                    self.select_to(offset, window, cx);
                } else {
                    self.move_to(offset, window, cx);
                }
            }
            Some(unit) => {
                let range = self.unit_range(unit, offset);
                self.unit_drag = Some((unit, range.clone()));
                self.select_range(range, false, window, cx);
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
            Some((unit, origin)) => {
                let range = self.unit_range(unit, offset);
                let reversed = range.start < origin.start;
                let range = origin.start.min(range.start)..origin.end.max(range.end);
                self.select_range(range, reversed, window, cx);
            }
            None => self.select_to(offset, window, cx),
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(layout), Some(bounds)) = (self.last_layout.as_ref(), self.last_bounds) else {
            return;
        };
        let max = (layout.height() - bounds.size.height).max(px(0.));
        let delta = event.delta.pixel_delta(layout.line_height).y;
        let y = (self.scroll.y - delta).clamp(px(0.), max);
        // At either end, leave the wheel to whatever scrolls around the input.
        if y != self.scroll.y {
            self.scroll.y = y;
            cx.stop_propagation();
            cx.notify();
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
        self.selected_range = self.pill_aligned(range);
        self.selection_reversed = reversed;
        self.goal_x = None;
        self.autoscroll = true;
        window.notify_text_selection_changed(&self.focus_handle);
        self.restart_blink(cx);
        cx.notify();
    }

    /// Moves (or extends the selection) one visual row up or down, keeping the column.
    fn move_vertically(
        &mut self,
        direction: f32,
        select: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A single-line input has nowhere to go; parents may use the arrows (lists, history).
        if !self.is_multiline() {
            cx.propagate();
            return;
        }
        let Some(layout) = self.current_layout() else {
            return;
        };
        let from = self.display_offset(self.cursor_offset());
        let position = layout.position(from);
        let goal_x = self.goal_x.unwrap_or(position.x);
        let y = position.y + layout.line_height * (direction + 0.5);
        let target = if y < px(0.) {
            0
        } else if y >= layout.height() {
            self.content.len()
        } else {
            self.content_offset(layout.index(point(goal_x, y)))
        };
        if select {
            self.select_to(target, window, cx);
        } else {
            self.move_to(target, window, cx);
        }
        self.goal_x = Some(goal_x);
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    pub fn snapshot(&self) -> InputSnapshot {
        InputSnapshot {
            content: self.content.clone(),
            pills: self.pills.clone(),
            selected_range: self.selected_range.clone(),
            selection_reversed: self.selection_reversed,
        }
    }

    fn restore(&mut self, snapshot: InputSnapshot, window: &mut Window, cx: &mut Context<Self>) {
        self.content = snapshot.content;
        self.pills = snapshot.pills;
        self.selected_range = snapshot.selected_range;
        self.selection_reversed = snapshot.selection_reversed;
        self.marked_range = None;
        self.last_edit = None;
        self.goal_x = None;
        self.autoscroll = true;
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

        self.pills
            .retain_mut(|pill| pill.apply_edit(&range, text.len()));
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
        self.goal_x = None;
        self.autoscroll = true;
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
        if let Some(pill) = self.pills.iter().find(|p| p.range.end == offset) {
            return pill.range.start;
        }
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        if let Some(pill) = self.pills.iter().find(|p| p.range.start == offset) {
            return pill.range.end;
        }
        self.content
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.content.len())
    }

    fn previous_word_start(&self, offset: usize) -> usize {
        if self.masked {
            return 0;
        }
        let start = previous_word_start(&self.content, offset);
        self.pills
            .iter()
            .find(|p| p.range.contains(&start))
            .map_or(start, |p| p.range.start)
    }

    fn next_word_end(&self, offset: usize) -> usize {
        if self.masked {
            return self.content.len();
        }
        let end = next_word_end(&self.content, offset);
        self.pills
            .iter()
            .find(|p| p.range.start < end && end < p.range.end)
            .map_or(end, |p| p.range.end)
    }

    /// The word (or run of spaces or punctuation) or the line at `offset`. Masked text is one
    /// word.
    fn unit_range(&self, unit: Unit, offset: usize) -> Range<usize> {
        match unit {
            _ if self.masked => 0..self.content.len(),
            Unit::Word => self
                .pills
                .iter()
                .find(|p| p.range.contains(&offset))
                .map_or_else(|| word_range(&self.content, offset), |p| p.range.clone()),
            Unit::Line => line_start(&self.content, offset)..line_end(&self.content, offset),
        }
    }

    /// The last layout, if it still matches the text.
    fn current_layout(&self) -> Option<Rc<TextLayout>> {
        self.last_layout
            .clone()
            .filter(|layout| layout.text == self.display_text())
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(layout)) = (self.last_bounds, self.current_layout()) else {
            return 0;
        };
        let local = position - bounds.origin + self.scroll;
        self.content_offset(layout.index(local))
    }

    /// The text as drawn: a bullet per character when masked, newlines as spaces when
    /// single-line. Byte offsets match the content except when masked.
    fn display_text(&self) -> SharedString {
        if self.masked {
            BULLET
                .to_string()
                .repeat(self.content.chars().count())
                .into()
        } else if !self.pills.is_empty() {
            let mut display = pills::display_text(&self.content, &self.pills);
            if !self.multiline {
                display = display.replace('\n', " ");
            }
            display.into()
        } else if !self.multiline && self.content.contains('\n') {
            self.content.replace('\n', " ").into()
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
            self.pill_aligned(offset..offset).start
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
        let mut chars = new_text.chars();
        let typed = match (chars.next(), chars.next()) {
            (Some(typed), None)
                if !self.disabled && self.marked_range.is_none() && range.is_empty() =>
            {
                Some(typed)
            }
            _ => None,
        };
        let before = &self.content[..range.start];
        let triggered = typed.filter(|&typed| {
            (self.start_trigger == Some(typed) && before.trim().is_empty())
                || (self.word_triggers.contains(&typed)
                    && (before.is_empty() || before.ends_with(char::is_whitespace)))
        });
        let at = range.start;
        self.edit(range, new_text, kind, window, cx);
        if let Some(trigger) = triggered {
            cx.emit(TextInputEvent::WordTriggered { trigger, at });
        }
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
        let layout = self.current_layout()?;
        let range = self.range_from_utf16(&range_utf16);
        let origin = bounds.origin - self.scroll;
        let start = layout.position(self.display_offset(range.start));
        let end = layout.position(self.display_offset(range.end));
        let right = if end.y == start.y { end.x } else { start.x };
        Some(Bounds::from_corners(
            origin + start,
            origin + point(right, start.y + layout.line_height),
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
        let bounds = self.last_bounds?;
        if !bounds.contains(&point) {
            return None;
        }
        let layout = self.current_layout()?;
        let display = layout.index(point - bounds.origin + self.scroll);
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
        let multiline = self.is_multiline();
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
        // Multi-line inputs pad their first row to where a single-line input puts its text.
        let border_width = if self.bordered { px(1.) } else { px(0.) };
        let padding_y = (m.height - m.line_height) / 2. - border_width;

        div()
            .flex()
            .flex_none()
            .gap(m.gap)
            .px(self.padding_x.unwrap_or(m.padding_x))
            .rounded(m.radius)
            .text_size(m.text)
            .line_height(m.line_height)
            .text_color(colors.text)
            .map(|this| {
                if multiline {
                    this.items_start().py(padding_y)
                } else {
                    this.items_center().h(m.height)
                }
            })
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
                    .on_action(cx.listener(Self::delete_to_line_start))
                    .on_action(cx.listener(Self::left))
                    .on_action(cx.listener(Self::right))
                    .on_action(cx.listener(Self::up))
                    .on_action(cx.listener(Self::down))
                    .on_action(cx.listener(Self::word_left))
                    .on_action(cx.listener(Self::word_right))
                    .on_action(cx.listener(Self::select_left))
                    .on_action(cx.listener(Self::select_right))
                    .on_action(cx.listener(Self::select_up))
                    .on_action(cx.listener(Self::select_down))
                    .on_action(cx.listener(Self::select_word_left))
                    .on_action(cx.listener(Self::select_word_right))
                    .on_action(cx.listener(Self::home))
                    .on_action(cx.listener(Self::end))
                    .on_action(cx.listener(Self::select_home))
                    .on_action(cx.listener(Self::select_end))
                    .on_action(cx.listener(Self::text_start))
                    .on_action(cx.listener(Self::text_end))
                    .on_action(cx.listener(Self::select_to_text_start))
                    .on_action(cx.listener(Self::select_to_text_end))
                    .on_action(cx.listener(Self::select_all))
                    .on_action(cx.listener(Self::copy))
                    .on_action(cx.listener(Self::cut))
                    .on_action(cx.listener(Self::paste))
                    .on_action(cx.listener(Self::undo))
                    .on_action(cx.listener(Self::redo))
                    .on_action(cx.listener(Self::enter))
                    .on_action(cx.listener(Self::newline))
                    .on_action(cx.listener(Self::submit))
                    .on_action(cx.listener(Self::cancel))
                    .on_action(cx.listener(Self::focus_next))
                    .on_action(cx.listener(Self::focus_prev))
                    .on_action(cx.listener(Self::show_character_palette))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .when(multiline, |this| {
                        this.on_scroll(cx.listener(Self::on_scroll))
                    })
            })
            .children(self.start_icon.map(|icon| {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .h(m.line_height)
                    .child(Icon::new(icon).icon_size(m.icon).color(Color::Muted))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(TextElement { input: cx.entity() }),
            )
            .when(
                self.clearable && enabled && !self.content.is_empty(),
                |this| {
                    let hover = colors.text;
                    this.child(
                        div()
                            .id("clear")
                            .group("ui-text-input-clear")
                            .flex_none()
                            .flex()
                            .items_center()
                            .h(m.line_height)
                            .cursor_pointer()
                            .child(
                                Icon::new(IconName::WindowClose)
                                    .icon_size(m.icon)
                                    .color(Color::Muted)
                                    .group_hover("ui-text-input-clear", move |style| {
                                        style.text_color(hover)
                                    }),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    let all = 0..this.content.len();
                                    this.edit(all, "", EditKind::Other, window, cx);
                                    window.focus(&this.focus_handle, cx);
                                }),
                            ),
                    )
                },
            )
    }
}

/// Shaped text, one entry per hard line, each possibly wrapped over several rows. Offsets are
/// into the display text.
pub(crate) struct TextLayout {
    text: SharedString,
    lines: Vec<LaidLine>,
    pub(crate) line_height: Pixels,
}

struct LaidLine {
    start: usize,
    top: Pixels,
    line: WrappedLine,
}

impl LaidLine {
    fn rows(&self) -> usize {
        self.line.wrap_boundaries.len() + 1
    }

    fn row_start(&self, row: usize) -> usize {
        if row == 0 {
            return 0;
        }
        let boundary = self.line.wrap_boundaries[row - 1];
        self.line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index
    }

    fn row_end(&self, row: usize) -> usize {
        if row + 1 < self.rows() {
            self.row_start(row + 1)
        } else {
            self.line.len()
        }
    }
}

impl TextLayout {
    pub(crate) fn with_pills(
        text: SharedString,
        pills: &[Pill],
        width: Option<Pixels>,
        style: &gpui::TextStyle,
        line_height: Pixels,
        window: &Window,
    ) -> Self {
        let run = plain_run(text.len(), style.font(), style.color);
        let size = style.font_size.to_pixels(window.rem_size());
        let lines = shape(text.clone(), &[run], size, width, pills, window);
        Self::new(text, lines, line_height)
    }

    pub(crate) fn line_layouts(
        &self,
    ) -> impl Iterator<Item = std::sync::Arc<gpui::WrappedLineLayout>> + '_ {
        self.lines.iter().map(|line| (*line.line).clone())
    }

    fn new(
        text: SharedString,
        lines: impl IntoIterator<Item = WrappedLine>,
        line_height: Pixels,
    ) -> Self {
        let mut start = 0;
        let mut top = px(0.);
        let lines = lines
            .into_iter()
            .map(|line| {
                let laid = LaidLine { start, top, line };
                start += laid.line.len() + 1;
                top += line_height * laid.rows() as f32;
                laid
            })
            .collect();
        Self {
            text,
            lines,
            line_height,
        }
    }

    pub(crate) fn height(&self) -> Pixels {
        self.lines.last().map_or(self.line_height, |line| {
            line.top + self.line_height * line.rows() as f32
        })
    }

    /// Top-left of the caret at `offset`. An offset where a line wraps sits at the start of the
    /// next row.
    fn position(&self, offset: usize) -> Point<Pixels> {
        let Some(line) = self.lines.iter().rev().find(|line| line.start <= offset) else {
            return point(px(0.), px(0.));
        };
        let index = (offset - line.start).min(line.line.len());
        let row = (1..line.rows())
            .take_while(|&row| line.row_start(row) <= index)
            .last()
            .unwrap_or(0);
        let layout = &line.line.unwrapped_layout;
        let x = layout.x_for_index(index) - layout.x_for_index(line.row_start(row));
        point(x, line.top + self.line_height * row as f32)
    }

    /// The offset closest to `position`, clamped into the text.
    fn index(&self, position: Point<Pixels>) -> usize {
        let Some(line) = self
            .lines
            .iter()
            .rev()
            .find(|line| line.top <= position.y)
            .or(self.lines.first())
        else {
            return 0;
        };
        let row = ((position.y - line.top) / self.line_height).floor().max(0.) as usize;
        let row = row.min(line.rows() - 1);
        let (start, end) = (line.row_start(row), line.row_end(row));
        let layout = &line.line.unwrapped_layout;
        let x = position.x.max(px(0.)) + layout.x_for_index(start);
        let mut index = layout.closest_index_for_x(x).clamp(start, end);
        // The end of a wrapped row is the next row's start; stay on this row instead.
        if index == end && row + 1 < line.rows() {
            index = line.line.text[..end]
                .char_indices()
                .next_back()
                .map_or(start, |(index, _)| index.max(start));
        }
        line.start + index
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    pills: Vec<gpui::AnyElement>,
    hint: Option<gpui::AnyElement>,
    layout: Rc<TextLayout>,
    placeholder: Option<TextLayout>,
    origin: Point<Pixels>,
    scroll: Point<Pixels>,
    caret: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
}

fn shape(
    text: SharedString,
    runs: &[TextRun],
    font_size: Pixels,
    wrap_width: Option<Pixels>,
    pills: &[Pill],
    window: &Window,
) -> Vec<WrappedLine> {
    let font = &runs[0].font;
    let spans: Vec<_> = (pills.iter())
        .map(|pill| pill.span(font, wrap_width, window))
        .collect();
    shape_spans(text, runs, font_size, wrap_width, &spans, window)
}

// Each of `spans` (spaces in the text) takes up the width it says.
fn shape_spans(
    text: SharedString,
    runs: &[TextRun],
    font_size: Pixels,
    wrap_width: Option<Pixels>,
    spans: &[pills::Span],
    window: &Window,
) -> Vec<WrappedLine> {
    let mut lines: Vec<_> = window
        .text_system()
        .shape_text(text, font_size, runs, wrap_width, None)
        .map(|lines| lines.into_iter().collect())
        .unwrap_or_default();
    if !spans.is_empty() {
        pills::layout(
            &mut lines,
            spans,
            runs[0].font.clone(),
            font_size,
            wrap_width,
            window,
        );
    }
    lines
}

fn plain_run(len: usize, font: Font, color: gpui::Hsla) -> TextRun {
    TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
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
        let input = self.input.read(cx);
        let line_height = window.line_height();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if !input.is_multiline() {
            style.size.height = line_height.into();
            return (window.request_layout(style, [], cx), ());
        }

        // Height follows how many rows the text wraps to at the width it gets.
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let font = text_style.font();
        let measured = input.measured(&font, window);
        let (min_rows, max_rows) = (input.min_rows, input.max_rows.max(input.min_rows));
        let layout_id = window.request_measured_layout(
            style,
            move |known: Size<Option<Pixels>>, available: Size<AvailableSpace>, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(width) => Some(width),
                    _ => None,
                });
                let wrap_width = width.map(|width| (width - measured.inset).max(px(1.)));
                let rows: usize = measured
                    .shape(font.clone(), font_size, wrap_width, window)
                    .iter()
                    .map(|line| line.wrap_boundaries.len() + 1)
                    .sum();
                size(
                    width.unwrap_or_default(),
                    line_height * rows.clamp(min_rows, max_rows) as f32,
                )
            },
        );
        (layout_id, ())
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
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let multiline = input.is_multiline();
        let wrap_width = multiline.then(|| (bounds.size.width - CARET_WIDTH).max(px(1.)));

        let text = input.display_text();
        let run = plain_run(text.len(), style.font(), style.color);
        let runs = match input.marked_range.as_ref() {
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
                            color: Some(style.color),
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
            }
            None => vec![run],
        };
        let lines = shape(
            text.clone(),
            &runs,
            font_size,
            wrap_width,
            input.visible_pills(),
            window,
        );
        let layout = TextLayout::new(text, lines, line_height);

        let placeholder = (input.content.is_empty() && !input.placeholder.is_empty()).then(|| {
            let text = input.placeholder_text();
            let runs = [plain_run(text.len(), style.font(), colors.muted)];
            let wrap_width = wrap_width.map(|width| (width - PLACEHOLDER_GAP).max(px(1.)));
            let spans = input.hint_spans(&style.font(), window);
            let lines = shape_spans(text.clone(), &runs, font_size, wrap_width, &spans, window);
            TextLayout::new(text, lines, line_height)
        });

        let caret = layout.position(input.display_offset(input.cursor_offset()));
        let mut scroll = input.scroll;
        if multiline {
            let height = bounds.size.height;
            scroll.x = px(0.);
            if input.autoscroll {
                if caret.y < scroll.y {
                    scroll.y = caret.y;
                } else if caret.y + line_height > scroll.y + height {
                    scroll.y = caret.y + line_height - height;
                }
            }
            scroll.y = scroll
                .y
                .min((layout.height() - height).max(px(0.)))
                .max(px(0.));
        } else {
            // Scroll just enough to keep the caret in view, and no further than the text's end.
            let width = bounds.size.width;
            let text_width = layout
                .lines
                .first()
                .map_or(px(0.), |line| line.line.unwrapped_layout.width);
            scroll.y = px(0.);
            if input.autoscroll {
                if caret.x < scroll.x {
                    scroll.x = caret.x;
                } else if caret.x + CARET_WIDTH > scroll.x + width {
                    scroll.x = caret.x + CARET_WIDTH - width;
                }
            }
            scroll.x = scroll
                .x
                .min((text_width + CARET_WIDTH - width).max(px(0.)))
                .max(px(0.));
        }

        let origin = bounds.origin - scroll;
        let selection_color = colors.info.opacity(0.3);
        let mut selections = Vec::new();
        if !input.selected_range.is_empty() {
            let start = layout.position(input.display_offset(input.selected_range.start));
            let end = layout.position(input.display_offset(input.selected_range.end));
            let row = |y: Pixels, from: Pixels, to: Pixels| {
                fill(
                    Bounds::from_corners(
                        origin + point(from, y),
                        origin + point(to, y + line_height),
                    ),
                    selection_color,
                )
            };
            if start.y == end.y {
                selections.push(row(start.y, start.x, end.x));
            } else {
                // Rows the selection runs past fill to the edge, so line breaks show as selected.
                let full = bounds.size.width + scroll.x;
                selections.push(row(start.y, start.x, full));
                let mut y = start.y + line_height;
                while y < end.y {
                    selections.push(row(y, px(0.), full));
                    y += line_height;
                }
                selections.push(row(end.y, px(0.), end.x));
            }
        }
        let caret = (input.selected_range.is_empty() && input.caret_visible).then(|| {
            fill(
                Bounds::new(origin + caret, size(CARET_WIDTH, line_height)),
                colors.text,
            )
        });

        let pills = input.visible_pills().to_vec();
        let pills = pills::prepaint(&pills, &layout, origin, bounds, window, cx);
        let hint = placeholder.as_ref().and_then(|placeholder| {
            let origin = origin + point(PLACEHOLDER_GAP, px(0.));
            hint::prepaint(&self.input, placeholder, origin, window, cx)
        });
        PrepaintState {
            pills,
            hint,
            layout: Rc::new(layout),
            placeholder,
            origin,
            scroll,
            caret,
            selections,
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
            for pill in &mut prepaint.pills {
                pill.paint(window, cx);
            }
            if focused {
                for selection in prepaint.selections.drain(..) {
                    window.paint_quad(selection);
                }
            }
            if let Some(placeholder) = &prepaint.placeholder {
                paint_lines(
                    placeholder,
                    prepaint.origin + point(PLACEHOLDER_GAP, px(0.)),
                    bounds,
                    window,
                    cx,
                );
            }
            if let Some(hint) = &mut prepaint.hint {
                hint.paint(window, cx);
            }
            paint_lines(&prepaint.layout, prepaint.origin, bounds, window, cx);
            if focused && let Some(caret) = prepaint.caret.take() {
                window.paint_quad(caret);
            }
        });

        let layout = prepaint.layout.clone();
        let scroll = prepaint.scroll;
        self.input.update(cx, |input, _| {
            input.last_layout = Some(layout);
            input.last_bounds = Some(bounds);
            input.scroll = scroll;
            input.autoscroll = false;
        });
    }
}

pub(crate) fn paint_lines(
    layout: &TextLayout,
    origin: Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    for line in &layout.lines {
        let top = origin.y + line.top;
        let bottom = top + layout.line_height * line.rows() as f32;
        if bottom < bounds.top() || top > bounds.bottom() {
            continue;
        }
        line.line
            .paint(
                point(origin.x, top),
                layout.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            )
            .ok();
    }
}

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

fn line_start(content: &str, offset: usize) -> usize {
    content[..offset].rfind('\n').map_or(0, |index| index + 1)
}

fn line_end(content: &str, offset: usize) -> usize {
    content[offset..]
        .find('\n')
        .map_or(content.len(), |index| offset + index)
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

pub(crate) fn word_range(content: &str, offset: usize) -> Range<usize> {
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

    #[test]
    fn line_bounds_stop_at_newlines() {
        let text = "one\ntwo\n\nfour";
        assert_eq!(line_start(text, 0), 0);
        assert_eq!(line_end(text, 0), 3);
        assert_eq!(line_start(text, 5), 4);
        assert_eq!(line_end(text, 5), 7);
        assert_eq!(line_start(text, 8), 8);
        assert_eq!(line_end(text, 8), 8);
        assert_eq!(line_start(text, text.len()), 9);
        assert_eq!(line_end(text, text.len()), text.len());
    }
}
