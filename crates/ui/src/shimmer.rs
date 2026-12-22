use std::{sync::Arc, time::Duration};

use gpui::{
    Animation, AnimationExt, App, Bounds, ElementId, Hsla, IntoElement, LineLayout, ParentElement,
    Pixels, RenderOnce, ShapedGlyph, SharedString, Styled, TextRun, TruncateFrom, Window, canvas,
    div, point, prelude::FluentBuilder, px,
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
    truncate: bool,
}

impl Shimmer {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            size: TextSize::default(),
            color: Color::Muted,
            highlight: Color::Default,
            truncate: false,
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

    /// Ends it with "…" when it doesn't fit. Its parent has to limit its width.
    pub fn truncate(mut self, truncate: bool) -> Self {
        self.truncate = truncate;
        self
    }
}

impl RenderOnce for Shimmer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let base = self.color.hsla(cx);
        let highlight = self.highlight.hsla(cx);
        let starts: Arc<[usize]> = self.text.char_indices().map(|(start, _)| start).collect();
        let line = Line::new(self.text, self.size, window);
        let animation = Animation::new(PERIOD).repeat_synced().with_max_fps(MAX_FPS);
        div()
            .w(line.width)
            .h(line.height)
            .map(|this| match self.truncate {
                true => this.max_w_full(),
                false => this.flex_none(),
            })
            .with_animation(self.id, animation, move |root, delta| {
                let (line, starts) = (line.clone(), starts.clone());
                root.child(
                    canvas(
                        move |bounds, window, _| line.fit(bounds.size.width, window),
                        move |bounds, line, window, _| {
                            let shown = starts.partition_point(|start| *start < line.len);
                            let center = delta * (shown as f32 + 2. * BAND) - BAND;
                            paint_line(&line, bounds, window, |glyph| {
                                let ix = starts.partition_point(|start| *start <= glyph.index);
                                let away = (ix as f32 - 0.5 - center).abs();
                                mix(base, highlight, smooth(1. - away / BAND))
                            })
                        },
                    )
                    .size_full(),
                )
            })
    }
}

// A line of text to paint glyph by glyph. It's shaped in one run: GPUI splits runs where the
// color changes, which loses the kerning there, so coloring the text itself moves its letters.
#[derive(Clone)]
pub(crate) struct Line {
    text: SharedString,
    run: TextRun,
    font_size: Pixels,
    pub width: Pixels,
    pub height: Pixels,
}

impl Line {
    pub fn new(text: SharedString, size: TextSize, window: &Window) -> Self {
        let font_size = size.px();
        let style = window.text_style();
        let height = (style.line_height).to_pixels(font_size.into(), window.rem_size());
        let run = style.to_run(text.len());
        let line = (window.text_system()).layout_line(
            text.clone(),
            font_size,
            std::slice::from_ref(&run),
            None,
        );
        Self {
            text,
            run,
            font_size,
            width: line.width.ceil(),
            height: window.pixel_snap(height),
        }
    }

    // Cut off like `Text::truncate` does it.
    pub fn fit(&self, room: Pixels, window: &Window) -> Arc<LineLayout> {
        let text_system = window.text_system();
        let runs = std::slice::from_ref(&self.run);
        let whole = text_system.layout_line(self.text.clone(), self.font_size, runs, None);
        if whole.width <= room {
            return whole;
        }
        let mut wrapper = text_system.line_wrapper(self.run.font.clone(), self.font_size);
        let (text, runs) =
            wrapper.truncate_line(self.text.clone(), room, "…", runs, TruncateFrom::End);
        text_system.layout_line(text, self.font_size, &runs, None)
    }
}

pub(crate) fn paint_line(
    line: &LineLayout,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    color: impl Fn(&ShapedGlyph) -> Hsla,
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
                        let color = color(glyph);
                        window.paint_glyph(at, run.font_id, glyph.id, line.font_size, color)
                    }
                };
            }
        }
    });
}

pub(crate) fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub(crate) fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Hsla {
        h: lerp(from.h, to.h),
        s: lerp(from.s, to.s),
        l: lerp(from.l, to.l),
        a: lerp(from.a, to.a),
    }
}
