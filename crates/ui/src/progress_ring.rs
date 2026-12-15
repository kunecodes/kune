use std::f32::consts::TAU;

use gpui::{
    App, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Point, RenderOnce, Styled, Window,
    canvas, div, point, px,
};
use theme::ActiveTheme;

use crate::Color;

// Shown at least this much while above zero, so a sliver of progress is still visible.
const MIN_SWEEP: f32 = 0.03;

#[derive(IntoElement)]
pub struct ProgressRing {
    fraction: f32,
    size: Pixels,
    stroke: Pixels,
    color: Color,
}

impl ProgressRing {
    pub fn new(fraction: f32) -> Self {
        Self {
            fraction: fraction.clamp(0., 1.),
            size: px(14.),
            stroke: px(2.),
            color: Color::Muted,
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn stroke(mut self, stroke: Pixels) -> Self {
        self.stroke = stroke;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }
}

impl RenderOnce for ProgressRing {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let track = colors.muted.opacity(0.25);
        let fill = self.color.hsla(cx);
        let (fraction, stroke) = (self.fraction, self.stroke);
        div().flex_none().size(self.size).child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let center = bounds.center();
                    let radius = (bounds.size.width.min(bounds.size.height) - stroke) / 2.;
                    paint_arc(center, radius, stroke, 1., track, window);
                    if fraction > 0. {
                        paint_arc(
                            center,
                            radius,
                            stroke,
                            fraction.max(MIN_SWEEP),
                            fill,
                            window,
                        );
                    }
                },
            )
            .size_full(),
        )
    }
}

// Clockwise from 12 o'clock.
fn paint_arc(
    center: Point<Pixels>,
    radius: Pixels,
    stroke: Pixels,
    fraction: f32,
    color: Hsla,
    window: &mut Window,
) {
    let at = |turn: f32| {
        let angle = turn * TAU;
        point(
            center.x + radius * angle.sin(),
            center.y - radius * angle.cos(),
        )
    };
    let radii = point(radius, radius);
    let mut path = PathBuilder::stroke(stroke);
    path.move_to(at(0.));
    // An arc can't end where it starts, so a full ring is two halves.
    if fraction >= 1. {
        path.arc_to(radii, px(0.), false, true, at(0.5));
        path.arc_to(radii, px(0.), false, true, at(0.));
    } else {
        path.arc_to(radii, px(0.), fraction > 0.5, true, at(fraction));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
