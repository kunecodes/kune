use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, Divider, Icon, IconName, IconSize, InputSize,
    Scrollbar, Text, TextInput, TextInputEvent, TextSize,
};

use crate::{
    DismissHandler,
    categories::{Category, Item, groups},
};

const SIDEBAR_WIDTH: Pixels = px(200.);
/// The modal's 12px corners, inside its 1px border.
const RADIUS: Pixels = px(11.);
const HEADER_HEIGHT: Pixels = px(48.);
const CONTENT_PADDING: Pixels = px(28.);
const NAV_ROW_HEIGHT: Pixels = px(28.);

pub(crate) struct SettingsView {
    search: Entity<TextInput>,
    category: Category,
    scroll: ScrollHandle,
    open: bool,
    pub(crate) on_dismiss: Option<DismissHandler>,
    _search_changed: Subscription,
    _host_changed: Subscription,
}

impl SettingsView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Search")
                .size(InputSize::Small)
                .start_icon(IconName::Search)
                .clearable(true)
        });
        let _search_changed = cx.subscribe(&search, |this, _, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Changed) {
                this.scroll.set_offset(Default::default());
                cx.notify();
            }
        });
        let host_store = client::Client::global(cx).host_store();
        let _host_changed = cx.observe(&host_store, |_, _, cx| cx.notify());
        Self {
            search,
            category: Category::Appearance,
            scroll: ScrollHandle::new(),
            open: false,
            on_dismiss: None,
            _search_changed,
            _host_changed,
        }
    }

    /// Each time it opens: clears the search and focuses it.
    pub(crate) fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open && !self.open {
            self.search.update(cx, |search, cx| search.set_text("", cx));
            // The modal focuses its panel on the first frame; take focus after that.
            let focus = self.search.read(cx).focus_handle(cx);
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        self.open = open;
    }

    fn select(&mut self, category: Category, cx: &mut Context<Self>) {
        self.category = category;
        self.search.update(cx, |search, cx| search.set_text("", cx));
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    fn sidebar(&self, searching: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let groups = groups().enumerate().map(|(i, group)| {
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .when(i > 0, |this| this.pt(px(14.)))
                .child(
                    div().h(px(24.)).flex().items_center().px(px(8.)).child(
                        Text::new(group.label)
                            .size(TextSize::XSmall)
                            .weight(FontWeight::MEDIUM)
                            .color(Color::Muted),
                    ),
                )
                .children(group.categories.iter().map(|&category| {
                    let selected = !searching && self.category == category;
                    let color = if selected {
                        Color::Default
                    } else {
                        Color::Muted
                    };
                    let hover = colors.hover;
                    div()
                        .id(category.label())
                        .h(NAV_ROW_HEIGHT)
                        .flex_none()
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .map(|row| {
                            if selected {
                                row.bg(hover)
                            } else {
                                row.hover(move |style| style.bg(hover.opacity(0.6)))
                            }
                        })
                        .child(
                            Icon::new(category.icon())
                                .icon_size(IconSize::Small)
                                .color(color),
                        )
                        .child(
                            Text::new(category.label())
                                .size(TextSize::Small)
                                .color(color),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.select(category, cx)))
                }))
        });

        div()
            .id("settings-sidebar")
            .w(SIDEBAR_WIDTH)
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(8.))
            .pt(px(12.))
            .pb(px(8.))
            .bg(colors.surface)
            .border_r_1()
            .border_color(colors.border)
            .rounded_l(RADIUS)
            .overflow_y_scroll()
            .child(self.search.clone())
            .child(div().flex().flex_col().children(groups))
    }

    fn header(&self, title: SharedString) -> impl IntoElement {
        let dismiss = self.on_dismiss.clone();
        div()
            .h(HEADER_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .pl(CONTENT_PADDING)
            .pr(px(10.))
            .child(
                Text::new(title)
                    .size(TextSize::Large)
                    .weight(FontWeight::SEMIBOLD),
            )
            .child(
                Button::new("settings-close")
                    .icon(IconName::WindowClose)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .on_click(move |_, window, cx| {
                        if let Some(dismiss) = &dismiss {
                            dismiss(window, cx);
                        }
                    }),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let searching = !query.is_empty();

        let (title, body): (SharedString, AnyElement) = if searching {
            let hits: Vec<_> = Category::all()
                .map(|category| (category, category.search(&query, cx)))
                .filter(|(_, items)| !items.is_empty())
                .collect();
            let body = if hits.is_empty() {
                no_results().into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .children(
                        hits.into_iter()
                            .map(|(category, items)| sections(Some(category.label()), &items, cx)),
                    )
                    .into_any_element()
            };
            ("Search results".into(), body)
        } else {
            let items = self.category.items(cx);
            (self.category.label().into(), sections(None, &items, cx))
        };

        let colors = cx.theme().colors.clone();
        let content = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(colors.bg)
            .rounded_r(RADIUS)
            .child(self.header(title))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("settings-content")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(CONTENT_PADDING)
                            .pt(px(4.))
                            .pb(px(24.))
                            .child(body),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            );

        div()
            .size_full()
            .flex()
            .child(self.sidebar(searching, cx))
            .child(content)
    }
}

/// Consecutive items sharing a `section` go in one card under its heading. While searching,
/// headings name the category too.
fn sections(category: Option<&str>, items: &[Item], cx: &mut Context<SettingsView>) -> AnyElement {
    let mut groups: Vec<(Option<SharedString>, Vec<&Item>)> = Vec::new();
    for item in items {
        match groups.last_mut() {
            Some((section, group)) if *section == item.section => group.push(item),
            _ => groups.push((item.section.clone(), vec![item])),
        }
    }

    let colors = cx.theme().colors.clone();
    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .children(groups.into_iter().map(|(section, items)| {
            let heading: Option<SharedString> = match (category, section) {
                (Some(category), Some(section)) => Some(format!("{category} · {section}").into()),
                (Some(category), None) => Some(category.into()),
                (None, section) => section,
            };
            let mut rows = Vec::new();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    rows.push(Divider::horizontal().into_any_element());
                }
                rows.push(div().px(px(14.)).child((item.row)(cx)).into_any_element());
            }
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .when_some(heading, |this, heading| {
                    this.child(
                        div().px(px(2.)).child(
                            Text::new(heading)
                                .size(TextSize::XSmall)
                                .weight(FontWeight::MEDIUM)
                                .color(Color::Muted),
                        ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.surface)
                        .children(rows),
                )
        }))
        .into_any_element()
}

fn no_results() -> impl IntoElement {
    div()
        .pt(px(96.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.))
        .child(Icon::new(IconName::Search).color(Color::Muted))
        .child(
            Text::new("No settings match")
                .size(TextSize::Small)
                .color(Color::Muted),
        )
}
