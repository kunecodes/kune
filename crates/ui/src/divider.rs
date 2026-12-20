use gpui::{
    AnyElement, App, Div, ElementId, IntoElement, ParentElement, RenderOnce, SharedString,
    StyleRefinement, Styled, Window, div, px,
};
use theme::ActiveTheme;

use crate::{Color, Icon, IconName, IconSize, Shimmer, TextSize};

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

#[derive(IntoElement)]
pub struct LabeledDivider {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    icon_size: IconSize,
    icon_color: Color,
    details: Vec<AnyElement>,
    live: bool,
}

impl LabeledDivider {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            icon_size: IconSize::Small,
            icon_color: Color::Muted,
            details: Vec::new(),
            live: false,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn icon_size(mut self, size: IconSize) -> Self {
        self.icon_size = size;
        self
    }

    pub fn icon_color(mut self, color: Color) -> Self {
        self.icon_color = color;
        self
    }

    pub fn detail(self, detail: impl Into<SharedString>) -> Self {
        self.detail_element(div().child(detail.into()))
    }

    pub fn detail_element(mut self, detail: impl IntoElement) -> Self {
        self.details.push(detail.into_any_element());
        self
    }

    pub fn live(mut self, live: bool) -> Self {
        self.live = live;
        self
    }
}

impl RenderOnce for LabeledDivider {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let (border, muted) = (colors.border, colors.muted);
        let rule = || div().flex_1().min_w_0().h(px(1.)).bg(border);
        let label: AnyElement = match self.live {
            true => Shimmer::new(self.id, self.label)
                .size(TextSize::Small)
                .into_any_element(),
            false => div().flex_none().child(self.label).into_any_element(),
        };
        let details = self.details.into_iter().flat_map(|detail| {
            [
                div().text_color(muted.opacity(0.5)).child("·"),
                div().text_color(muted.opacity(0.7)).child(detail),
            ]
        });
        let middle = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .whitespace_nowrap()
            .children((self.icon).map(|icon| {
                Icon::new(icon)
                    .icon_size(self.icon_size)
                    .color(self.icon_color)
            }))
            .child(label)
            .children(details);
        div()
            .w_full()
            .h(px(26.))
            .flex()
            .items_center()
            .gap(px(10.))
            .text_size(TextSize::Small.px())
            .text_color(muted)
            .child(rule())
            .child(middle)
            .child(rule())
    }
}
