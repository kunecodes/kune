use std::sync::{Arc, LazyLock};

use gpui::{
    App, FontFeatures, FontWeight, IntoElement, ParentElement, Pixels, RenderOnce, SharedString,
    Styled, Window, div, prelude::FluentBuilder, px,
};

use crate::Color;

pub const SANS: &str = "Geist";
pub const MONOSPACE: &str = "Geist Mono";

// GPUI gives DirectWrite a feature list without `kern`, which turns kerning off.
static KERNING: LazyLock<FontFeatures> =
    LazyLock::new(|| FontFeatures(Arc::new(vec![("kern".into(), 1)])));

pub trait SansFont: Styled {
    fn sans(self) -> Self {
        self.font_family(SANS).font_features(KERNING.clone())
    }
}

impl<T: Styled> SansFont for T {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextSize {
    XSmall,
    Small,
    #[default]
    Medium,
    Large,
    XLarge,
}

impl TextSize {
    pub fn px(self) -> Pixels {
        match self {
            TextSize::XSmall => px(11.),
            TextSize::Small => px(12.),
            TextSize::Medium => px(13.),
            TextSize::Large => px(14.),
            TextSize::XLarge => px(20.),
        }
    }
}

#[derive(IntoElement)]
pub struct Text {
    text: SharedString,
    size: TextSize,
    color: Color,
    weight: FontWeight,
    truncate: bool,
    italic: bool,
    strikethrough: bool,
    monospace: bool,
}

impl Text {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            size: TextSize::default(),
            color: Color::default(),
            weight: FontWeight::NORMAL,
            truncate: false,
            italic: false,
            strikethrough: false,
            monospace: false,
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

    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }

    /// Keeps the label on one line and ends it with "…" when it doesn't fit.
    pub fn truncate(mut self, truncate: bool) -> Self {
        self.truncate = truncate;
        self
    }

    pub fn italic(mut self, italic: bool) -> Self {
        self.italic = italic;
        self
    }

    pub fn strikethrough(mut self, strikethrough: bool) -> Self {
        self.strikethrough = strikethrough;
        self
    }

    pub fn monospace(mut self, monospace: bool) -> Self {
        self.monospace = monospace;
        self
    }
}

impl RenderOnce for Text {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .text_size(self.size.px())
            .text_color(self.color.hsla(cx))
            .font_weight(self.weight)
            .when(self.truncate, |this| this.truncate())
            .when(self.italic, |this| this.italic())
            .when(self.strikethrough, |this| this.line_through())
            .when(self.monospace, |this| this.font_family(MONOSPACE))
            .child(self.text)
    }
}
