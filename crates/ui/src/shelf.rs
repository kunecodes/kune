use std::{f32::consts::FRAC_PI_2, time::Duration};

use gpui::{
    AnyElement, App, ClickEvent, ElementId, Empty, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Transformation, Window, div, linear_color_stop, linear_gradient, prelude::FluentBuilder, px,
    radians,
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
const LINE: Pixels = px(20.);
const ROW: Pixels = px(34.);
const NESTED: Pixels = px(28.);
// A title shown whole scrolls past this.
const MAX_TITLE: Pixels = px(160.);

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

fn mark_box(mark: impl IntoElement) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .w(ICON)
        .h(LINE)
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
}

fn icon_mark(icon: IconName, color: Color) -> AnyElement {
    Icon::new(icon)
        .icon_size(IconSize::Small)
        .color(color)
        .into_any_element()
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

// One line that says how something is, in the timeline's type: a muted verb, what it's about,
// and notes at the end, which its actions take the place of on hover.
#[derive(IntoElement)]
pub struct ShelfLine {
    id: SharedString,
    mark: AnyElement,
    verb: Option<SharedString>,
    title: SharedString,
    title_color: Color,
    whole: Option<bool>,
    detail: Option<SharedString>,
    notes: Vec<(SharedString, Color)>,
    actions: Vec<AnyElement>,
    nested: bool,
    fold: Option<f32>,
    on_click: Option<ClickHandler>,
    body: Vec<AnyElement>,
}

impl ShelfLine {
    // Several can be on a shelf, so `id` has to tell them apart. It's their debug selector too.
    pub fn new(
        id: impl Into<SharedString>,
        icon: IconName,
        verb: impl Into<SharedString>,
        title: impl Into<SharedString>,
    ) -> Self {
        Self::with_mark(id, icon_mark(icon, Color::Muted), title).verb(verb)
    }

    // With something as big as an icon in its place.
    pub fn with_mark(
        id: impl Into<SharedString>,
        mark: impl IntoElement,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            mark: mark.into_any_element(),
            verb: None,
            title: title.into(),
            title_color: Color::Soft,
            whole: None,
            detail: None,
            notes: Vec::new(),
            actions: Vec::new(),
            nested: false,
            fold: None,
            on_click: None,
            body: Vec::new(),
        }
    }

    pub fn verb(mut self, verb: impl Into<SharedString>) -> Self {
        self.verb = Some(verb.into());
        self
    }

    pub fn title_color(mut self, color: Color) -> Self {
        self.title_color = color;
        self
    }

    // Wraps the title instead of cutting it; the height moves as this changes.
    pub fn whole(mut self, whole: bool) -> Self {
        self.whole = Some(whole);
        self
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn note(self, note: impl Into<SharedString>) -> Self {
        self.colored_note(note, Color::Faint)
    }

    pub fn colored_note(mut self, note: impl Into<SharedString>, color: Color) -> Self {
        self.notes.push((note.into(), color));
        self
    }

    // Clicks on it don't reach the line.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    // One of the lines another opens onto.
    pub fn nested(mut self) -> Self {
        self.nested = true;
        self
    }

    pub fn on_click(
        mut self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    // A click opens and closes it; `shown` is how much of the body does. Leave the body out
    // while closed, but not on the frame it starts to open: its height is measured then.
    pub fn fold(
        mut self,
        shown: f32,
        on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.fold = Some(shown);
        self.on_click(on_toggle)
    }
}

impl ParentElement for ShelfLine {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for ShelfLine {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let group: SharedString = format!("shelf-line-{}", self.id).into();
        let height = if self.nested { NESTED } else { ROW };
        let open = self.fold.is_some_and(|shown| shown > 0.);

        let mark = div()
            .when(self.fold.is_some(), |mark| match open {
                true => mark.opacity(0.),
                false => mark.group_hover(group.clone(), |style| style.opacity(0.)),
            })
            .child(self.mark);
        let chevron = self.fold.map(|shown| {
            let chevron = Icon::new(IconName::ChevronRight)
                .icon_size(IconSize::XSmall)
                .color(Color::Muted)
                .transform(Transformation::rotate(radians(FRAC_PI_2 * shown)));
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .when(!open, |this| {
                    (this.opacity(0.)).group_hover(group.clone(), |style| style.opacity(1.))
                })
                .child(chevron)
        });

        let text = colors.text;
        let title = div()
            .text_color(self.title_color.hsla(cx))
            .group_hover(group.clone(), move |style| style.text_color(text))
            .child(self.title);
        let title = match self.whole {
            None => title.min_w_0().truncate().into_any_element(),
            Some(whole) => {
                let title = match whole {
                    true => title
                        .id("shelf-line-title")
                        .max_h(MAX_TITLE)
                        .overflow_y_scroll()
                        .into_any_element(),
                    false => title.truncate().into_any_element(),
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .child(AnimatedHeight::following("shelf-line-title-height", title))
                    .into_any_element()
            }
        };

        let acts = !self.actions.is_empty();
        let notes = (!self.notes.is_empty()).then(|| {
            div()
                .ml_auto()
                .pl(px(4.))
                .flex_none()
                .flex()
                .gap(GAP)
                .whitespace_nowrap()
                .text_size(TextSize::Small.px())
                .when(acts, |notes| {
                    notes.group_hover(group.clone(), |style| style.opacity(0.))
                })
                .children(
                    (self.notes.into_iter())
                        .map(|(note, color)| div().text_color(color.hsla(cx)).child(note)),
                )
        });
        let bg = colors.bg;
        let actions = acts.then(|| {
            div()
                .absolute()
                .top_0()
                .right(px(8.))
                .h(height)
                .pl(px(28.))
                .flex()
                .items_center()
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(bg.opacity(0.), 0.),
                    linear_color_stop(bg, 0.45),
                ))
                .opacity(0.)
                .group_hover(group.clone(), |style| style.opacity(1.))
                .child(keep_press(
                    div()
                        .id("shelf-line-actions")
                        .flex()
                        .gap(px(2.))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .children(self.actions),
                ))
        });

        let id = self.id;
        let line = div()
            .id(ElementId::Name(id.clone()))
            .debug_selector(move || id.to_string())
            .group(group)
            .relative()
            .w_full()
            .min_h(height)
            .py((height - LINE) / 2.)
            .px(PADDING_X)
            .when(self.nested, |line| line.pl(PADDING_X + ICON + GAP))
            .flex()
            .items_start()
            .gap(GAP)
            .text_size(TextSize::Medium.px())
            .line_height(LINE)
            .when_some(self.on_click, |line, on_click| {
                keep_press(line).cursor_pointer().on_click(on_click)
            })
            .child(mark_box(mark).children(chevron))
            .children(self.verb.map(|verb| {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(colors.muted)
                    .child(verb)
            }))
            .child(title)
            .children(self.detail.map(|detail| {
                (div().min_w_0().truncate())
                    .text_color(colors.muted)
                    .child(detail)
            }))
            .children(notes)
            .children(actions);
        let body = (!self.body.is_empty()).then(|| {
            let shown = self.fold.unwrap_or(1.);
            let body = div()
                .text_size(TextSize::Medium.px())
                .line_height(LINE)
                .opacity(shown)
                .children(self.body);
            AnimatedHeight::shown("shelf-line-body", shown, body)
        });
        div().flex().flex_col().child(line).children(body)
    }
}

// Something to decide: a title, what it's about, and buttons that share the last line with
// what's worth knowing beside them.
#[derive(IntoElement)]
pub struct ShelfCard {
    icon: Option<IconName>,
    icon_color: Color,
    mark: Option<AnyElement>,
    title: SharedString,
    detail: Option<SharedString>,
    note: Option<SharedString>,
    body: Vec<AnyElement>,
    last: Option<AnyElement>,
    actions: Vec<AnyElement>,
    opacity: f32,
}

impl ShelfCard {
    pub fn new(icon: IconName, title: impl Into<SharedString>) -> Self {
        Self::build(Some(icon), None, title)
    }

    pub fn with_mark(mark: impl IntoElement, title: impl Into<SharedString>) -> Self {
        Self::build(None, Some(mark.into_any_element()), title)
    }

    fn build(
        icon: Option<IconName>,
        mark: Option<AnyElement>,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            icon,
            icon_color: Color::Muted,
            mark,
            title: title.into(),
            detail: None,
            note: None,
            body: Vec::new(),
            last: None,
            actions: Vec::new(),
            opacity: 1.,
        }
    }

    pub fn icon_color(mut self, color: Color) -> Self {
        self.icon_color = color;
        self
    }

    // Makes it a single row, with as much of this after the title as fits. No body then.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    // Faint, across from the title.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub fn last(mut self, last: impl IntoElement) -> Self {
        self.last = Some(last.into_any_element());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    // Everything on it but its mark, for when it takes over from another card.
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }
}

