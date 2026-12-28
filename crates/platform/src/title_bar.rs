use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, ParentElement,
    Pixels, RenderOnce, StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
    prelude::FluentBuilder, px,
};

use crate::{MAC, WINDOWS, window_controls::window_controls};

pub const TITLE_BAR_HEIGHT: Pixels = px(40.);

const TRAFFIC_LIGHTS_INSET: Pixels = px(84.);

/// Interactive children must `.occlude()`: on Windows the drag area is a native caption
/// (`HTCAPTION`) that swallows anything not occluding it.
#[derive(IntoElement, Default)]
pub struct TitleBar {
    children: Vec<AnyElement>,
    // Of the children: the window's own buttons always show.
    faded: f32,
}

impl TitleBar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn content_opacity(mut self, opacity: f32) -> Self {
        self.faded = 1. - opacity;
        self
    }
}

impl ParentElement for TitleBar {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for TitleBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let should_move = window.use_keyed_state("title-bar-should-move", cx, |_, _| false);
        let traffic_lights = MAC && !window.is_fullscreen();

        div()
            .id("title-bar")
            .window_control_area(WindowControlArea::Drag)
            .h(TITLE_BAR_HEIGHT)
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .when(traffic_lights, |this| this.pl(TRAFFIC_LIGHTS_INSET))
            // Windows treats the drag area as a native caption and handles move, double-click and
            // the system menu itself.
            .when(!WINDOWS, |this| {
                let down = should_move.clone();
                let up = should_move.clone();
                this.on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    down.update(cx, |state, _| *state = true);
                })
                .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                    up.update(cx, |state, _| *state = false);
                })
                .on_mouse_move(move |_: &MouseMoveEvent, window, cx| {
                    if *should_move.read(cx) {
                        should_move.update(cx, |state, _| *state = false);
                        if !cx.has_active_drag() {
                            window.start_window_move();
                        }
                    }
                })
                .on_click(|event, window, _| {
                    if event.click_count() == 2 {
                        if MAC {
                            window.titlebar_double_click();
                        } else {
                            window.zoom_window();
                        }
                    }
                })
            })
            .when(!MAC && !WINDOWS, |this| {
                this.on_mouse_down(MouseButton::Right, |event, window, _| {
                    window.show_window_menu(event.position);
                })
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .when(self.faded > 0., |this| this.opacity(1. - self.faded))
                    // Nothing invisible to click on.
                    .when(self.faded < 1., |this| this.children(self.children)),
            )
            .children(window_controls(window, cx))
    }
}
