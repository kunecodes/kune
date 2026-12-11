use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseExitEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Position, ScrollHandle, Size, Style, Task, Window,
    fill, point, px, size,
};
use theme::ActiveTheme;

/// Space between the thumb and the edges of its track.
const INSET: Pixels = px(2.);
const MIN_THUMB: Pixels = px(24.);
/// How long an auto-hiding scrollbar stays after the last scroll.
const HIDE_DELAY: Duration = Duration::from_millis(1000);
/// How long showing or hiding takes.
const FADE: Duration = Duration::from_millis(150);
const MAX_FRAME: Duration = Duration::from_millis(32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollbarSize {
    Small,
    #[default]
    Medium,
}

impl ScrollbarSize {
    fn thickness(self) -> Pixels {
        match self {
            ScrollbarSize::Small => px(4.),
            ScrollbarSize::Medium => px(6.),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Vertical,
    Horizontal,
}

impl Axis {
    fn of_point(self, point: Point<Pixels>) -> Pixels {
        match self {
            Axis::Vertical => point.y,
            Axis::Horizontal => point.x,
        }
    }

    fn of_size(self, size: Size<Pixels>) -> Pixels {
        match self {
            Axis::Vertical => size.height,
            Axis::Horizontal => size.width,
        }
    }
}

/// A scrollbar for an element that scrolls with a [`ScrollHandle`]. It draws over the right
/// (vertical) or bottom (horizontal) edge of that element, wherever it sits in the tree, so put
/// it after the scrolled element to draw on top:
///
/// ```ignore
/// div()
///     .child(div().id("list").size_full().overflow_y_scroll().track_scroll(&handle)...)
///     .child(Scrollbar::vertical(&handle))
/// ```
pub struct Scrollbar {
    key: u64,
    handle: ScrollHandle,
    axis: Axis,
    auto_hide: bool,
    size: ScrollbarSize,
}

impl Scrollbar {
    pub fn vertical(handle: &ScrollHandle) -> Self {
        Self::new(handle, Axis::Vertical)
    }

    pub fn horizontal(handle: &ScrollHandle) -> Self {
        Self::new(handle, Axis::Horizontal)
    }

    fn new(handle: &ScrollHandle, axis: Axis) -> Self {
        // `ScrollHandle` has no identity to key state on, and a fixed id would be shared by
        // sibling scrollbars. Where the scrolled element sat last frame tells scroll areas
        // apart. GPUI needs the id fixed from layout to paint, so it's taken here, not in `id`.
        let origin = handle.bounds().origin;
        let key = (u64::from(f32::from(origin.x).to_bits()) << 32)
            | u64::from(f32::from(origin.y).to_bits());
        Self {
            key,
            handle: handle.clone(),
            axis,
            auto_hide: true,
            size: ScrollbarSize::default(),
        }
    }

    /// Shows the scrollbar only while the pointer is over the scrolled element, while it
    /// scrolls, and for a second after. On by default; off keeps it showing whenever there's
    /// something to scroll.
    pub fn auto_hide(mut self, auto_hide: bool) -> Self {
        self.auto_hide = auto_hide;
        self
    }

    pub fn size(mut self, size: ScrollbarSize) -> Self {
        self.size = size;
        self
    }

    fn geometry(&self) -> Option<Geometry> {
        let axis = self.axis;
        let viewport = self.handle.bounds();
        let max = self.handle.max_offset();
        let (max_along, other_overflows) = match axis {
            Axis::Vertical => (max.y, max.x > px(0.)),
            Axis::Horizontal => (max.x, max.y > px(0.)),
        };
        if max_along <= px(0.) {
            return None;
        }

        let thickness = self.size.thickness();
        let bar = thickness + INSET * 2.;
        // Leave the corner to the other scrollbar when both axes scroll.
        let corner = if other_overflows { bar } else { px(0.) };
        let track = match axis {
            Axis::Vertical => Bounds::new(
                point(viewport.right() - bar, viewport.top()),
                size(bar, viewport.size.height - corner),
            ),
            Axis::Horizontal => Bounds::new(
                point(viewport.left(), viewport.bottom() - bar),
                size(viewport.size.width - corner, bar),
            ),
        };

        let track_len = axis.of_size(track.size) - INSET * 2.;
        let viewport_len = axis.of_size(viewport.size);
        let thumb_len = (track_len * (viewport_len / (viewport_len + max_along)))
            .max(MIN_THUMB)
            .min(track_len);
        let travel = track_len - thumb_len;
        let scrolled = (-axis.of_point(self.handle.offset()) / max_along).clamp(0., 1.);
        let start = INSET + travel * scrolled;
        let thumb = match axis {
            Axis::Vertical => Bounds::new(
                point(track.left() + INSET, track.top() + start),
                size(thickness, thumb_len),
            ),
            Axis::Horizontal => Bounds::new(
                point(track.left() + start, track.top() + INSET),
                size(thumb_len, thickness),
            ),
        };
        Some(Geometry {
            axis,
            viewport,
            track,
            thumb,
            travel,
            max: max_along,
        })
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    axis: Axis,
    viewport: Bounds<Pixels>,
    track: Bounds<Pixels>,
    thumb: Bounds<Pixels>,
    /// How far the thumb can move.
    travel: Pixels,
    /// The scroll offset at the end, along the axis.
    max: Pixels,
}

impl Geometry {
    /// Scrolls so the thumb starts `thumb_start` along the track (pointer coordinates).
    fn scroll_to(&self, handle: &ScrollHandle, thumb_start: Pixels) {
        let track_start = self.axis.of_point(self.track.origin) + INSET;
        let fraction = if self.travel > px(0.) {
            ((thumb_start - track_start) / self.travel).clamp(0., 1.)
        } else {
            0.
        };
        let mut offset = handle.offset();
        match self.axis {
            Axis::Vertical => offset.y = -self.max * fraction,
            Axis::Horizontal => offset.x = -self.max * fraction,
        }
        handle.set_offset(offset);
    }
}

#[derive(Default)]
struct State {
    /// While dragging: where the pointer grabbed the thumb, from the thumb's start.
    grab: Option<Pixels>,
    /// The pointer left the window, so its last known position is stale.
    pointer_gone: bool,
    last_offset: Option<Point<Pixels>>,
    active_until: Option<Instant>,
    hide: Option<Task<()>>,
    /// 0 hidden, 1 shown; eases toward `visible` over [`FADE`].
    fade: f32,
    faded_at: Option<Instant>,
}

impl State {
    /// Moves `fade` toward shown or hidden by the time since the last frame. Steps are capped at
    /// a frame's worth, so a fade that starts after an idle stretch doesn't jump.
    fn step_fade(&mut self, visible: bool, now: Instant, reduce_motion: bool) -> f32 {
        let target = if visible { 1. } else { 0. };
        let elapsed = self.faded_at.map_or(Duration::ZERO, |at| now - at);
        self.faded_at = Some(now);
        let step = match reduce_motion {
            true => 1.,
            false => elapsed.min(MAX_FRAME).as_secs_f32() / FADE.as_secs_f32(),
        };
        self.fade = if self.fade < target {
            (self.fade + step).min(target)
        } else {
            (self.fade - step).max(target)
        };
        self.fade
    }
}

pub struct ScrollbarPrepaint {
    geometry: Geometry,
    hitbox: Hitbox,
    state: Rc<RefCell<State>>,
    fade: f32,
    pointer_inside: bool,
}

impl Element for Scrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Option<ScrollbarPrepaint>;

    fn id(&self) -> Option<ElementId> {
        let name = match self.axis {
            Axis::Vertical => "vertical-scrollbar",
            Axis::Horizontal => "horizontal-scrollbar",
        };
        Some(ElementId::NamedInteger(name.into(), self.key))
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
        // Takes no space: it draws at the scrolled element's bounds.
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<ScrollbarPrepaint> {
        let geometry = self.geometry()?;
        let view = window.current_view();
        let state = window.with_element_state(id?, |state: Option<Rc<RefCell<State>>>, _| {
            let state = state.unwrap_or_default();
            (state.clone(), state)
        });

        let now = Instant::now();
        let mut s = state.borrow_mut();
        let offset = self.handle.offset();
        if self.auto_hide && s.last_offset.is_some_and(|last| last != offset) {
            s.active_until = Some(now + HIDE_DELAY);
            s.hide = Some(window.spawn(cx, async move |cx| {
                cx.background_executor().timer(HIDE_DELAY).await;
                cx.update(|_, cx| cx.notify(view)).ok();
            }));
        }
        s.last_offset = Some(offset);

        // GPUI keeps the last position after the pointer leaves the window. Windows and Linux
        // report leaving as hover status, macOS as a `MouseExitEvent`.
        let pointer_inside = window.is_window_hovered()
            && !s.pointer_gone
            && geometry.viewport.contains(&window.mouse_position());
        let visible = !self.auto_hide
            || pointer_inside
            || s.grab.is_some()
            || s.active_until.is_some_and(|until| now < until);
        let fade = s.step_fade(visible, now, cx.reduce_motion());
        if fade != f32::from(u8::from(visible)) {
            window.request_animation_frame();
        }
        drop(s);

        let hitbox = window.insert_hitbox(geometry.track, HitboxBehavior::BlockMouseExceptScroll);
        Some(ScrollbarPrepaint {
            geometry,
            hitbox,
            state,
            fade,
            pointer_inside,
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Option<ScrollbarPrepaint>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(prepaint) = prepaint.take() else {
            return;
        };
        let ScrollbarPrepaint {
            geometry,
            hitbox,
            state,
            fade,
            pointer_inside,
        } = prepaint;
        let dragging = state.borrow().grab.is_some();
        let track_hovered = hitbox.is_hovered(window);

        if fade > 0. {
            let colors = &cx.theme().colors;
            let radius = self.size.thickness() / 2.;
            if track_hovered || dragging {
                window.paint_quad(fill(geometry.track, colors.muted.opacity(0.08 * fade)));
            }
            let opacity = if dragging {
                0.7
            } else if track_hovered {
                0.55
            } else {
                0.35
            };
            window.paint_quad(
                fill(geometry.thumb, colors.muted.opacity(opacity * fade)).corner_radii(radius),
            );
        }
        window.set_cursor_style(CursorStyle::Arrow, &hitbox);

        let view = window.current_view();
        let axis = geometry.axis;

        window.on_mouse_event({
            let state = state.clone();
            let handle = self.handle.clone();
            let hitbox = hitbox.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || !hitbox.is_hovered(window)
                {
                    return;
                }
                let pointer = axis.of_point(event.position);
                let thumb_start = axis.of_point(geometry.thumb.origin);
                let grab = if geometry.thumb.contains(&event.position) {
                    pointer - thumb_start
                } else {
                    // Jump so the thumb centres on the click, then keep dragging from there.
                    let grab = axis.of_size(geometry.thumb.size) / 2.;
                    geometry.scroll_to(&handle, pointer - grab);
                    grab
                };
                state.borrow_mut().grab = Some(grab);
                cx.stop_propagation();
                cx.notify(view);
            }
        });

        window.on_mouse_event({
            let state = state.clone();
            let handle = self.handle.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                state.borrow_mut().pointer_gone = false;
                let grab = state.borrow().grab;
                if let Some(grab) = grab {
                    if event.pressed_button == Some(MouseButton::Left) {
                        geometry.scroll_to(&handle, axis.of_point(event.position) - grab);
                        cx.stop_propagation();
                    } else {
                        state.borrow_mut().grab = None;
                    }
                    cx.notify(view);
                    return;
                }
                let inside = geometry.viewport.contains(&event.position);
                if inside != pointer_inside || hitbox.is_hovered(window) != track_hovered {
                    cx.notify(view);
                }
            }
        });

        window.on_mouse_event({
            let state = state.clone();
            move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    state.borrow_mut().pointer_gone = true;
                    if pointer_inside {
                        cx.notify(view);
                    }
                }
            }
        });

        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && state.borrow_mut().grab.take().is_some()
            {
                cx.notify(view);
            }
        });
    }
}
