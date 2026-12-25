use std::time::{Duration, Instant};

use gpui::{Pixels, Point, Size, ease_out_quint, point, px};

const GLIDE: Duration = Duration::from_millis(180);
const MIN_ZOOM: f32 = 0.25;
// How far in: this many times the fitted size, or its own pixels this big, whichever is more.
const MAX_ZOOM: f32 = 8.;
const MAX_PIXEL: f32 = 4.;
// What GPUI draws an SVG at most, a side; and 96 MB of picture in all.
const MAX_RASTER_SIDE: f32 = 8192.;
const MAX_RASTER_PIXELS: f32 = 24e6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    // 1 is fitted to the window.
    pub zoom: f32,
    // Of the picture's centre from the window's.
    pub offset: Point<Pixels>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: 1.,
            offset: Point::default(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    pub fitted: Size<Pixels>,
    pub center: Point<Pixels>,
    area: Size<Pixels>,
    max: f32,
}

impl Frame {
    // As big as fits in `area`, never past its own size.
    pub fn new(viewport: Size<Pixels>, area: Size<Pixels>, natural: Size<f32>) -> Self {
        let fit = (area.width / px(natural.width))
            .min(area.height / px(natural.height))
            .min(1.);
        Self {
            fitted: natural.map(|side| px(side * fit)),
            center: point(viewport.width / 2., viewport.height / 2.),
            area,
            max: MAX_ZOOM.max(MAX_PIXEL / fit),
        }
    }

    // Moves no further than the picture's edges reaching the area's.
    pub fn clamp(&self, view: View) -> View {
        let zoom = view.zoom.clamp(MIN_ZOOM, self.max);
        let within = |offset: Pixels, fitted: Pixels, area: Pixels| {
            let room = ((fitted * zoom - area) / 2.).max(px(0.));
            offset.clamp(-room, room)
        };
        View {
            zoom,
            offset: point(
                within(view.offset.x, self.fitted.width, self.area.width),
                within(view.offset.y, self.fitted.height, self.area.height),
            ),
        }
    }

    // What's under `at` stays there. Going past fitted, in or out, stops there first.
    pub fn zoom(&self, view: View, by: f32, at: Point<Pixels>) -> View {
        let view = self.clamp(view);
        let mut zoom = (view.zoom * by).clamp(MIN_ZOOM, self.max);
        if (view.zoom - 1.) * (zoom - 1.) < 0. || (zoom - 1.).abs() < 0.001 {
            zoom = 1.;
        }
        let ratio = zoom / view.zoom;
        let keep = |at: Pixels, offset: Pixels| at - (at - offset) * ratio;
        let at = at - self.center;
        self.clamp(View {
            zoom,
            offset: point(keep(at.x, view.offset.x), keep(at.y, view.offset.y)),
        })
    }

    pub fn pan(&self, view: View, by: Point<Pixels>) -> View {
        self.clamp(View {
            offset: view.offset + by,
            ..view
        })
    }
}

#[derive(Default)]
pub(super) struct Zoom {
    from: View,
    to: View,
    since: Option<Instant>,
}

impl Zoom {
    pub fn target(&self) -> View {
        self.to
    }

    pub fn glide(&mut self, to: View, now: Instant) {
        if to != self.to {
            self.from = self.at(now);
            self.to = to;
            self.since = Some(now);
        }
    }

    pub fn jump(&mut self, to: View) {
        self.to = to;
        self.since = None;
    }

    pub fn moving(&self, now: Instant) -> bool {
        (self.since).is_some_and(|since| now.duration_since(since) < GLIDE)
    }

    // Zoom and offset move in step, which keeps what's under the pointer there on the way too.
    pub fn at(&self, now: Instant) -> View {
        let Some(since) = self.since.filter(|_| self.moving(now)) else {
            return self.to;
        };
        let t = now.duration_since(since).as_secs_f32() / GLIDE.as_secs_f32();
        let t = ease_out_quint()(t);
        let (from, to) = (self.from, self.to);
        View {
            zoom: from.zoom + (to.zoom - from.zoom) * t,
            offset: from.offset + (to.offset - from.offset) * t,
        }
    }
}

// How many times bigger than `natural` to draw an SVG shown `needed` times bigger. In doublings,
// so that it isn't drawn anew at every step.
pub(super) fn raster_scale(natural: Size<f32>, needed: f32) -> f32 {
    if needed <= 1.05 {
        return 1.;
    }
    let (width, height) = (natural.width, natural.height);
    let limit = (MAX_RASTER_SIDE / width)
        .min(MAX_RASTER_SIDE / height)
        .min((MAX_RASTER_PIXELS / (width * height)).sqrt());
    let scale = needed.log2().ceil().exp2().min(limit);
    if scale < 1.1 { 1. } else { scale }
}
