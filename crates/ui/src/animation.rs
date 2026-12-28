use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationElement, AnimationExt, AnyElement, App, Bounds, ContentMask, Element,
    ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, SpringAnimation,
    SpringConfig, Styled, Window, ease_out_quint, px,
};

use crate::Placement;

pub(crate) const ENTER: Duration = Duration::from_millis(140);

pub(crate) const EXIT: Duration = Duration::from_millis(100);

pub(crate) const SLIDE: Pixels = px(4.);

pub(crate) fn enter() -> Animation {
    Animation::new(ENTER).with_easing(ease_out_quint())
}

pub(crate) fn toggle(on: bool) -> SpringAnimation<bool> {
    SpringAnimation::new(SpringConfig::new(900., 60., 1.)).to(on)
}

pub(crate) fn fade_in<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
) -> AnimationElement<E> {
    element.with_animation(id, enter(), |element, delta| element.opacity(delta))
}

pub(crate) fn slide_in(
    placement: Placement,
    id: impl Into<ElementId>,
) -> AnimationElement<Placement> {
    placement.with_animation(id, enter(), |placement, delta| {
        placement.slide(SLIDE * (1. - delta))
    })
}

// How far along something of that length is. `None` once it's over, and always under reduced
// motion. Draws again until then.
pub(crate) fn running(
    since: Instant,
    duration: Duration,
    window: &mut Window,
    cx: &App,
) -> Option<f32> {
    let t = since.elapsed().as_secs_f32() / duration.as_secs_f32();
    if t >= 1. || cx.reduce_motion() {
        return None;
    }
    window.request_animation_frame();
    Some(t)
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

/// Keep one in element state and [`step`](Self::step) it every frame.
pub struct Presence {
    open: bool,
    /// Where the current transition started, and when.
    from: f32,
    since: Option<Instant>,
    enter: Duration,
    exit: Duration,
    easing: fn(f32) -> f32,
}

impl Default for Presence {
    fn default() -> Self {
        Self::with_timing(ENTER, EXIT, |t| ease_out_quint()(t))
    }
}

impl Presence {
    /// For motion that moves layout, which needs longer and gentler curves than a fade.
    pub fn with_timing(enter: Duration, exit: Duration, easing: fn(f32) -> f32) -> Self {
        Self {
            open: false,
            from: 0.,
            since: None,
            enter,
            exit,
            easing,
        }
    }

    /// Goes there at once.
    pub fn snap(&mut self, open: bool) {
        self.open = open;
        self.since = None;
    }

    /// Moves toward `open` and returns how much shows; draws again until it settles. A change
    /// mid-way continues from where it is.
    pub fn step(&mut self, open: bool, window: &mut Window, cx: &App) -> f32 {
        let now = Instant::now();
        if open != self.open {
            self.from = self.value(now);
            self.open = open;
            self.since = Some(now);
        }
        let target = self.target();
        let value = match cx.reduce_motion() {
            true => target,
            false => self.value(now),
        };
        match value == target {
            true => self.since = None,
            false => window.request_animation_frame(),
        }
        value
    }

    fn target(&self) -> f32 {
        if self.open { 1. } else { 0. }
    }

    fn value(&self, now: Instant) -> f32 {
        let target = self.target();
        let Some(since) = self.since else {
            return target;
        };
        let duration = if self.open { self.enter } else { self.exit };
        let t = now.duration_since(since).as_secs_f32()
            / (duration.as_secs_f32() * (target - self.from).abs());
        // Also catches a zero-length transition (NaN or infinity).
        if t.is_nan() || t >= 1. {
            return target;
        }
        self.from + (target - self.from) * (self.easing)(t)
    }
}

pub fn slide(placement: Placement, shown: f32) -> Placement {
    placement.slide(SLIDE * (1. - shown))
}

pub fn inert(child: impl IntoElement, inert: bool) -> AnyElement {
    match inert {
        true => Inert(child.into_any_element()).into_any_element(),
        false => child.into_any_element(),
    }
}

struct Inert(AnyElement);

impl Element for Inert {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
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
        (self.0.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // Hitboxes keep the content mask they're inserted under; an empty one never hits.
        // Painting has its own mask, so drawing is unaffected.
        let mask = ContentMask {
            bounds: Bounds::default(),
        };
        window.with_content_mask(Some(mask), |window| self.0.prepaint(window, cx));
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
        self.0.paint(window, cx);
    }
}
