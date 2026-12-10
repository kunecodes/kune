use gpui::{
    App, InteractiveElement, Interactivity, IntoElement, Pixels, RenderOnce, StyleRefinement,
    Styled, Svg, Window, px, svg,
};
use theme::ActiveTheme;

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

/// An icon from `assets/icons`, tinted with `text_color` (theme `text` if unset).
#[derive(IntoElement)]
pub struct Icon {
    svg: Svg,
}

impl Icon {
    pub fn new(name: IconName) -> Self {
        Self {
            svg: svg()
                .path(name.path())
                .flex_none()
                .size(IconSize::default().px()),
        }
    }

    pub fn icon_size(mut self, size: IconSize) -> Self {
        self.svg = self.svg.size(size.px());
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
            self.svg = self.svg.text_color(cx.theme().colors.text);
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
