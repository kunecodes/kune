use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use protocol::HarnessId;
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, Divider, Icon, IconName, IconSize, InputSize,
    Scrollbar, Text, TextInput, TextInputEvent, TextSize,
};

use crate::{
    DismissHandler, OpenThreadHandler,
    categories::{Category, Item, groups},
    providers,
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
    provider: Option<HarnessId>,
    scroll: ScrollHandle,
    open: bool,
    pub(crate) on_dismiss: Option<DismissHandler>,
    pub(crate) on_open_thread: Option<OpenThreadHandler>,
    _search_changed: Subscription,
    _host_changed: Subscription,
    _account_changed: Subscription,
    _remote_changed: Subscription,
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
        let _account_changed = cx.observe(&account::Account::global(cx), |_, _, cx| cx.notify());
        let _remote_changed = cx.observe(&remote::Remote::global(cx), |_, _, cx| cx.notify());
        Self {
            search,
            category: Category::Appearance,
            provider: None,
            scroll: ScrollHandle::new(),
            open: false,
            on_dismiss: None,
            on_open_thread: None,
            _search_changed,
            _host_changed,
            _account_changed,
            _remote_changed,
        }
    }

    /// Each time it opens: clears the search and focuses it.
    pub(crate) fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open && !self.open {
            if self.category == Category::Providers {
                providers::refresh(None, cx);
            }
            self.search.update(cx, |search, cx| search.set_text("", cx));
            // The modal focuses its panel on the first frame; take focus after that.
            let focus = self.search.read(cx).focus_handle(cx);
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        self.open = open;
    }

    fn select(&mut self, category: Category, cx: &mut Context<Self>) {
        if category == Category::Providers && self.category != category {
            providers::refresh(None, cx);
        }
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
                .map(|category| {
                    let items = category.search(&query, self.on_open_thread.as_ref(), cx);
                    (category, items)
                })
                .filter(|(_, items)| !items.is_empty())
                .collect();
            let body = if hits.is_empty() {
                no_results().into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .children(hits.into_iter().map(|(category, items)| {
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                Text::new(category.label())
                                    .size(TextSize::Small)
                                    .weight(FontWeight::SEMIBOLD)
                                    .color(Color::Muted),
                            )
                            .children(rows(&items, cx))
                    }))
                    .into_any_element()
            };
            ("Search results".into(), body)
        } else {
            let tab = (self.category == Category::Providers)
                .then(|| providers::selected(self.provider.as_ref(), cx))
                .flatten();
            let items = match &tab {
                Some(tab) => providers::tab_items(tab, cx),
                None => self.category.items(self.on_open_thread.as_ref(), cx),
            };
            (
                self.category.label().into(),
                div()
                    .flex()
                    .flex_col()
                    .children(rows(&items, cx))
                    .into_any_element(),
            )
        };
        let tabs = (!searching && self.category == Category::Providers)
            .then(|| providers::selected(self.provider.as_ref(), cx))
            .flatten()
            .map(|selected| {
                let select = cx.listener(|this, id: &HarnessId, _, cx| {
                    this.provider = Some(id.clone());
                    this.scroll.set_offset(Default::default());
                    cx.notify();
                });
                div()
                    .flex_none()
                    .px(CONTENT_PADDING)
                    .child(providers::tab_bar(&selected, select, cx))
            });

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
            .children(tabs)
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

fn rows(items: &[Item], cx: &mut Context<SettingsView>) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    let mut section = None;
    for (i, item) in items.iter().enumerate() {
        if item.section.is_some() && item.section != section {
            section = item.section.clone();
            rows.push(section_heading(section.clone().unwrap_or_default(), i == 0));
        } else if i > 0 {
            rows.push(Divider::horizontal().into_any_element());
        }
        rows.push((item.row)(cx));
    }
    rows
}

fn section_heading(label: SharedString, first: bool) -> AnyElement {
    div()
        .when(!first, |this| this.pt(px(20.)))
        .pb(px(4.))
        .child(
            Text::new(label)
                .size(TextSize::Small)
                .weight(FontWeight::SEMIBOLD)
                .color(Color::Muted),
        )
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
