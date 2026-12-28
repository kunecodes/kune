use std::collections::HashSet;

use client::Hosts;
use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use project_icon::ProjectIcons;
use protocol::HarnessId;
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, Divider, Icon, IconName, IconSize, InputSize,
    Scrollbar, Text, TextInput, TextInputEvent, TextSize,
};

use crate::{
    DismissHandler, Page,
    categories::{Category, Item, groups},
    devices, projects,
    providers::{self, CARD_RADIUS},
    themes,
};

const SIDEBAR_WIDTH: Pixels = px(232.);
/// The modal's 12px corners, inside its 1px border.
const RADIUS: Pixels = px(11.);
const CONTENT_PADDING: Pixels = px(32.);
const NAV_ROW_HEIGHT: Pixels = px(32.);
pub(crate) const CARD_PADDING: Pixels = px(16.);
pub(crate) const BLOCK_GAP: Pixels = px(28.);

pub(crate) struct SettingsView {
    search: Entity<TextInput>,
    category: Category,
    // What's open in the category, instead of its list.
    pub(crate) page: Option<Page>,
    expanded: HashSet<HarnessId>,
    scroll: ScrollHandle,
    open: bool,
    pub(crate) on_dismiss: Option<DismissHandler>,
    _search_changed: Subscription,
    _hosts_changed: Subscription,
    _host_changes: Vec<Subscription>,
    _icons_changed: Subscription,
    _account_changed: Subscription,
    _devices_changed: Option<Subscription>,
    _updater_changed: Option<Subscription>,
    _voice_changed: Option<Subscription>,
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
        let _hosts_changed = cx.observe(&Hosts::global(cx), |this, _, cx| {
            this._host_changes = observe_hosts(cx);
            cx.notify();
        });
        let icons = ProjectIcons::global(cx);
        let _icons_changed = cx.observe(&icons, |_, _, cx| cx.notify());
        let account = ::account::Account::global(cx);
        let _account_changed = cx.observe(&account, |_, _, cx| cx.notify());
        let _devices_changed = ::devices::Devices::try_global(cx)
            .map(|devices| cx.observe(&devices, |_, _, cx| cx.notify()));
        let _updater_changed = updater::Updater::try_global(cx)
            .map(|updater| cx.observe(&updater, |_, _, cx| cx.notify()));
        let _voice_changed =
            ::voice::Voice::try_global(cx).map(|voice| cx.observe(&voice, |_, _, cx| cx.notify()));
        Self {
            search,
            category: Category::Appearance,
            page: None,
            expanded: HashSet::new(),
            scroll: ScrollHandle::new(),
            open: false,
            on_dismiss: None,
            _search_changed,
            _hosts_changed,
            _host_changes: observe_hosts(cx),
            _icons_changed,
            _account_changed,
            _devices_changed,
            _updater_changed,
            _voice_changed,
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
        self.page = None;
        self.search.update(cx, |search, cx| search.set_text("", cx));
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    // The app shows the theme whose page is open, also one that isn't chosen.
    pub(crate) fn preview_theme(&self, cx: &mut Context<Self>) {
        let id = match &self.page {
            Some(Page::Theme(id)) if self.open => Some(id.clone()),
            _ => None,
        };
        // Not while drawing.
        cx.defer(move |cx| theme::preview(id, cx));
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
                        .when(category.is_beta(), |row| {
                            row.child(
                                div()
                                    .ml_auto()
                                    .px(px(6.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(colors.border)
                                    .child(
                                        Text::new("Beta")
                                            .size(TextSize::XSmall)
                                            .color(Color::Muted),
                                    ),
                            )
                        })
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

    fn header(
        &self,
        title: SharedString,
        results: Option<SharedString>,
        parent: Option<Category>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover = cx.theme().colors.hover;
        let parent = parent.map(|category| {
            div()
                .id("settings-parent")
                .mx(px(-4.))
                .px(px(4.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(
                    Text::new(category.label())
                        .size(TextSize::Large)
                        .color(Color::Muted),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.select(category, cx)))
        });
        let slash = || Text::new("/").size(TextSize::Large).color(Color::Muted);
        div()
            .flex_none()
            .h(px(28.))
            .mt(px(14.))
            .mb(px(16.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(CONTENT_PADDING)
            .pr(px(64.))
            .child(
                Text::new("Settings")
                    .size(TextSize::Large)
                    .color(Color::Muted),
            )
            .child(slash())
            .when_some(parent, |this, parent| this.child(parent).child(slash()))
            .child(
                div().min_w_0().child(
                    Text::new(title)
                        .size(TextSize::Large)
                        .weight(FontWeight::MEDIUM)
                        .truncate(true),
                ),
            )
            .children(results.map(|results| {
                div()
                    .pl(px(6.))
                    .child(Text::new(results).color(Color::Muted))
            }))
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
        // It may have been removed, or a project's host.
        let page = (self.page.clone()).and_then(|page| {
            let name = match &page {
                Page::Project(id) => projects::name(*id, cx)?,
                Page::Theme(id) => themes::name(id, cx)?,
            };
            Some((page, name))
        });
        if page.is_none() {
            self.page = None;
        }
        let parent = (page.is_some() && !searching).then_some(self.category);

        let (title, results, body): (SharedString, Option<SharedString>, AnyElement) = if searching
        {
            let hits: Vec<_> = Category::all()
                .map(|category| {
                    let items = category.search(&query, cx);
                    (category, items)
                })
                .filter(|(_, items)| !items.is_empty())
                .collect();
            let count: usize = hits.iter().map(|(_, items)| items.len()).sum();
            let results = match count {
                0 => None,
                1 => Some(format!("1 result for “{raw_query}”").into()),
                n => Some(format!("{n} results for “{raw_query}”").into()),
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
            ("Search".into(), results, body)
        } else if let Some((page, name)) = page {
            let items = match page {
                Page::Project(id) => projects::project_items(id, cx),
                Page::Theme(id) => themes::theme_items(&id, cx),
            };
            let body = blocks(&items, cx);
            (name, None, body)
        } else {
            let body = match self.category {
                Category::Providers => {
                    let toggle = cx.listener(|this, id: &HarnessId, _, cx| {
                        if !this.expanded.remove(id) {
                            this.expanded.insert(id.clone());
                        }
                        cx.notify();
                    });
                    providers::page(&self.expanded, toggle, cx)
                }
                Category::Devices => devices::signed_out_page(cx)
                    .unwrap_or_else(|| blocks(&self.category.items(cx), cx)),
                category => blocks(&category.items(cx), cx),
            };
            (self.category.label().into(), None, body)
        };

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
            .child(self.header(title, results, parent, cx))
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

fn observe_hosts(cx: &mut Context<SettingsView>) -> Vec<Subscription> {
    let clients: Vec<_> = Hosts::global(cx).read(cx).clients().cloned().collect();
    (clients.iter())
        .flat_map(|client| {
            [
                cx.observe(&client.host_store(), |_, _, cx| cx.notify()),
                cx.observe(&client.status(), |_, _, cx| cx.notify()),
            ]
        })
        .collect()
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
            .or_else(|| Some(section_heading(item.section.clone()?)));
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
        let row = div()
            .when(!item.bleeds, |row| row.px(CARD_PADDING))
            .child((item.row)(cx));
        let Some((id, on_open)) = item.on_open.clone() else {
            children.push(row.into_any_element());
            continue;
        };
        let hover = colors.hover;
        children.push(
            row.id(id)
                .cursor_pointer()
                .hover(move |style| style.bg(hover.opacity(0.5)))
                .on_click(move |_, window, cx| on_open(window, cx))
                .when(i == 0, |row| row.rounded_t(CARD_RADIUS))
                .when(i + 1 == items.len(), |row| row.rounded_b(CARD_RADIUS))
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

pub(crate) fn section_heading(label: SharedString) -> AnyElement {
    // As high as the headings with a button, so every page's first card starts at the same place.
    div()
        .h(px(24.))
        .px(px(2.))
        .flex()
        .items_center()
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
        .justify_center()
        .child(Text::new("No settings match").color(Color::Muted))
}
