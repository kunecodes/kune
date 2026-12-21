use gpui::{
    AnyElement, App, Empty, FontWeight, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, Styled, Window, div, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{Color, Divider, Icon, IconName, IconSize, Text, TextSize};

const RADIUS: Pixels = px(12.);
const PADDING_X: Pixels = px(12.);
const GAP: Pixels = px(8.);
const ICON: Pixels = px(14.);

#[derive(IntoElement)]
pub struct Shelf {
    inset: Pixels,
    tuck: Pixels,
    joined: bool,
    items: Vec<AnyElement>,
}

impl Shelf {
    pub fn new() -> Self {
        Self {
            inset: px(12.),
            tuck: px(0.),
            joined: false,
            items: Vec::new(),
        }
    }

    pub fn inset(mut self, inset: Pixels) -> Self {
        self.inset = inset;
        self
    }

    pub fn tuck(mut self, tuck: Pixels) -> Self {
        self.tuck = tuck;
        self
    }

    // Sits right under another shelf, so its top is a divider instead of rounded corners.
    pub fn joined(mut self, joined: bool) -> Self {
        self.joined = joined;
        self
    }
}

impl Default for Shelf {
    fn default() -> Self {
        Self::new()
    }
}

impl ParentElement for Shelf {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.items.extend(elements);
    }
}

impl RenderOnce for Shelf {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.items.is_empty() {
            return Empty.into_any_element();
        }
        let colors = &cx.theme().colors;
        let mut column = div().flex().flex_col();
        for (ix, item) in self.items.into_iter().enumerate() {
            if ix > 0 {
                column = column.child(Divider::horizontal());
            }
            column = column.child(item);
        }
        // The tucked part runs on behind whatever is drawn after the shelf, so its sides
        // meet that element's rounded corners without a gap.
        div()
            .mx(self.inset)
            .mb(-self.tuck)
            .pb(self.tuck)
            .when(!self.joined, |this| this.rounded_t(RADIUS))
            .bg(colors.bg)
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(colors.border)
            .child(column)
            .into_any_element()
    }
}

enum Mark {
    Icon(IconName),
    Element(AnyElement),
}

#[derive(IntoElement)]
pub struct ShelfItem {
    mark: Mark,
    icon_color: Color,
    title: SharedString,
    end: Option<AnyElement>,
    body: Vec<AnyElement>,
    actions: Vec<AnyElement>,
}

impl ShelfItem {
    pub fn new(icon: IconName, title: impl Into<SharedString>) -> Self {
        Self::build(Mark::Icon(icon), title)
    }

    // With something as big as an icon in its place.
    pub fn with_mark(mark: impl IntoElement, title: impl Into<SharedString>) -> Self {
        Self::build(Mark::Element(mark.into_any_element()), title)
    }

    fn build(mark: Mark, title: impl Into<SharedString>) -> Self {
        Self {
            mark,
            icon_color: Color::Muted,
            title: title.into(),
            end: None,
            body: Vec::new(),
            actions: Vec::new(),
        }
    }

    pub fn icon_color(mut self, color: Color) -> Self {
        self.icon_color = color;
        self
    }

    pub fn end(mut self, end: impl IntoElement) -> Self {
        self.end = Some(end.into_any_element());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl ParentElement for ShelfItem {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for ShelfItem {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let mark = match self.mark {
            Mark::Icon(icon) => Icon::new(icon)
                .icon_size(IconSize::Small)
                .color(self.icon_color)
                .into_any_element(),
            Mark::Element(mark) => mark,
        };
        let card = !self.body.is_empty() || !self.actions.is_empty();
        let header = div()
            .flex()
            .items_center()
            .gap(GAP)
            .child(mark)
            .child(
                div().flex_1().min_w_0().child(
                    Text::new(self.title)
                        .size(TextSize::Small)
                        .weight(FontWeight::MEDIUM)
                        .truncate(true),
                ),
            )
            .children(self.end);
        let body = (!self.body.is_empty()).then(|| {
            div()
                .pl(ICON + GAP)
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(self.body)
        });
        let actions = (!self.actions.is_empty()).then(|| {
            div()
                .flex()
                .justify_end()
                .gap(px(6.))
                .children(self.actions)
        });
        div()
            .flex()
            .flex_col()
            .gap(GAP)
            .px(PADDING_X)
            .py(if card { px(10.) } else { px(8.) })
            .child(header)
            .children(body)
            .children(actions)
    }
}
