use gpui::{
    AnyElement, App, Decorations, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, ParentElement, Pixels, RenderOnce, ResizeEdge, SharedString,
    StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowControlArea,
    WindowDecorations, WindowOptions, div, point, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;
use ui::{Icon, IconName, IconSize};

pub const HEIGHT: Pixels = px(40.);

const MAC: bool = cfg!(target_os = "macos");
const WINDOWS: bool = cfg!(target_os = "windows");

// Matches the vertical inset ((40 - 14) / 2); three 14px buttons 9px apart end at x = 73.
const TRAFFIC_LIGHT_X: f32 = 13.;
const TRAFFIC_LIGHT_SIZE: f32 = 14.;
const TRAFFIC_LIGHTS_INSET: Pixels = px(84.);

/// Window options for a window whose title bar is drawn by [`TitleBar`].
pub fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Kune".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(
                px(TRAFFIC_LIGHT_X),
                (HEIGHT - px(TRAFFIC_LIGHT_SIZE)) / 2.,
            )),
        }),
        // Otherwise AppKit drags the window from anywhere in the top ~28px, controls included.
        app_owns_titlebar_drag: true,
        // Only read on Linux; without it KDE stacks its own title bar above ours.
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

/// The top row of the window: drags the window, leaves room for the macOS traffic lights and
/// draws minimize/maximize/close on Windows and Linux. Children fill the space in between.
///
/// Interactive children must `.occlude()`: on Windows the drag area is a native caption
/// (`HTCAPTION`), and anything that doesn't occlude it gets swallowed by window dragging.
#[derive(IntoElement, Default)]
pub struct TitleBar {
    children: Vec<AnyElement>,
}

impl TitleBar {
    pub fn new() -> Self {
        Self::default()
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
            .h(HEIGHT)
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
                    .children(self.children),
            )
            .children(window_controls(window, cx))
    }
}

fn window_controls(window: &Window, cx: &App) -> Option<impl IntoElement> {
    let client_drawn =
        WINDOWS || matches!(window.window_decorations(), Decorations::Client { .. });
    if MAC || !client_drawn {
        return None;
    }
    let (max_icon, max_label) = if window.is_maximized() {
        (IconName::WindowRestore, "Restore")
    } else {
        (IconName::WindowMaximize, "Maximize")
    };
    Some(
        div()
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .pr(px(8.))
            .child(control(WindowControlArea::Min, IconName::WindowMinimize, "Minimize", cx))
            .child(control(WindowControlArea::Max, max_icon, max_label, cx))
            .child(control(WindowControlArea::Close, IconName::WindowClose, "Close", cx)),
    )
}

fn control(
    area: WindowControlArea,
    icon: IconName,
    label: &'static str,
    cx: &App,
) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let close = area == WindowControlArea::Close;
    let hover_bg = if close { colors.danger.opacity(0.5) } else { colors.hover };
    let hover_fg: Hsla = if close { gpui::white() } else { colors.text };
    let group = SharedString::from(format!("window-control-{label}"));

    div()
        .id(group.clone())
        .group(group.clone())
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .window_control_area(area)
        .size(px(28.))
        .rounded(px(6.))
        .hover(move |style| style.bg(hover_bg))
        .child(
            Icon::new(icon)
                .icon_size(IconSize::Small)
                .text_color(colors.muted)
                .group_hover(group, move |style| style.text_color(hover_fg)),
        )
        // Windows maps these areas to native caption buttons (snap layouts included) and handles
        // the click itself.
        .when(!WINDOWS, |this| {
            this.on_click(move |_, window, _| match area {
                WindowControlArea::Min => window.minimize_window(),
                WindowControlArea::Max => window.zoom_window(),
                WindowControlArea::Close => window.remove_window(),
                WindowControlArea::Drag => {}
            })
        })
}

/// Edges and corners that resize a Linux window drawing its own frame. Render it last, as an
/// overlay at the root of the window. Windows and macOS resize natively.
pub fn resize_handles(window: &Window) -> Option<impl IntoElement> {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return None;
    };
    if MAC || WINDOWS || window.is_maximized() || window.is_fullscreen() || tiling.is_tiled() {
        return None;
    }
    const EDGE: Pixels = px(6.);
    const CORNER: Pixels = px(12.);
    let zone = |id: &'static str, edge: ResizeEdge| {
        let base = div().id(id).absolute().occlude();
        let base = match edge {
            ResizeEdge::TopLeft => base.top_0().left_0().size(CORNER).cursor_nwse_resize(),
            ResizeEdge::TopRight => base.top_0().right_0().size(CORNER).cursor_nesw_resize(),
            ResizeEdge::BottomLeft => base.bottom_0().left_0().size(CORNER).cursor_nesw_resize(),
            ResizeEdge::BottomRight => base.bottom_0().right_0().size(CORNER).cursor_nwse_resize(),
            ResizeEdge::Top => base.top_0().left(CORNER).right(CORNER).h(EDGE).cursor_ns_resize(),
            ResizeEdge::Bottom => base.bottom_0().left(CORNER).right(CORNER).h(EDGE).cursor_ns_resize(),
            ResizeEdge::Left => base.left_0().top(CORNER).bottom(CORNER).w(EDGE).cursor_ew_resize(),
            ResizeEdge::Right => base.right_0().top(CORNER).bottom(CORNER).w(EDGE).cursor_ew_resize(),
        };
        base.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        })
    };
    Some(
        div()
            .absolute()
            .inset_0()
            .child(zone("resize-nw", ResizeEdge::TopLeft))
            .child(zone("resize-ne", ResizeEdge::TopRight))
            .child(zone("resize-sw", ResizeEdge::BottomLeft))
            .child(zone("resize-se", ResizeEdge::BottomRight))
            .child(zone("resize-n", ResizeEdge::Top))
            .child(zone("resize-s", ResizeEdge::Bottom))
            .child(zone("resize-w", ResizeEdge::Left))
            .child(zone("resize-e", ResizeEdge::Right)),
    )
}
