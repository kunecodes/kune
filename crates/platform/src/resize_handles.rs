use gpui::{
    Decorations, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, ResizeEdge,
    Styled, Window, div, px,
};

use crate::{MAC, WINDOWS};

const EDGE: Pixels = px(6.);
const CORNER: Pixels = px(12.);

/// Edges and corners that resize a Linux window drawing its own frame. Render it last, as an
/// overlay at the root of the window. Windows and macOS resize natively.
pub fn resize_handles(window: &Window) -> Option<impl IntoElement> {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return None;
    };
    if MAC || WINDOWS || window.is_maximized() || window.is_fullscreen() || tiling.is_tiled() {
        return None;
    }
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

fn zone(id: &'static str, edge: ResizeEdge) -> impl IntoElement {
    let base = div().id(id).absolute().occlude();
    let base = match edge {
        ResizeEdge::TopLeft => base.top_0().left_0().size(CORNER).cursor_nwse_resize(),
        ResizeEdge::TopRight => base.top_0().right_0().size(CORNER).cursor_nesw_resize(),
        ResizeEdge::BottomLeft => base.bottom_0().left_0().size(CORNER).cursor_nesw_resize(),
        ResizeEdge::BottomRight => base.bottom_0().right_0().size(CORNER).cursor_nwse_resize(),
        ResizeEdge::Top => base
            .top_0()
            .left(CORNER)
            .right(CORNER)
            .h(EDGE)
            .cursor_ns_resize(),
        ResizeEdge::Bottom => base
            .bottom_0()
            .left(CORNER)
            .right(CORNER)
            .h(EDGE)
            .cursor_ns_resize(),
        ResizeEdge::Left => base
            .left_0()
            .top(CORNER)
            .bottom(CORNER)
            .w(EDGE)
            .cursor_ew_resize(),
        ResizeEdge::Right => base
            .right_0()
            .top(CORNER)
            .bottom(CORNER)
            .w(EDGE)
            .cursor_ew_resize(),
    };
    base.on_mouse_down(MouseButton::Left, move |_, window, cx| {
        cx.stop_propagation();
        window.start_window_resize(edge);
    })
}
