//! Shared motion: panels ease in and out, toggles spring between states. Everything settles
//! instantly when the app has reduce motion on.

use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationElement, AnimationExt, AnyElement, App, Bounds, ContentMask, Element,
    ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, SpringAnimation,
    SpringConfig, Styled, Window, ease_out_quint, px,
};

use crate::Placement;

/// How long floating panels (popovers, menus, tooltips, modals) take to appear.
pub(crate) const ENTER: Duration = Duration::from_millis(140);

/// How long they take to disappear.
pub(crate) const EXIT: Duration = Duration::from_millis(100);

/// How far a floating panel slides in from its trigger.
pub(crate) const SLIDE: Pixels = px(4.);

/// A panel's entrance, from 0 (just mounted) to 1.
pub(crate) fn enter() -> Animation {
    Animation::new(ENTER).with_easing(ease_out_quint())
}

/// Toggles (switch knob, checkbox fill): critically damped, settles in about 150ms with no
/// overshoot.
pub(crate) fn toggle(on: bool) -> SpringAnimation<bool> {
    SpringAnimation::new(SpringConfig::new(900., 60., 1.)).to(on)
}

/// Fades `element` in when it first appears.
pub(crate) fn fade_in<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
) -> AnimationElement<E> {
    element.with_animation(id, enter(), |element, delta| element.opacity(delta))
}

/// Slides a placed panel the last few pixels away from its control when it first appears.
pub(crate) fn slide_in(
    placement: Placement,
    id: impl Into<ElementId>,
) -> AnimationElement<Placement> {
    placement.with_animation(id, enter(), |placement, delta| {
        placement.slide(SLIDE * (1. - delta))
    })
}

/// How much of a panel shows, from 0 (gone) to 1, so it can stay on screen while it closes.
/// Keep one in element state and [`step`](Self::step) it every frame.
#[derive(Default)]
pub(crate) struct Presence {
    open: bool,
    /// Where the current transition started, and when.
    from: f32,
    since: Option<Instant>,
}

impl Presence {
    /// Moves toward `open` and returns how much shows; draws again until it settles. A change
    /// mid-way continues from where it is.
    pub(crate) fn step(&mut self, open: bool, window: &mut Window, cx: &App) -> f32 {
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
        let duration = if self.open { ENTER } else { EXIT };
        let t = now.duration_since(since).as_secs_f32()
            / (duration.as_secs_f32() * (target - self.from).abs());
        // Also catches a zero-length transition (NaN or infinity).
        if t.is_nan() || t >= 1. {
            return target;
        }
        self.from + (target - self.from) * ease_out_quint()(t)
    }
}

/// A placed panel `shown` of the way in: the rest of [`SLIDE`] back toward its control.
pub(crate) fn slide(placement: Placement, shown: f32) -> Placement {
    placement.slide(SLIDE * (1. - shown))
}

/// Draws `child` as usual, or with `inert` out of hit testing (a panel on its way out): no
/// hover, clicks or occlusion.
pub(crate) fn inert(child: impl IntoElement, inert: bool) -> AnyElement {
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
