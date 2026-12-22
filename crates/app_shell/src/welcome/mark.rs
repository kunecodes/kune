use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Hsla, IntoElement, Pixels, SpringConfig, SpringState, Styled, Window, canvas, px,
};

use crate::transition::still_mark;

const DRAW: SpringConfig = SpringConfig::new(60., 15., 1.);
const MOVE: SpringConfig = SpringConfig::new(150., 24., 1.);
const SETTLED: f32 = 0.002;
const MAX_STEP: Duration = Duration::from_millis(1000 / 30);

// How far below the mark's center the headline starts.
pub(super) const CLEARANCE: f32 = 66.;

// How much of the way up may be left when a step comes in.
const NEARLY: f32 = 16.;

// Below the window's top, once it has made room for a step.
pub(super) fn raised(window_height: Pixels) -> f32 {
    92. + 70. * ((window_height.as_f32() - 420.) / 500.).clamp(0., 1.)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Target {
    // From the middle of the window to above a step.
    pub lift: f32,
    // The left half stands for the agent, the right one for the project.
    pub halves: [f32; 2],
    // To finish with, instead of at the pace of a stroke.
    pub quick: bool,
}

#[derive(Default)]
pub(super) struct Mark {
    lift: SpringState,
    halves: [SpringState; 2],
    // The frame before, while it moves.
    last: Option<Instant>,
}

impl Mark {
    pub fn at(target: Target) -> Self {
        let still = |position| SpringState {
            position,
            velocity: 0.,
        };
        Self {
            lift: still(target.lift),
            halves: target.halves.map(still),
            last: None,
        }
    }

    // Moves on by a frame. Whether it has arrived.
    pub fn step(&mut self, target: Target, window: &Window, cx: &App) -> bool {
        if cx.reduce_motion() {
            *self = Self::at(target);
            return true;
        }
        let now = Instant::now();
        let elapsed = (self.last).map_or(Duration::ZERO, |last| now.duration_since(last));
        let arrived = self.advance(target, elapsed.min(MAX_STEP));
        self.last = (!arrived).then_some(now);
        if !arrived {
            window.request_animation_frame();
        }
        arrived
    }

    fn advance(&mut self, target: Target, elapsed: Duration) -> bool {
        let move_to = |state: &mut SpringState, target: f32, spring: SpringConfig| {
            *state = spring.step(*state, target, elapsed.as_secs_f32());
            let arrived = spring.is_settled(*state, target, SETTLED);
            if arrived {
                *state = SpringState {
                    position: target,
                    velocity: 0.,
                };
            }
            arrived
        };
        let draw = if target.quick { MOVE } else { DRAW };
        let [left, right] = &mut self.halves;
        [
            move_to(&mut self.lift, target.lift, MOVE),
            move_to(left, target.halves[0], draw),
            move_to(right, target.halves[1], draw),
        ]
        .iter()
        .all(|arrived| *arrived)
    }

    // A step that came in earlier would have the mark pass over it.
    pub fn made_room(&self, window_height: Pixels) -> bool {
        let way = window_height.as_f32() / 2. - raised(window_height);
        (1. - self.lift.position) * way < NEARLY
    }

    pub fn draw(&self, color: Hsla) -> impl IntoElement + use<> {
        let lift = self.lift.position;
        let halves = self.halves.map(|half| half.position);
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let mut mark = still_mark(bounds);
                let raised = bounds.top() + px(raised(bounds.size.height));
                mark.center.y += (raised - mark.center.y) * lift;
                mark.paint_halves(halves, color, window);
            },
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_makes_room_before_a_step_comes_in() {
        for height in [420., 800., 1400.] {
            let height = px(height);
            let mut mark = Mark::at(Target {
                lift: 0.,
                halves: [1., 1.],
                quick: false,
            });
            let step = Target {
                lift: 1.,
                halves: [1., 0.],
                quick: false,
            };
            assert!(!mark.made_room(height));
            let frames = (1..200).find(|_| {
                mark.advance(step, Duration::from_millis(16));
                mark.made_room(height)
            });
            assert!(frames.is_some_and(|frames| frames < 32), "{frames:?}");
            let left = (1. - mark.lift.position) * (height.as_f32() / 2. - raised(height));
            assert!(left < NEARLY);
        }
    }

    #[test]
    fn it_comes_to_rest_exactly_where_the_app_unfolds_from() {
        let mut mark = Mark::at(Target {
            lift: 1.,
            halves: [1., 0.],
            quick: false,
        });
        let rest = Target {
            lift: 0.,
            halves: [1., 1.],
            quick: true,
        };
        assert!(!mark.advance(rest, Duration::ZERO));
        let frames = (1..200).find(|_| mark.advance(rest, Duration::from_millis(16)));
        assert!(frames.is_some_and(|frames| frames < 70), "{frames:?}");
        assert_eq!(mark.lift.position, 0.);
        assert_eq!(mark.halves.map(|half| half.position), [1., 1.]);
    }
}