impl ParentElement for ShelfCard {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for ShelfCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let mark = (self.mark)
            .or_else(|| Some(icon_mark(self.icon?, self.icon_color)))
            .map(mark_box);
        let actions = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .children(self.actions);
        let card = div()
            .flex()
            .gap(GAP)
            .text_size(TextSize::Medium.px())
            .line_height(LINE)
            .children(mark);
        let title = Text::new(self.title).weight(FontWeight::MEDIUM);
        if let Some(detail) = self.detail {
            return card
                .min_h(ROW)
                .items_center()
                .pl(PADDING_X)
                .pr(px(5.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(GAP)
                        .opacity(self.opacity)
                        .child(div().min_w_0().child(title.truncate(true)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Text::new(detail).color(Color::Muted).truncate(true)),
                        )
                        .child(actions),
                );
        }
        let head = div()
            .flex()
            .gap(GAP)
            .child(div().flex_1().min_w_0().child(title))
            .children(self.note.map(|note| {
                div()
                    .flex_none()
                    .text_size(TextSize::Small.px())
                    .text_color(Color::Faint.hsla(cx))
                    .child(note)
            }));
        let above = div().flex().flex_col().child(head).children(self.body);
        card.px(PADDING_X).pt(px(8.)).pb(px(9.)).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .opacity(self.opacity)
                // From one card to the next, only this changes its height: the buttons hold
                // still.
                .child(AnimatedHeight::following("shelf-card-body", above))
                .child(
                    div()
                        .pt(px(5.))
                        .flex()
                        .items_end()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pb(px(2.))
                                .text_color(colors.muted)
                                .children(self.last),
                        )
                        .child(actions),
                ),
        )
    }
}
