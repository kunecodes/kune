use std::time::Duration;

use gpui::{
    Animation, AnimationExt, App, ElementId, HighlightStyle, Hsla, IntoElement, ParentElement,
    RenderOnce, SharedString, StyledText, Styled, Window, div,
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
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let base = self.color.hsla(cx);
        let highlight = self.highlight.hsla(cx);
        let chars: Vec<_> = (self.text.char_indices())
            .map(|(start, c)| start..start + c.len_utf8())
            .collect();
        let span = chars.len() as f32 + 2. * BAND;
        let animation = Animation::new(PERIOD)
            .repeat_synced()
            .with_max_fps(MAX_FPS);
        div()
            .flex_none()
            .whitespace_nowrap()
            .text_size(self.size.px())
            .text_color(base)
            .child(StyledText::new(self.text).with_animation(
                self.id,
                animation,
                move |text, delta| {
                    let center = delta * span - BAND;
                    let highlights = chars.iter().enumerate().filter_map(|(ix, range)| {
                        let distance = (ix as f32 + 0.5 - center).abs();
                        let t = (1. - distance / BAND).clamp(0., 1.);
                        (t > 0.).then(|| {
                            let color = mix(base, highlight, t * t * (3. - 2. * t));
                            let style = HighlightStyle {
                                color: Some(color),
                                ..HighlightStyle::default()
                            };
                            (range.clone(), style)
                        })
                    });
                    text.with_highlights(highlights.collect::<Vec<_>>())
                },
            ))
    }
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
