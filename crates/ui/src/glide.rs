use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Point, Window, ease_out_quint, point,
};

use crate::FrameClock;

const DURATION: Duration = Duration::from_millis(180);

pub struct Glide {
    id: ElementId,
    child: AnyElement,
    animate: bool,
    duration: Duration,
}

impl Glide {
    pub fn new(id: impl Into<ElementId>, child: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            child: child.into_any_element(),
            animate: true,
            duration: DURATION,
        }
    }

    pub fn animate(mut self, animate: bool) -> Self {
        self.animate = animate;
        self
    }

    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }
}

#[derive(Default)]
struct GlideState {
    origin: Option<Point<Pixels>>,
    from: Point<Pixels>,
    clock: FrameClock,
    since: Option<Duration>,
}

impl GlideState {
    fn offset(&self, duration: Duration) -> Point<Pixels> {
        let Some(since) = self.since else {
            return Point::default();
        };
        let t = (self.clock.now() - since).as_secs_f32() / duration.as_secs_f32();
        if t.is_nan() || t >= 1. {
            return Point::default();
        }
        let left = 1. - ease_out_quint()(t);
        point(self.from.x * left, self.from.y * left)
    }
}

impl Element for Glide {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // Scrolling moves the bounds too; only a change in layout should glide.
        let origin = bounds.origin - window.element_offset();
        let animate = self.animate && !cx.reduce_motion();
        let duration = self.duration;
        let offset =
            window.with_element_state(global_id.unwrap(), |state: Option<GlideState>, window| {
                let mut state = state.unwrap_or_default();
                let now = state.clock.tick();
                if state.since.is_some_and(|since| now - since >= duration) {
                    state.since = None;
                }
                let drawn = state.offset(duration);
                if let Some(last) = state.origin
                    && last != origin
                    && animate
                {
                    state.from = last + drawn - origin;
                    state.since = Some(now);
                }
                state.origin = Some(origin);
                let offset = state.offset(duration);
                if state.since.is_some() {
                    window.request_animation_frame();
                }
                (offset, state)
            });
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
