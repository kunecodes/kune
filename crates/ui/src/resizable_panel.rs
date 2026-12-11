use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Div, DragMoveEvent, ElementId, Empty, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, RenderOnce, StatefulInteractiveElement,
    StyleRefinement, Styled, Window, deferred, div, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::Side;

/// Hit area of the handle, centred on the panel's edge.
const HANDLE: Pixels = px(6.);
const LINE: Pixels = px(2.);
const GROUP: &str = "ui-resizable-panel";

type ResizeHandler = Rc<dyn Fn(Pixels, &mut Window, &mut App)>;

/// A panel with a drag handle on one edge that resizes it. Controlled: it shows `size` and
/// reports drags through [`on_resize`](Self::on_resize); the parent stores the size.
#[derive(IntoElement)]
pub struct ResizablePanel {
    id: ElementId,
    edge: Side,
    size: Pixels,
    min_size: Pixels,
    max_size: Pixels,
    on_resize: Option<ResizeHandler>,
    base: Div,
}

impl ResizablePanel {
    /// `edge` is where the handle sits: `Right` for a panel docked on the left, `Top` for one
    /// docked at the bottom, and so on.
    pub fn new(id: impl Into<ElementId>, edge: Side) -> Self {
        Self {
            id: id.into(),
            edge,
            size: px(240.),
            min_size: px(120.),
            max_size: px(f32::MAX),
            on_resize: None,
            base: div(),
        }
    }

    /// Width for a `Left` / `Right` edge, height for `Top` / `Bottom`.
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn min_size(mut self, min_size: Pixels) -> Self {
        self.min_size = min_size;
        self
    }

    pub fn max_size(mut self, max_size: Pixels) -> Self {
        self.max_size = max_size;
        self
    }

    /// Called while dragging with the new size, rounded and clamped to the min and max.
    pub fn on_resize(mut self, handler: impl Fn(Pixels, &mut Window, &mut App) + 'static) -> Self {
        self.on_resize = Some(Rc::new(handler));
        self
    }

    fn horizontal(&self) -> bool {
        matches!(self.edge, Side::Left | Side::Right)
    }
}

impl Styled for ResizablePanel {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for ResizablePanel {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

/// The drag payload. Also its own (empty) drag preview.
#[derive(Clone)]
struct ResizeDrag {
    id: ElementId,
    /// Pointer minus the edge, along the axis, when the drag started.
    grab: Pixels,
}

impl Render for ResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl RenderOnce for ResizablePanel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let horizontal = self.horizontal();
        let edge = self.edge;
        let min = self.min_size;
        let max = self.max_size.max(min);
        let size = self.size.clamp(min, max);

        // GPUI hides the drag value, so the panel remembers whether the active drag is its own.
        let dragging = window.use_keyed_state(self.id.clone(), cx, |_, _| false);
        if *dragging.read(cx) && !cx.has_active_drag() {
            dragging.update(cx, |dragging, _| *dragging = false);
        }
        let active = *dragging.read(cx);
        let muted = cx.theme().colors.muted;

        let handle = div()
            .id(self.id.clone())
            .group(GROUP)
            .absolute()
            .map(|this| match edge {
                Side::Left => this.left(-HANDLE / 2.),
                Side::Right => this.right(-HANDLE / 2.),
                Side::Top => this.top(-HANDLE / 2.),
                Side::Bottom => this.bottom(-HANDLE / 2.),
            })
            .map(|this| match horizontal {
                true => this.top_0().h_full().w(HANDLE).cursor_col_resize(),
                false => this.left_0().w_full().h(HANDLE).cursor_row_resize(),
            })
            .child(
                div()
                    .absolute()
                    .map(|this| match horizontal {
                        true => this.top_0().h_full().w(LINE).left((HANDLE - LINE) / 2.),
                        false => this.left_0().w_full().h(LINE).top((HANDLE - LINE) / 2.),
                    })
                    .map(|this| match active {
                        true => this.bg(muted.opacity(0.5)),
                        false => this.group_hover(GROUP, move |this| this.bg(muted.opacity(0.3))),
                    }),
            )
            .on_drag(
                ResizeDrag {
                    id: self.id.clone(),
                    grab: px(0.),
                },
                move |drag, offset, _, cx| {
                    dragging.update(cx, |dragging, _| *dragging = true);
                    let along = if horizontal { offset.x } else { offset.y };
                    let drag = ResizeDrag {
                        id: drag.id.clone(),
                        grab: along - HANDLE / 2.,
                    };
                    cx.new(|_| drag)
                },
            );

        let id = self.id;
        let on_resize = self.on_resize;
        self.base
            .relative()
            .flex_none()
            .map(|this| match horizontal {
                true => this.w(size),
                false => this.h(size),
            })
            .on_drag_move(move |event: &DragMoveEvent<ResizeDrag>, window, cx| {
                let drag = event.drag(cx);
                if drag.id != id {
                    return;
                }
                let Some(on_resize) = &on_resize else {
                    return;
                };
                let bounds = event.bounds;
                let pointer = event.event.position;
                let new_size = match edge {
                    Side::Left => bounds.right() - (pointer.x - drag.grab),
                    Side::Right => (pointer.x - drag.grab) - bounds.left(),
                    Side::Top => bounds.bottom() - (pointer.y - drag.grab),
                    Side::Bottom => (pointer.y - drag.grab) - bounds.top(),
                }
                .round()
                .clamp(min, max);
                if new_size != size {
                    on_resize(new_size, window, cx);
                }
            })
            // Deferred so the half outside the panel stays on top of its neighbour, and with
            // priority 0 so popovers and modals still cover it.
            .child(deferred(handle))
    }
}
