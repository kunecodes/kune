use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Pixels, RenderOnce, StatefulInteractiveElement, Styled, Window, actions,
    deferred, div, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{
    Align, Anchor, Placement, Side,
    animation::{Presence, inert, slide},
    placement,
};

const CONTEXT: &str = "Popover";

actions!(popover, [Dismiss]);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some(CONTEXT))]);
}

type OpenChange = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type Content = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    trigger: Option<AnyElement>,
    content: Option<Content>,
    side: Side,
    align: Align,
    offset: Pixels,
    fit: bool,
    shrink: bool,
    open: Option<bool>,
    on_open_change: Option<OpenChange>,
    dismiss_on_outside_click: bool,
    dismiss_on_escape: bool,
}

impl Popover {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            trigger: None,
            content: None,
            side: Side::Bottom,
            align: Align::Start,
            offset: px(4.),
            fit: false,
            shrink: false,
            open: None,
            on_open_change: None,
            dismiss_on_outside_click: true,
            dismiss_on_escape: true,
        }
    }

    /// What the user clicks to open and close it (a `Button`, usually).
    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        self.trigger = Some(trigger.into_any_element());
        self
    }

    /// Builds the panel's contents; called only while it shows (open or closing).
    pub fn content<E: IntoElement>(
        mut self,
        content: impl Fn(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        self.content = Some(Rc::new(move |window, cx| {
            content(window, cx).into_any_element()
        }));
        self
    }

    /// Default `Bottom`.
    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Default `Start`: the panel's left (or top) edge lines up with the trigger's.
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Gap between the trigger and the panel. Default 4px.
    pub fn offset(mut self, offset: Pixels) -> Self {
        self.offset = offset;
        self
    }

    pub fn fit(mut self, fit: bool) -> Self {
        self.fit = fit;
        self
    }

    pub fn shrink(mut self, shrink: bool) -> Self {
        self.shrink = shrink;
        self
    }

    /// Controls whether it's open. The popover then never opens or closes itself: it asks
    /// through [`on_open_change`](Self::on_open_change).
    pub fn open(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    /// Called when the trigger is clicked or the popover is dismissed, with the new state.
    pub fn on_open_change(
        mut self,
        handler: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(handler));
        self
    }

    /// Close on a mouse down outside the panel and the trigger. Default `true`.
    pub fn dismiss_on_outside_click(mut self, dismiss: bool) -> Self {
        self.dismiss_on_outside_click = dismiss;
        self
    }

    /// Close on escape while focus is in the panel. Default `true`.
    pub fn dismiss_on_escape(mut self, dismiss: bool) -> Self {
        self.dismiss_on_escape = dismiss;
        self
    }
}

struct State {
    open: bool,
    was_open: bool,
    focus: FocusHandle,
    /// What had focus when it opened, to hand focus back on close.
    restore: Option<FocusHandle>,
    anchor: Anchor,
    presence: Presence,
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| State {
            open: false,
            was_open: false,
            focus: cx.focus_handle(),
            restore: None,
            anchor: Anchor::new(),
            presence: Presence::default(),
        });
        let controlled = self.open.is_some();
        let open = self.open.unwrap_or(state.read(cx).open);

        let set_open: OpenChange = Rc::new({
            let state = state.clone();
            let on_open_change = self.on_open_change.clone();
            move |value, window, cx| {
                if !controlled {
                    state.update(cx, |state, cx| {
                        state.open = value;
                        cx.notify();
                    });
                }
                if let Some(handler) = &on_open_change {
                    handler(value, window, cx);
                }
            }
        });

        // Focus moves into the panel so escape and keyboard use reach it, and goes back to
        // where it was when the panel closes with focus inside.
        let (focus, anchor, shown) = state.update(cx, |state, cx| {
            if open && !state.was_open {
                state.restore = window.focused(cx);
                window.focus(&state.focus, cx);
            } else if !open && state.was_open {
                if state.focus.contains_focused(window, cx)
                    && let Some(restore) = state.restore.take()
                {
                    window.focus(&restore, cx);
                }
                state.restore = None;
            }
            state.was_open = open;
            let shown = state.presence.step(open, window, cx);
            (state.focus.clone(), state.anchor.clone(), shown)
        });

        let target = anchor.bounds();
        // The trigger's bounds come from the previous frame; there are none if it opens on the
        // first one, so draw again.
        if open && target.is_none() {
            window.request_animation_frame();
        }
        let colors = cx.theme().colors.clone();

        div()
            .id(self.id.clone())
            .flex()
            .map(|this| match self.shrink {
                true => this.min_w_0(),
                false => this.flex_none(),
            })
            .children(self.trigger)
            .child(anchor.probe())
            .on_click({
                let set_open = set_open.clone();
                move |_, window, cx| set_open(!open, window, cx)
            })
            .when_some(
                target.filter(|_| shown > 0.).zip(self.content),
                |this, (target, content)| {
                    let (side, max_height) = if self.fit {
                        let viewport = window.viewport_size();
                        let (side, room) = placement::fit(target, self.side, self.offset, viewport);
                        (side, Some(room))
                    } else {
                        (self.side, None)
                    };
                    let panel = div()
                        .id("popover-panel")
                        .key_context(CONTEXT)
                        .track_focus(&focus)
                        .occlude()
                        .bg(colors.raised)
                        .border_1()
                        .border_color(colors.border)
                        .rounded(px(8.))
                        .shadow_lg()
                        .opacity(shown)
                        .when_some(max_height, |this, height| {
                            this.flex().flex_col().max_h(height)
                        })
                        .when(open && self.dismiss_on_escape, |this| {
                            let set_open = set_open.clone();
                            this.on_action(move |_: &Dismiss, window, cx| {
                                set_open(false, window, cx)
                            })
                        })
                        .when(open && self.dismiss_on_outside_click, |this| {
                            let set_open = set_open.clone();
                            // A press on the trigger is left to its click, which toggles.
                            this.on_mouse_down_out(move |event, window, cx| {
                                if !target.contains(&event.position) {
                                    set_open(false, window, cx);
                                }
                            })
                        })
                        .child(content(window, cx));
                    let placement = Placement::new(target, panel)
                        .side(side)
                        .flip(!self.fit)
                        .align(self.align)
                        .offset(self.offset);
                    this.child(deferred(inert(slide(placement, shown), !open)).with_priority(1))
                },
            )
    }
}
