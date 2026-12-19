use std::{sync::Arc, time::Duration};

use gpui::{
    Animation, AnimationExt, App, Bounds, ElementId, Hsla, IntoElement, LineLayout, ParentElement,
    Pixels, RenderOnce, SharedString, Styled, Window, canvas, div, point, px,
};

use crate::{Color, TextSize};

const PERIOD: Duration = Duration::from_millis(1600);
const MAX_FPS: f32 = 30.;
// Half the band's width, in characters.
const BAND: f32 = 4.;

/// Text with a highlight sweeping across it: something still in progress.
#[derive(IntoElement)]
pub struct Shimmer {
    id: ElementId,
    text: SharedString,
    size: TextSize,
    color: Color,
    highlight: Color,
}

impl Shimmer {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            size: TextSize::default(),
            color: Color::Muted,
            highlight: Color::Default,
        }
    }

    pub fn size(mut self, size: TextSize) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub fn highlight(mut self, highlight: Color) -> Self {
        self.highlight = highlight;
        self
    }
}

impl RenderOnce for Shimmer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let base = self.color.hsla(cx);
        let highlight = self.highlight.hsla(cx);
        let font_size = self.size.px();
        let style = window.text_style();
        let line_height = (style.line_height).to_pixels(font_size.into(), window.rem_size());
        let line_height = window.pixel_snap(line_height);
        // Shaped once, in one run: GPUI splits runs where the color changes, which loses the
        // kerning there, so coloring the text itself moves its letters as the band passes.
        let run = style.to_run(self.text.len());
        let line = (window.text_system()).layout_line(self.text.clone(), font_size, &[run], None);
        let starts: Arc<[usize]> = self.text.char_indices().map(|(start, _)| start).collect();
        let span = starts.len() as f32 + 2. * BAND;
        let animation = Animation::new(PERIOD).repeat_synced().with_max_fps(MAX_FPS);
        div()
            .flex_none()
            .w(line.width.ceil())
            .h(line_height)
            .with_animation(self.id, animation, move |root, delta| {
                let center = delta * span - BAND;
                let (line, starts) = (line.clone(), starts.clone());
                let color = move |index: usize| {
                    let ix = starts.partition_point(|start| *start <= index) as f32 - 0.5;
                    let t = (1. - (ix - center).abs() / BAND).clamp(0., 1.);
                    mix(base, highlight, t * t * (3. - 2. * t))
                };
                root.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| paint_line(&line, bounds, color, window),
                    )
                    .size_full(),
                )
            })
    }
}

// `color` takes a glyph's byte index in the text.
fn paint_line(
    line: &LineLayout,
    bounds: Bounds<Pixels>,
    color: impl Fn(usize) -> Hsla,
    window: &mut Window,
) {
    let baseline = (bounds.size.height - line.ascent - line.descent) / 2. + line.ascent;
    let origin = bounds.origin + point(px(0.), baseline);
    window.paint_layer(|window| {
        for run in &line.runs {
            for glyph in run.glyphs.iter() {
                let at = origin + glyph.position;
                // A glyph that can't be rasterized is left out.
                let _ = match glyph.is_emoji {
                    true => window.paint_emoji(at, run.font_id, glyph.id, line.font_size),
                    false => {
                        let color = color(glyph.index);
                        window.paint_glyph(at, run.font_id, glyph.id, line.font_size, color)
                    }
                };
            }
        }
    });
}

fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Hsla {
        h: lerp(from.h, to.h),
        s: lerp(from.s, to.s),
        l: lerp(from.l, to.l),
        a: lerp(from.a, to.a),
    }
}
