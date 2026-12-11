use gpui::{
    App, InteractiveElement, Interactivity, IntoElement, Pixels, RenderOnce, StyleRefinement,
    Styled, Svg, TimedTransformation, Transformation, Window, px, svg,
};

use crate::Color;

include!(concat!(env!("OUT_DIR"), "/icon_name.rs"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconSize {
    XSmall,
    Small,
    #[default]
    Medium,
    Large,
}

impl IconSize {
    pub fn px(self) -> Pixels {
        match self {
            IconSize::XSmall => px(12.),
            IconSize::Small => px(14.),
            IconSize::Medium => px(16.),
            IconSize::Large => px(20.),
        }
    }
}

/// An icon from `assets/icons`, tinted with `color` unless `text_color` is set.
#[derive(IntoElement)]
pub struct Icon {
    svg: Svg,
    color: Color,
}

impl Icon {
    pub fn new(name: IconName) -> Self {
        Self {
            svg: svg()
                .path(name.path())
                .flex_none()
                .size(IconSize::default().px()),
            color: Color::default(),
        }
    }

    pub fn icon_size(mut self, size: IconSize) -> Self {
        self.svg = self.svg.size(size.px());
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// Rotates or scales the drawn icon around its centre; layout and hit testing are unchanged.
    pub fn transform(mut self, transformation: Transformation) -> Self {
        self.svg = self.svg.with_transformation(transformation);
        self
    }

    /// Animates the transformation on GPUI's shared clock without re-rendering the view each
    /// frame. Replaces [`Icon::transform`].
    pub fn timed_transform(mut self, transformation: TimedTransformation) -> Self {
        self.svg = self.svg.with_timed_transformation(transformation);
        self
    }
}

impl From<IconName> for Icon {
    fn from(name: IconName) -> Self {
        Self::new(name)
    }
}

impl Styled for Icon {
    fn style(&mut self) -> &mut StyleRefinement {
        self.svg.style()
    }
}

impl InteractiveElement for Icon {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.svg.interactivity()
    }
}

impl RenderOnce for Icon {
    fn render(mut self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        // An svg doesn't inherit its parent's text color and paints nothing without one.
        if self.svg.style().text.color.is_none() {
            self.svg = self.svg.text_color(self.color.hsla(cx));
        }
        self.svg
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use assets::Assets;
    use gpui::AssetSource;

    #[test]
    fn every_icon_name_is_embedded() {
        assert!(!IconName::ALL.is_empty());
        for name in IconName::ALL {
            assert!(
                Assets.load(name.path()).unwrap().is_some(),
                "{name:?} not embedded"
            );
        }
    }

    #[test]
    fn names_map_to_files() {
        assert_eq!(IconName::WindowClose.path(), "icons/window-close.svg");
    }
}
