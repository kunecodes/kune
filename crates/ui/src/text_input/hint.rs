use std::ops::Range;

use gpui::{
    AnyElement, App, AvailableSpace, Context, Entity, Font, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, SharedString, Styled, Window, WrappedLine, div, px,
    size,
};

use super::{
    CARET_WIDTH, PLACEHOLDER_GAP, Pill, TextInput, TextInputEvent, TextLayout, pills::Span, shape,
    shape_spans,
};
use crate::{Kbd, KbdVariant};

const GAP: Pixels = px(6.);
const GROUP: &str = "input-hint";

// What an input lays out: its text, or while it's empty its placeholder with the keys after it.
pub(super) struct Measured {
    pub(super) text: SharedString,
    // What it keeps clear of the width.
    pub(super) inset: Pixels,
    pills: Vec<Pill>,
    hint: Vec<Span>,
}

impl Measured {
    pub(super) fn shape(
        &self,
        font: Font,
        font_size: Pixels,
        wrap_width: Option<Pixels>,
        window: &Window,
    ) -> Vec<WrappedLine> {
        let runs = [super::plain_run(self.text.len(), font, gpui::black())];
        let text = self.text.clone();
        match self.hint.is_empty() {
            true => shape(text, &runs, font_size, wrap_width, &self.pills, window),
            false => shape_spans(text, &runs, font_size, wrap_width, &self.hint, window),
        }
    }
}

fn kbd(keys: SharedString) -> Kbd {
    (Kbd::new(keys).variant(KbdVariant::Flat)).hover_group(GROUP)
}

impl TextInput {
    /// Keys shown as a keycap after the placeholder; clicking it emits
    /// [`TextInputEvent::HintClicked`].
    pub fn set_placeholder_hint(&mut self, keys: Option<SharedString>, cx: &mut Context<Self>) {
        self.placeholder_hint = keys;
        cx.notify();
    }

    // With a hint it ends in a space the keycap takes the place of. Nothing breaks a line
    // between the last word and that, so the keycap never wraps alone.
    pub(super) fn placeholder_text(&self) -> SharedString {
        match self.hint() {
            Some(_) => format!("{} ", self.placeholder).into(),
            None => self.placeholder.clone(),
        }
    }

    pub(super) fn hint_spans(&self, font: &Font, window: &Window) -> Vec<Span> {
        let Some(keys) = self.hint() else {
            return Vec::new();
        };
        let width = GAP + kbd(keys.clone()).width(font, window);
        vec![(self.hint_range(), width)]
    }

    pub(super) fn measured(&self, font: &Font, window: &Window) -> Measured {
        if self.content.is_empty() {
            Measured {
                text: self.placeholder_text(),
                inset: CARET_WIDTH + PLACEHOLDER_GAP,
                pills: Vec::new(),
                hint: self.hint_spans(font, window),
            }
        } else {
            Measured {
                text: self.display_text(),
                inset: CARET_WIDTH,
                pills: self.visible_pills().to_vec(),
                hint: Vec::new(),
            }
        }
    }

    fn hint(&self) -> Option<&SharedString> {
        (self.placeholder_hint.as_ref()).filter(|_| !self.placeholder.is_empty())
    }

    fn hint_range(&self) -> Range<usize> {
        self.placeholder.len()..self.placeholder.len() + 1
    }
}

pub(super) fn prepaint(
    input: &Entity<TextInput>,
    placeholder: &TextLayout,
    origin: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let this = input.read(cx);
    let keys = this.hint()?.clone();
    let position = origin + placeholder.position(this.hint_range().start);
    let enabled = !this.disabled;
    let input = input.clone();
    let mut hint = div()
        .group(GROUP)
        .debug_selector(|| "input-hint".into())
        .flex()
        .items_center()
        .h(placeholder.line_height)
        .ml(GAP)
        .cursor_pointer()
        .child(kbd(keys))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            if !enabled {
                return;
            }
            input.update(cx, |input, cx| {
                window.focus(&input.focus_handle, cx);
                cx.emit(TextInputEvent::HintClicked);
            });
        })
        .into_any_element();
    let space = size(
        AvailableSpace::MinContent,
        AvailableSpace::Definite(placeholder.line_height),
    );
    hint.prepaint_as_root(position, space, window, cx);
    Some(hint)
}
