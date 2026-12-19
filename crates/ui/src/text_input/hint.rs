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

#[cfg(all(test, debug_assertions))]
mod tests {
    use gpui::{
        AppContext, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
        VisualTestContext, Window, div, point, px,
    };
    use theme::Theme;

    use super::*;

    struct Field {
        input: Entity<TextInput>,
        width: Pixels,
    }

    impl Render for Field {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().items_start().child(
                div()
                    .debug_selector(|| "field".into())
                    .flex_none()
                    .w(self.width)
                    .child(self.input.clone()),
            )
        }
    }

    fn field(cx: &mut TestAppContext) -> (Entity<Field>, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::init(cx);
        });
        cx.add_window_view(|window, cx| Field {
            input: cx.new(|cx| {
                TextInput::new(window, cx)
                    .multiline(true)
                    .min_rows(1)
                    .max_rows(12)
                    .placeholder("Run the whole test suite again")
            }),
            width: px(600.),
        })
    }

    fn hint(keys: &'static str, field: &Entity<Field>, cx: &mut VisualTestContext) {
        field.update(cx, |field, cx| {
            (field.input).update(cx, |input, cx| {
                input.set_placeholder_hint(Some(keys.into()), cx)
            });
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_hint_is_as_wide_as_its_reserved_room(cx: &mut TestAppContext) {
        let (field, cx) = field(cx);
        for keys in ["tab", "ctrl-shift-enter", "ctrl-k ctrl-s"] {
            hint(keys, &field, cx);
            let drawn = cx.debug_bounds("input-hint").unwrap().size.width;
            let reserved = field.update_in(cx, |field, window, cx| {
                let font = window.text_style().font();
                field.input.read(cx).hint_spans(&font, window)[0].1
            });
            let spare = reserved - GAP - drawn;
            assert!(
                spare >= px(0.) && spare < px(2.),
                "{keys}: {reserved} for {drawn}"
            );
        }
    }

    #[gpui::test]
    fn the_hint_stays_with_the_last_word_at_any_width(cx: &mut TestAppContext) {
        let (field, cx) = field(cx);
        hint("tab", &field, cx);
        let mut rows = std::collections::BTreeSet::new();
        for width in 130..420 {
            field.update(cx, |field, cx| {
                field.width = px(width as f32);
                cx.notify();
            });
            cx.run_until_parked();
            let bounds = cx.debug_bounds("field").unwrap();
            let hint = cx.debug_bounds("input-hint").unwrap();
            assert!(hint.right() <= bounds.right(), "past the edge at {width}");
            assert!(hint.bottom() <= bounds.bottom(), "cut off at {width}");
            // "again" comes before it on its row.
            assert!(hint.left() > bounds.left() + px(40.), "alone at {width}");
            let measured = field.update_in(cx, |field, window, cx| {
                field.input.read(cx).height_at(bounds.size.width, window)
            });
            assert_eq!(measured, bounds.size.height, "at {width}");
            rows.insert(hint.top());
        }
        assert!(rows.len() > 1, "it never wrapped");
    }

    #[gpui::test]
    fn clicking_the_hint_says_so_and_focuses_the_input(cx: &mut TestAppContext) {
        let (field, cx) = field(cx);
        hint("tab", &field, cx);
        let input = field.read_with(cx, |field, _| field.input.clone());
        let clicks = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = clicks.clone();
        let _subscription = cx.update(|_, cx| {
            cx.subscribe(&input, move |_, event, _| {
                if *event == TextInputEvent::HintClicked {
                    count.set(count.get() + 1);
                }
            })
        });
        let at = cx.debug_bounds("input-hint").unwrap().center();
        cx.simulate_click(at, Default::default());
        assert_eq!(clicks.get(), 1);
        cx.update(|window, cx| assert!(input.read(cx).focus_handle.is_focused(window)));

        cx.simulate_input("x");
        assert!(cx.debug_bounds("input-hint").is_none());
        cx.simulate_click(at + point(px(0.), px(0.)), Default::default());
        assert_eq!(clicks.get(), 1);
    }
}
