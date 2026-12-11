use gpui::{App, Div, IntoElement, RenderOnce, StyleRefinement, Styled, Window, div, px};
use theme::ActiveTheme;

/// A 1px line in the theme's `border` color that spans its parent.
#[derive(IntoElement)]
pub struct Divider {
    base: Div,
}

impl Divider {
    pub fn horizontal() -> Self {
        Self {
            base: div().flex_none().w_full().h(px(1.)),
        }
    }

    pub fn vertical() -> Self {
        Self {
            base: div().flex_none().h_full().w(px(1.)),
        }
    }
}

impl Styled for Divider {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Divider {
    fn render(mut self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.base.style().background.is_none() {
            self.base = self.base.bg(cx.theme().colors.border);
        }
        self.base
    }
}
