use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, IntoElement, ParentElement, Pixels, Styled, canvas, div, ease_out_quint, px,
};
use protocol::ItemId;

use crate::blocks::Fold;

pub(crate) const DURATION: Duration = Duration::from_millis(180);

/// What a reveal measured: a row's body, or a row of a "Worked for" fold; or the whole of
/// what a "Show more" cuts short, to know whether it's long.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Measured {
    Body(Fold),
    Row(ItemId),
    Whole(Fold),
}

/// The natural heights reveals measured, from the last frame they drew.
pub(crate) type Heights = Rc<RefCell<HashMap<Measured, Pixels>>>;

/// A fold opening or closing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Motion {
    pub opening: bool,
    pub started: Instant,
}

impl Motion {
    /// A motion toward `opening` that starts where `from` is now, so a click mid-way turns
    /// it around instead of jumping.
    pub fn toward(opening: bool, from: Option<Motion>, now: Instant) -> Self {
        let progress = match from.filter(|from| !from.done(now)) {
            Some(from) => {
                let shown = from.openness(now);
                let eased = if opening { shown } else { 1. - shown };
                1. - (1. - eased).powf(0.2)
            }
            None => 0.,
        };
        let started = now.checked_sub(DURATION.mul_f32(progress)).unwrap_or(now);
        Self { opening, started }
    }

    pub fn remaining(&self, now: Instant) -> Duration {
        DURATION.saturating_sub(now.saturating_duration_since(self.started))
    }

    pub fn done(&self, now: Instant) -> bool {
        self.progress(now) >= 1.
    }

    /// How much of the fold shows: 0 closed, 1 open.
    pub fn openness(&self, now: Instant) -> f32 {
        let eased = ease_out_quint()(self.progress(now));
        if self.opening { eased } else { 1. - eased }
    }

    fn progress(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.started);
        (elapsed.as_secs_f32() / DURATION.as_secs_f32()).min(1.)
    }
}

/// `content` cut to the motion's openness of its height. It's laid out whole underneath and
/// measured each frame. Until it's measured, an opening shows nothing and a closing shows it
/// whole, so neither jumps.
pub(crate) fn reveal(
    content: impl IntoElement,
    key: Measured,
    motion: Motion,
    now: Instant,
    heights: &Heights,
) -> AnyElement {
    let openness = motion.openness(now);
    let measured = heights.borrow().get(&key).copied();
    let heights = heights.clone();
    let measure = canvas(
        move |bounds, _, _| {
            heights.borrow_mut().insert(key, bounds.size.height);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();
    let height = match measured {
        Some(height) => height,
        None if motion.opening => px(0.),
        None => {
            return div()
                .relative()
                .w_full()
                .child(content)
                .child(measure)
                .into_any_element();
        }
    };
    div()
        .relative()
        .w_full()
        .h(height * openness)
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .opacity(openness)
                .child(content)
                .child(measure),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_around_keeps_the_openness() {
        let start = Instant::now();
        let opening = Motion {
            opening: true,
            started: start,
        };
        let now = start + DURATION / 3;
        let shown = opening.openness(now);
        let closing = Motion::toward(false, Some(opening), now);
        assert!((closing.openness(now) - shown).abs() < 1e-3);
        assert!(closing.remaining(now) < DURATION);
        assert_eq!(Motion::toward(true, None, now).openness(now), 0.);
        assert_eq!(Motion::toward(false, None, now).openness(now), 1.);
    }
}
