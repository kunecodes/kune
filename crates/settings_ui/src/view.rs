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

const SIDEBAR_WIDTH: Pixels = px(232.);
/// The modal's 12px corners, inside its 1px border.
const RADIUS: Pixels = px(11.);
const CONTENT_PADDING: Pixels = px(32.);
const NAV_ROW_HEIGHT: Pixels = px(32.);
const CARD_PADDING: Pixels = px(16.);
const BLOCK_GAP: Pixels = px(28.);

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
    _devices_changed: Option<Subscription>,
}

impl SettingsView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Search settings")
                .size(InputSize::Medium)
                .start_icon(IconName::Search)
                .clearable(true)
        });
        let _search_changed = cx.subscribe(&search, |this, _, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Changed) {
                this.scroll.set_offset(Default::default());
                cx.notify();
            }
        });
        let host_store = client::Client::local(cx).host_store();
        let _host_changed = cx.observe(&host_store, |_, _, cx| cx.notify());
        let _devices_changed = ::devices::Devices::try_global(cx)
            .map(|devices| cx.observe(&devices, |_, _, cx| cx.notify()));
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
            _devices_changed,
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

    pub(crate) fn select(&mut self, category: Category, cx: &mut Context<Self>) {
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
                .gap(px(2.))
                .when(i > 0, |this| this.pt(px(16.)))
                .child(
                    div().h(px(24.)).flex().items_center().px(px(10.)).child(
                        Text::new(group.label)
                            .size(TextSize::XSmall)
                            .weight(FontWeight::SEMIBOLD)
                            .color(Color::Muted),
                    ),
                )
                .children(group.categories.iter().map(|&category| {
                    let selected = !searching && self.category == category;
                    let hover = colors.hover;
                    div()
                        .id(category.label())
                        .h(NAV_ROW_HEIGHT)
                        .flex_none()
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(7.))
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
                                .icon_size(IconSize::Medium)
                                .color(if selected {
                                    Color::Default
                                } else {
                                    Color::Muted
                                }),
                        )
                        .child(Text::new(category.label()))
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
            .gap(px(12.))
            .px(px(12.))
            .pt(px(14.))
            .pb(px(12.))
            .bg(colors.surface)
            .border_r_1()
            .border_color(colors.border)
            .rounded_l(RADIUS)
            .overflow_y_scroll()
            .child(self.search.clone())
            .child(div().pt(px(4.)).flex().flex_col().children(groups))
    }

    fn header(&self, title: SharedString, description: SharedString) -> impl IntoElement {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(CONTENT_PADDING)
            .pr(px(64.))
            .pt(px(28.))
            .pb(px(20.))
            .child(
                Text::new(title)
                    .size(TextSize::XLarge)
                    .weight(FontWeight::SEMIBOLD),
            )
            .child(Text::new(description).color(Color::Muted))
    }

    fn close_button(&self) -> impl IntoElement {
        let dismiss = self.on_dismiss.clone();
        div().absolute().top(px(14.)).right(px(14.)).child(
            Button::new("settings-close")
                .icon(IconName::WindowClose)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Medium)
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
        let raw_query = self.search.read(cx).value().trim().to_owned();
        let query = raw_query.to_lowercase();
        let searching = !query.is_empty();

        let (title, description, body): (SharedString, SharedString, AnyElement) = if searching {
            let hits: Vec<_> = Category::all()
                .map(|category| {
                    let items = category.search(&query, self.on_open_thread.as_ref(), cx);
                    (category, items)
                })
                .filter(|(_, items)| !items.is_empty())
                .collect();
            let count: usize = hits.iter().map(|(_, items)| items.len()).sum();
            let description = match count {
                0 => format!("Nothing matches “{raw_query}”"),
                1 => format!("1 result for “{raw_query}”"),
                n => format!("{n} results for “{raw_query}”"),
            };
            let body = if hits.is_empty() {
                no_results().into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(36.))
                    .children(hits.into_iter().map(|(category, items)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        Icon::new(category.icon())
                                            .icon_size(IconSize::Medium)
                                            .color(Color::Muted),
                                    )
                                    .child(
                                        Text::new(category.label())
                                            .size(TextSize::Large)
                                            .weight(FontWeight::SEMIBOLD),
                                    ),
                            )
                            .child(blocks(&items, cx))
                    }))
                    .into_any_element()
            };
            ("Search".into(), description.into(), body)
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
                self.category.description().into(),
                blocks(&items, cx),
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
                    .pb(px(20.))
                    .child(providers::tab_bar(&selected, select, cx))
            });

        let colors = cx.theme().colors.clone();
        let content = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(colors.bg)
            .rounded_r(RADIUS)
            .child(self.header(title, description))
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
                            .pb(px(32.))
                            .child(body),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
            .child(self.close_button());

        div()
            .size_full()
            .flex()
            .child(self.sidebar(searching, cx))
            .child(content)
    }
}

// Runs of items sharing a section become one card under that section's heading; a standalone
// item heads the card after it instead.
fn blocks(items: &[Item], cx: &mut Context<SettingsView>) -> AnyElement {
    let mut blocks = Vec::new();
    let mut heading: Option<AnyElement> = None;
    let mut i = 0;
    while i < items.len() {
        let item = &items[i];
        if item.standalone {
            blocks.extend(heading.take());
            heading = Some((item.row)(cx));
            i += 1;
            continue;
        }
        let start = i;
        while i < items.len() && !items[i].standalone && items[i].section == item.section {
            i += 1;
        }
        let heading = heading
            .take()
            .or_else(|| item.section.clone().map(section_heading));
        blocks.push(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .children(heading)
                .child(card(&items[start..i], cx))
                .into_any_element(),
        );
    }
    blocks.extend(heading);
    div()
        .flex()
        .flex_col()
        .gap(BLOCK_GAP)
        .children(blocks)
        .into_any_element()
}

fn card(items: &[Item], cx: &mut Context<SettingsView>) -> impl IntoElement {
    let colors = cx.theme().colors.clone();
    let mut children = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            children.push(Divider::horizontal().into_any_element());
        }
        children.push(
            div()
                .px(CARD_PADDING)
                .child((item.row)(cx))
                .into_any_element(),
        );
    }
    div()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .bg(colors.surface)
        .border_1()
        .border_color(colors.border)
        .children(children)
}

fn section_heading(label: SharedString) -> AnyElement {
    div()
        .px(px(2.))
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
        .pt(px(80.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .child(
            div().mb(px(8.)).child(
                Icon::new(IconName::Search)
                    .icon_size(IconSize::Large)
                    .color(Color::Muted),
            ),
        )
        .child(Text::new("No settings match").weight(FontWeight::MEDIUM))
        .child(
            Text::new("Try another word, like “theme” or “shortcut”")
                .size(TextSize::Small)
                .color(Color::Muted),
        )
}
