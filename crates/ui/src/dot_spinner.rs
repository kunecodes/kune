use std::{f32::consts::PI, time::Duration};

use gpui::{
    Animation, AnimationExt, App, Bounds, ElementId, Hsla, IntoElement, ParentElement, Pixels,
    RenderOnce, Styled, Window, canvas, div, fill, point, px, size,
};

use crate::Color;

const MAX_FPS: f32 = 30.;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DotSpinnerMode {
    #[default]
    Wave,
    Breathe,
}

impl DotSpinnerMode {
    fn period(self) -> f32 {
        match self {
            DotSpinnerMode::Wave => 1.6,
            DotSpinnerMode::Breathe => 2.4,
        }
    }

    fn opacity(self, row: usize, col: usize, delta: f32) -> f32 {
        let (low, high, delay) = match self {
            DotSpinnerMode::Wave => (0.18, 0.95, (row + col) as f32 * 0.14),
            DotSpinnerMode::Breathe => {
                let corner = row != 1 && col != 1;
                (0.25, 0.75, if corner { 0.25 } else { 0. })
            }
        };
        let phase = (delta - delay / self.period()).rem_euclid(1.);
        let rise = 1. - (2. * phase - 1.).abs();
        low + (high - low) * (0.5 - 0.5 * (PI * rise).cos())
    }
}

#[derive(IntoElement)]
pub struct DotSpinner {
    id: ElementId,
    size: Pixels,
    color: Color,
    mode: DotSpinnerMode,
}

impl DotSpinner {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: px(10.),
            color: Color::Muted,
            mode: DotSpinnerMode::default(),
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

    pub fn mode(mut self, mode: DotSpinnerMode) -> Self {
        self.mode = mode;
        self
    }
}

impl RenderOnce for DotSpinner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.hsla(cx);
        let mode = self.mode;
        let root = div().flex_none().size(self.size);
        if cx.reduce_motion() {
            return root.child(grid(color, |_, _| 0.5)).into_any_element();
        }
        let animation = Animation::new(Duration::from_secs_f32(mode.period()))
            .repeat_synced()
            .with_max_fps(MAX_FPS);
        root.with_animation(self.id, animation, move |root, delta| {
            root.child(grid(color, |row, col| mode.opacity(row, col, delta)))
        })
        .into_any_element()
    }
}

// Painted rather than laid out: layout rounds each dot to whole pixels, which makes
// them uneven at most sizes.
fn grid(color: Hsla, opacity: impl Fn(usize, usize) -> f32) -> impl IntoElement {
    let colors: [Hsla; 9] = std::array::from_fn(|ix| color.opacity(opacity(ix / 3, ix % 3)));
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let side = bounds.size.width.min(bounds.size.height);
            let gap = side * 0.15;
            let dot = (side - gap * 2.) / 3.;
            for (ix, color) in colors.into_iter().enumerate() {
                let (row, col) = ((ix / 3) as f32, (ix % 3) as f32);
                let origin = bounds.origin + point((dot + gap) * col, (dot + gap) * row);
                let bounds = Bounds::new(origin, size(dot, dot));
                window.paint_quad(fill(bounds, color).corner_radii(dot / 2.));
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dots_stay_in_range_and_the_wave_moves_across() {
        for mode in [DotSpinnerMode::Wave, DotSpinnerMode::Breathe] {
            for step in 0..=100 {
                let delta = step as f32 / 100.;
                for (row, col) in [(0, 0), (1, 1), (2, 2)] {
                    let opacity = mode.opacity(row, col, delta);
                    assert!((0.17..=0.96).contains(&opacity), "{mode:?} {opacity}");
                }
            }
        }
        let wave = DotSpinnerMode::Wave;
        assert!(wave.opacity(0, 0, 0.5) > wave.opacity(2, 2, 0.5));
    }
}
