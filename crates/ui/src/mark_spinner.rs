use std::{
    f32::consts::{PI, TAU},
    time::Duration,
};

use gpui::{
    Animation, AnimationExt, App, Bounds, ElementId, Hsla, IntoElement, ParentElement, PathBuilder,
    Pixels, Point, RenderOnce, Styled, Window, canvas, div, point, px,
};

use crate::Color;

const MAX_FPS: f32 = 30.;

// The mark's centre line, in the units of `assets/logo/logo.svg`: down, under, up, over, down.
// Stroked `STROKE` wide it is the mark exactly. It looks the same turned half a turn.
const CENTER: (f32, f32) = (256., 256.);
const WIDTH: f32 = 396.;
const STROKE: f32 = 60.;
const RADIUS: f32 = 84.;
const ARC: f32 = PI * RADIUS;
const LEG: f32 = 124.;
const MIDDLE: f32 = 24.;
const LENGTH: f32 = 2. * LEG + 2. * ARC + MIDDLE;

const TRACK_OPACITY: f32 = 0.16;
const STILL_OPACITY: f32 = 0.6;
const APART: [(f32, f32); 2] = [(0., 0.41), (0.59, 1.)];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MarkSpinnerMode {
    #[default]
    Working,
    Waiting,
}

impl MarkSpinnerMode {
    fn period(self) -> f32 {
        match self {
            MarkSpinnerMode::Working => 2.4,
            MarkSpinnerMode::Waiting => 2.4,
        }
    }

    fn frame(self, delta: f32) -> Frame {
        match self {
            MarkSpinnerMode::Working => {
                let drawn = ease(delta / 0.42) / 2.;
                let gone = ease((delta - 0.54) / 0.38) / 2.;
                // The strokes end in the middle and start at the ends: without the fades and the
                // rest after `gone`, the next round pops in.
                let fade_in = ease(delta / 0.18);
                let fade_out = 1. - ease((delta - 0.78) / 0.14);
                let spans = match drawn >= 0.5 {
                    // One stroke once joined: two would leave a seam in the middle.
                    true => [(gone, 1. - gone), (0., 0.)],
                    false => [(0., drawn), (1. - drawn, 1.)],
                };
                Frame {
                    track: TRACK_OPACITY,
                    spans,
                    opacity: fade_in * fade_out,
                }
            }
            MarkSpinnerMode::Waiting => Frame {
                track: 0.,
                spans: APART,
                opacity: 0.35 + 0.6 * (0.5 - 0.5 * (TAU * delta).cos()),
            },
        }
    }

    fn still(self) -> Frame {
        Frame {
            track: 0.,
            spans: match self {
                MarkSpinnerMode::Working => [(0., 1.), (0., 0.)],
                MarkSpinnerMode::Waiting => APART,
            },
            opacity: STILL_OPACITY,
        }
    }
}

// What to paint: parts of the line as fractions of its length, over the whole mark as a track.
#[derive(Clone, Copy, Debug)]
struct Frame {
    track: f32,
    spans: [(f32, f32); 2],
    opacity: f32,
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

#[derive(IntoElement)]
pub struct MarkSpinner {
    id: ElementId,
    size: Pixels,
    color: Color,
    mode: MarkSpinnerMode,
}

impl MarkSpinner {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: px(14.),
            color: Color::Muted,
            mode: MarkSpinnerMode::default(),
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub fn mode(mut self, mode: MarkSpinnerMode) -> Self {
        self.mode = mode;
        self
    }
}

impl RenderOnce for MarkSpinner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.hsla(cx);
        let mode = self.mode;
        let root = div().flex_none().size(self.size);
        if cx.reduce_motion() {
            return root.child(mark(color, mode.still())).into_any_element();
        }
        let animation = Animation::new(Duration::from_secs_f32(mode.period()))
            .repeat_synced()
            .with_max_fps(MAX_FPS);
        root.with_animation(self.id, animation, move |root, delta| {
            root.child(mark(color, mode.frame(delta)))
        })
        .into_any_element()
    }
}

