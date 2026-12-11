use std::{rc::Rc, sync::Arc};

use gpui::{
    App, Context, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};

use crate::{Color, Kbd, Text, TextSize, Tooltip, TooltipExt};

type ChangeHandler = Rc<dyn Fn(Option<SharedString>, &mut Window, &mut App)>;

/// A keyboard shortcut shown as [`Kbd`] keycaps that records a new one when clicked (or on
/// enter or space while focused). While recording, escape cancels and backspace or delete
/// removes the shortcut.
///
/// Controlled: render it with `.value(...)` from your state and store what `on_change` gets,
/// a keystroke in GPUI's syntax (`"cmd-shift-k"`) or `None` when removed.
#[derive(IntoElement)]
pub struct ShortcutInput {
    id: ElementId,
    value: Option<SharedString>,
    placeholder: SharedString,
    on_change: Option<ChangeHandler>,
}

impl ShortcutInput {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            value: None,
            placeholder: "Unassigned".into(),
            on_change: None,
        }
    }

    pub fn value(mut self, value: Option<SharedString>) -> Self {
        self.value = value;
        self
    }

    /// Shown muted when there's no value. Default "Unassigned".
    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn on_change(
        mut self,
        handler: impl Fn(Option<SharedString>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

struct State {
    focus_handle: FocusHandle,
    recording: bool,
    on_change: Option<ChangeHandler>,
    _intercept: Subscription,
    _blur: Subscription,
}

impl State {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle().tab_stop(true);
        let _blur = cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.set_recording(false, cx);
        });
        // Interceptors run before key bindings, so the shortcut being recorded doesn't also
        // fire its action.
        let this = cx.weak_entity();
        let _intercept = cx.intercept_keystrokes(move |event, window, cx| {
            let Some(this) = this.upgrade() else {
                return;
            };
            let state = this.read(cx);
            if !state.focus_handle.is_focused(window) {
                return;
            }
            let (recording, on_change) = (state.recording, state.on_change.clone());
            let keystroke = &event.keystroke;
            let plain = !keystroke.modifiers.modified();
            if !recording {
                if plain && matches!(keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.update(cx, |this, cx| this.set_recording(true, cx));
                }
                return;
            }
            cx.stop_propagation();
            if keystroke.is_modifier_key() {
                return;
            }
            this.update(cx, |this, cx| this.set_recording(false, cx));
            let keys = match keystroke.key.as_str() {
                "escape" if plain => return,
                "backspace" | "delete" if plain => None,
                _ => Some(keystroke.unparse(cx.platform_info().os).into()),
            };
            if let Some(on_change) = on_change {
                on_change(keys, window, cx);
            }
        });
        Self {
            focus_handle,
            recording: false,
            on_change: None,
            _intercept,
            _blur,
        }
    }

    fn set_recording(&mut self, recording: bool, cx: &mut Context<Self>) {
        if self.recording != recording {
            self.recording = recording;
            cx.notify();
        }
    }
}

impl RenderOnce for ShortcutInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            ElementId::NamedChild(Arc::new(self.id.clone()), "state".into()),
            cx,
            State::new,
        );
        let on_change = self.on_change;
        let (focus_handle, recording) = state.update(cx, |state, _| {
            state.on_change = on_change;
            (state.focus_handle.clone(), state.recording)
        });

        let content = if recording {
            Text::new("Press a shortcut…")
                .size(TextSize::Small)
                .color(Color::Accent)
                .into_any_element()
        } else if let Some(keys) = self.value {
            Kbd::new(keys).into_any_element()
        } else {
            Text::new(self.placeholder)
                .size(TextSize::Small)
                .color(Color::Muted)
                .into_any_element()
        };

        div()
            .id(self.id)
            .track_focus(&focus_handle)
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .h(px(28.))
            .whitespace_nowrap()
            .cursor_pointer()
            .when(!recording, |this| {
                this.hover(|style| style.opacity(0.8))
                    .with_tooltip(Tooltip::new("Click to change"))
            })
            .on_click(move |_, window, cx| {
                window.focus(&focus_handle, cx);
                state.update(cx, |state, cx| state.set_recording(true, cx));
            })
            .child(content)
    }
}
