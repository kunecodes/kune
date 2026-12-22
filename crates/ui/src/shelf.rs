use std::{f32::consts::PI, time::Duration};

use gpui::{
    AnyElement, App, ClickEvent, ElementId, Empty, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Transformation, Window, div, prelude::FluentBuilder, px, radians,
};
use theme::ActiveTheme;

use crate::{
    AnimatedHeight, Color, Divider, Icon, IconName, IconSize, Text, TextSize, inert, keep_press,
};

// Everything on the shelf that changes its height takes this long, so what moves together stays
// together. With `ease_out_cubic`.
pub const SHELF_MOTION: Duration = Duration::from_millis(220);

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

    // One that comes and goes, with how much of it shows (see `Rows`). It slides out from behind
    // what's under it.
    pub fn row(
        mut self,
        id: impl Into<ElementId>,
        shown: f32,
        leaving: bool,
        item: impl IntoElement,
    ) -> Self {
        let row = div()
            .child(Divider::horizontal())
            .child(div().opacity(shown).child(item));
        (self.items).push(inert(AnimatedHeight::shown(id, shown, row), leaving));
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
        let rows = (elements.into_iter()).map(|item| {
            div()
                .child(Divider::horizontal())
                .child(item)
                .into_any_element()
        });
        self.items.extend(rows);
    }
}

impl RenderOnce for Shelf {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.items.is_empty() {
            return Empty.into_any_element();
        }
        let colors = &cx.theme().colors;
        // Each has its divider above it. The first one's is cut off under the shelf's own edge,
        // whichever is first while they come and go.
        let column = div()
            .flex_none()
            .overflow_hidden()
            .child(div().mt(px(-1.)).flex().flex_col().children(self.items));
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

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

struct Fold {
    id: &'static str,
    shown: f32,
    on_toggle: ClickHandler,
}

#[derive(IntoElement)]
pub struct ShelfItem {
    mark: Mark,
    icon_color: Color,
    title: SharedString,
    detail: Option<SharedString>,
    end: Option<AnyElement>,
    body: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    fold: Option<Fold>,
    opacity: f32,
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
            detail: None,
            end: None,
            body: Vec::new(),
            actions: Vec::new(),
            fold: None,
            opacity: 1.,
        }
    }

    pub fn icon_color(mut self, color: Color) -> Self {
        self.icon_color = color;
        self
    }

    // After a short title, as much of it as fits.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn end(mut self, end: impl IntoElement) -> Self {
        self.end = Some(end.into_any_element());
        self
    }

    // Everything on it but its mark, for when it takes over from another item.
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    // Its row opens and closes it; `shown` is how much of the body does. The body then goes
    // under a divider, as wide as the row. Leave it out while closed, but not on the frame it
    // starts to open: its height is measured then.
    pub fn fold(
        mut self,
        id: &'static str,
        shown: f32,
        on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.fold = Some(Fold {
            id,
            shown,
            on_toggle: Box::new(on_toggle),
        });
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
        let opacity = self.opacity;
        let header = div()
            .flex()
            .items_center()
            .gap(GAP)
            .child(mark)
            .child(
                div()
                    .min_w_0()
                    .map(|title| match self.detail {
                        Some(_) => title.flex_none(),
                        None => title.flex_1(),
                    })
                    .opacity(opacity)
                    .child(
                        Text::new(self.title)
                            .size(TextSize::Small)
                            .weight(FontWeight::MEDIUM)
                            .truncate(true),
                    ),
            )
            .children(self.detail.map(|detail| {
                div().flex_1().min_w_0().opacity(opacity).child(
                    Text::new(detail)
                        .size(TextSize::Small)
                        .color(Color::Muted)
                        .truncate(true),
                )
            }))
            .children(self.end);
        if let Some(Fold {
            id,
            shown,
            on_toggle,
        }) = self.fold
        {
            let chevron = Icon::new(IconName::ChevronDown)
                .icon_size(IconSize::XSmall)
                .color(Color::Muted)
                .transform(Transformation::rotate(radians(PI * shown)));
            let header = keep_press(header.id(id))
                .debug_selector(|| id.into())
                .px(PADDING_X)
                .py(px(8.))
                .cursor_pointer()
                .on_click(on_toggle)
                .child(chevron);
            let body = (!self.body.is_empty()).then(|| {
                let body = div()
                    .flex()
                    .flex_col()
                    .opacity(shown)
                    .child(Divider::horizontal())
                    .children(self.body);
                AnimatedHeight::shown("shelf-item-fold", shown, body)
            });
            return div().flex().flex_col().child(header).children(body);
        }
        let body = (!self.body.is_empty()).then(|| {
            div()
                .pt(GAP)
                .pl(ICON + GAP)
                .opacity(opacity)
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(self.body)
        });
        let actions = (!self.actions.is_empty()).then(|| {
            div()
                .pt(GAP)
                .opacity(opacity)
                .flex()
                .justify_end()
                .gap(px(6.))
                .children(self.actions)
        });
        div()
            .flex()
            .flex_col()
            .px(PADDING_X)
            .py(if card { px(10.) } else { px(8.) })
            .child(header)
            // From one card to the next, only this changes its height: the buttons hold still.
            .children(
                card.then(|| AnimatedHeight::following("shelf-item-body", div().children(body))),
            )
            .children(actions)
    }
}