fn mark(color: Hsla, frame: Frame) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if frame.track > 0. {
                paint_span(bounds, (0., 1.), color.opacity(frame.track), window);
            }
            for span in frame.spans {
                paint_span(bounds, span, color.opacity(frame.opacity), window);
            }
        },
    )
    .size_full()
}

fn paint_span(bounds: Bounds<Pixels>, (from, to): (f32, f32), color: Hsla, window: &mut Window) {
    if to - from < 0.001 {
        return;
    }
    let scale = bounds.size.width / WIDTH;
    let center = bounds.center();
    let at = |(x, y): (f32, f32)| -> Point<Pixels> {
        point(
            center.x + scale * (x - CENTER.0),
            center.y + scale * (y - CENTER.1),
        )
    };
    let radii = point(scale * RADIUS, scale * RADIUS);
    let mut path = PathBuilder::stroke(scale * STROKE);
    path.move_to(at(locate(from * LENGTH)));
    let mut start = 0.;
    for (length, sweep) in [
        (LEG, None),
        (ARC, Some(false)),
        (MIDDLE, None),
        (ARC, Some(true)),
        (LEG, None),
    ] {
        let end = start + length;
        if from * LENGTH < end && to * LENGTH > start {
            let target = at(locate(end.min(to * LENGTH)));
            match sweep {
                Some(sweep) => path.arc_to(radii, px(0.), false, sweep, target),
                None => path.line_to(target),
            }
        }
        start = end;
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

// The point this far along the centre line.
fn locate(distance: f32) -> (f32, f32) {
    if distance > LENGTH / 2. {
        let (x, y) = locate(LENGTH - distance);
        return (2. * CENTER.0 - x, 2. * CENTER.1 - y);
    }
    if distance <= LEG {
        return (88., 144. + distance);
    }
    let along = distance - LEG;
    if along <= ARC {
        let angle = along / RADIUS;
        return (172. - RADIUS * angle.cos(), 268. + RADIUS * angle.sin());
    }
    (256., 268. - (along - ARC))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    #[test]
    fn the_line_follows_the_logo() {
        for (distance, expected) in [
            (0., (88., 144.)),
            (LEG, (88., 268.)),
            (LEG + ARC / 2., (172., 352.)),
            (LEG + ARC, (256., 268.)),
            (LENGTH / 2., CENTER),
            (LEG + ARC + MIDDLE, (256., 244.)),
            (LEG + ARC * 1.5 + MIDDLE, (340., 160.)),
            (LENGTH - LEG, (424., 244.)),
            (LENGTH, (424., 368.)),
        ] {
            let found = locate(distance);
            assert!(close(found, expected), "{distance}: {found:?}");
        }
    }

    #[test]
    fn working_joins_and_waiting_stays_apart() {
        let working = MarkSpinnerMode::Working;
        assert_eq!(working.frame(0.5).spans[0], (0., 1.));
        let [first, second] = working.frame(0.2).spans;
        assert!(first.1 > 0. && first.1 < second.0 && second.0 < 1.);
        assert_eq!(working.frame(0.5).opacity, 1.);
        for rest in [0., 0.93, 0.999] {
            let frame = working.frame(rest);
            assert!(frame.opacity < 0.01, "{rest}");
            assert!(frame.spans.iter().all(|(from, to)| to - from < 0.01));
        }

        for step in 0..=100 {
            let delta = step as f32 / 100.;
            for mode in [working, MarkSpinnerMode::Waiting] {
                let frame = mode.frame(delta);
                assert!((0. ..=1.).contains(&frame.opacity));
                for (from, to) in frame.spans {
                    assert!(0. <= from && from <= to && to <= 1., "{mode:?} {delta}");
                }
            }
            assert_eq!(MarkSpinnerMode::Waiting.frame(delta).spans, APART);
        }
    }
}
