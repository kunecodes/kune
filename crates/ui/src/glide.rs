use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Point, Window, ease_out_quint, point,
};

use crate::FrameClock;

const DURATION: Duration = Duration::from_millis(180);

pub struct Glide {
    key: Key,
    child: AnyElement,
    animate: bool,
    duration: Duration,
    easing: fn(f32) -> f32,
}

enum Key {
    Id(ElementId),
    Place(GlidePlace),
}

impl Glide {
    pub fn new(id: impl Into<ElementId>, child: impl IntoElement) -> Self {
        Self::keyed(Key::Id(id.into()), child)
    }

    // Moves from wherever the last one with this place was drawn, in any view.
    pub fn from_place(place: &GlidePlace, child: impl IntoElement) -> Self {
        Self::keyed(Key::Place(place.clone()), child)
    }

    fn keyed(key: Key, child: impl IntoElement) -> Self {
        Self {
            key,
            child: child.into_any_element(),
            animate: true,
            duration: DURATION,
            easing: |t| ease_out_quint()(t),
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

    pub fn easing(mut self, easing: fn(f32) -> f32) -> Self {
        self.easing = easing;
        self
    }
}

// Where something was last drawn, for a `Glide` that goes on in another view.
#[derive(Clone, Default)]
pub struct GlidePlace(Rc<RefCell<GlideState>>);

impl GlidePlace {
    pub fn clear(&self) {
        self.0.take();
    }

    pub fn is_moving(&self) -> bool {
        self.0.borrow().since.is_some()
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
    fn offset(&self, duration: Duration, easing: fn(f32) -> f32) -> Point<Pixels> {
        let Some(since) = self.since else {
            return Point::default();
        };
        let t = (self.clock.now() - since).as_secs_f32() / duration.as_secs_f32();
        if t.is_nan() || t >= 1. {
            return Point::default();
        }
        let left = 1. - easing(t);
        point(self.from.x * left, self.from.y * left)
    }

    fn step(&mut self, origin: Point<Pixels>, glide: &Glide, still: bool) -> Point<Pixels> {
        let (duration, easing) = (glide.duration, glide.easing);
        let now = self.clock.tick();
        if still || self.since.is_some_and(|since| now - since >= duration) {
            self.since = None;
        }
        let drawn = self.offset(duration, easing);
        if let Some(last) = self.origin
            && last != origin
            && glide.animate
            && !still
        {
            self.from = last + drawn - origin;
            self.since = Some(now);
        }
        self.origin = Some(origin);
        self.offset(duration, easing)
    }
}

impl Element for Glide {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        match &self.key {
            Key::Id(id) => Some(id.clone()),
            Key::Place(_) => None,
        }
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
        let still = cx.reduce_motion();
        let (offset, moving) = match &self.key {
            Key::Place(place) => {
                let mut state = place.0.borrow_mut();
                (state.step(origin, self, still), state.since.is_some())
            }
            Key::Id(_) => window.with_element_state(global_id.unwrap(), |state, _| {
                let mut state: GlideState = state.unwrap_or_default();
                let offset = state.step(origin, self, still);
                ((offset, state.since.is_some()), state)
            }),
        };
        if moving {
            window.request_animation_frame();
        }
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
