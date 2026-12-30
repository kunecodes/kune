use std::{
    f32::consts::{PI, TAU},
    time::Duration,
};

use gpui::{
    Animation, AnimationExt, App, ElementId, Hsla, IntoElement, ParentElement, PathBuilder, Pixels,
    Point, RenderOnce, Styled, Window, canvas, div, point, px,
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
    pub const PERIOD: f32 = 2.4;
    // How far into `Working`'s round the mark is whole.
    pub const WHOLE: f32 = 0.42;

    pub fn frame(self, delta: f32) -> MarkFrame {
        match self {
            MarkSpinnerMode::Working => {
                let drawn = ease(delta / Self::WHOLE) / 2.;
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
                MarkFrame {
                    track: TRACK_OPACITY,
                    spans,
                    opacity: fade_in * fade_out,
                }
            }
            MarkSpinnerMode::Waiting => MarkFrame {
                track: 0.,
                spans: APART,
                opacity: 0.35 + 0.6 * (0.5 - 0.5 * (TAU * delta).cos()),
            },
        }
    }

    pub fn still(self) -> MarkFrame {
        MarkFrame {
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
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct MarkFrame {
    pub track: f32,
    pub spans: [(f32, f32); 2],
    pub opacity: f32,
}

impl MarkFrame {
    pub const WHOLE: Self = Self {
        track: 0.,
        spans: [(0., 1.), (0., 0.)],
        opacity: 1.,
    };

    pub fn closing(self, closed: f32) -> Self {
        if closed >= 1. {
            return Self::WHOLE;
        }
        let left = 1. - closed;
        let spans = match self.spans {
            [(from, to), (_, 0.)] => [(from * left, 1. - (1. - to) * left), (0., 0.)],
            [(_, left_end), (right_start, _)] => [
                (0., 0.5 - (0.5 - left_end) * left),
                (0.5 + (right_start - 0.5) * left, 1.),
            ],
        };
        Self {
            track: self.track * left,
            spans,
            opacity: 1. - (1. - self.opacity) * left,
        }
    }

    pub fn breaking(broken: f32) -> Self {
        let [(_, left_end), (right_start, _)] = APART;
        let gap = |end: f32| 0.5 + (end - 0.5) * broken;
        Self {
            spans: match broken > 0. {
                true => [(0., gap(left_end)), (gap(right_start), 1.)],
                false => Self::WHOLE.spans,
            },
            ..Self::WHOLE
        }
    }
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
        let animation = Animation::new(Duration::from_secs_f32(MarkSpinnerMode::PERIOD))
            .repeat_synced()
            .with_max_fps(MAX_FPS);
        root.with_animation(self.id, animation, move |root, delta| {
            root.child(mark(color, mode.frame(delta)))
        })
        .into_any_element()
    }
}

fn meeting(left: f32, right: f32) -> MarkFrame {
    let (left, right) = (left.clamp(0., 1.) / 2., right.clamp(0., 1.) / 2.);
    MarkFrame {
        track: TRACK_OPACITY,
        // One stroke once joined, as in `MarkSpinnerMode::frame`, and a little before: a spring
        // is slow to close the last bit, which shows as a seam.
        spans: match left + right > 0.994 {
            true => [(0., 1.), (0., 0.)],
            false => [(0., left), (1. - right, 1.)],
        },
        opacity: 1.,
    }
}

fn mark(color: Hsla, frame: MarkFrame) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let line = MarkLine::sized(bounds.center(), bounds.size.width);
            paint_frame(&line, frame, color, window);
        },
    )
    .size_full()
}

fn paint_frame(line: &MarkLine, frame: MarkFrame, color: Hsla, window: &mut Window) {
    if frame.track > 0. {
        line.paint((0., 1.), color.opacity(frame.track), window);
    }
    for span in frame.spans {
        line.paint(span, color.opacity(frame.opacity), window);
    }
}

// The mark's line at any place and size, to draw it in motion with something else.
#[derive(Clone, Copy, Debug)]
pub struct MarkLine {
    pub center: Point<Pixels>,
    // Of one unit in `assets/logo/logo.svg`.
    pub scale: Pixels,
}

impl MarkLine {
    pub fn sized(center: Point<Pixels>, size: Pixels) -> Self {
        Self {
            center,
            scale: size / WIDTH,
        }
    }

    pub fn paint_frame(&self, frame: MarkFrame, color: Hsla, window: &mut Window) {
        paint_frame(self, frame, color, window);
    }

    // Where the straight ends turn into the arcs, as a fraction of the line.
    pub const LEG: f32 = LEG / LENGTH;

    pub fn stroke(&self) -> Pixels {
        self.scale * STROKE
    }

    // From the logo's own coordinates.
    pub fn place(&self, (x, y): (f32, f32)) -> Point<Pixels> {
        point(
            self.center.x + self.scale * (x - CENTER.0),
            self.center.y + self.scale * (y - CENTER.1),
        )
    }

    pub fn at(&self, fraction: f32) -> Point<Pixels> {
        self.place(locate(fraction * LENGTH))
    }

    pub fn paint(&self, span: (f32, f32), color: Hsla, window: &mut Window) {
        paint_line(self, span, color, window);
    }

    // Two strokes that grow from the ends and meet in the middle, each from 0 to 1, over a
    // faint whole mark.
    pub fn paint_halves(&self, [left, right]: [f32; 2], color: Hsla, window: &mut Window) {
        paint_frame(self, meeting(left, right), color, window);
    }
}

fn paint_line(line: &MarkLine, (from, to): (f32, f32), color: Hsla, window: &mut Window) {
    if to - from < 0.001 {
        return;
    }
    let scale = line.scale;
    let at = |point| line.place(point);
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
