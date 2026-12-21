use std::time::Duration;

use account::{Account, AccountState, CancelSignIn, Profile, SignIn, SignOut};
use client::Client;
use gpui::{
    Action, AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use platform::TITLE_BAR_HEIGHT;
use protocol::{HarnessId, Timestamp, UsageLimit};
use settings::Settings;
use settings_ui::{OpenSettings, UsageMeters, usage_at_reset, usage_color};
use theme::ActiveTheme;
use ui::{
    Align, Avatar, Button, ButtonVariant, Color, DropdownMenu, HoverCard, HoverCardExt, IconName,
    IconSize, Menu, MenuItem, ProgressRing, Side, Spinner, Text, TextSize, Tooltip, TooltipExt,
    harness_icon, keys_text,
};

use crate::{Category, ToggleSettings, tooltip};

const MENU_WIDTH: f32 = 200.;
const USAGE_CARD_DELAY: Duration = Duration::from_millis(250);

pub(crate) fn rail(active: Category, cx: &App) -> impl IntoElement {
    div()
        .w(TITLE_BAR_HEIGHT)
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .py(px(6.))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .children(
                    Category::ALL
                        .iter()
                        .map(|&category| category_button(category, category == active, cx)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .children(usage_rings(cx))
                .child(account_menu(cx)),
        )
}

// This device's agents that have limits, each with the one closest to running out.
fn usage_rings(cx: &App) -> Vec<AnyElement> {
    let settings = cx.settings();
    if !settings.show_rail_usage {
        return Vec::new();
    }
    let host = Client::local(cx).host_store().read(cx);
    (host.harnesses().iter())
        .filter(|info| settings.harness_enabled(info.id.as_str()))
        .filter_map(|info| {
            let limit = info.status.usage.as_ref()?.tightest(Timestamp::now())?;
            Some(usage_ring(info.id.clone(), &limit, cx))
        })
        .collect()
}

fn usage_ring(id: HarnessId, limit: &UsageLimit, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let fraction = |used: u32| used as f32 / UsageLimit::FULL as f32;
    let card = HoverCard::new({
        let id = id.clone();
        move |_, cx| usage_card(&id, cx)
    });
    div()
        .id(SharedString::from(format!("rail-usage-{id}")))
        .relative()
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|style| style.bg(colors.hover))
        .active(|style| style.bg(colors.border))
        .child(
            div().absolute().top(px(3.)).left(px(3.)).child(
                ProgressRing::new(fraction(limit.used))
                    .projected(usage_at_reset(limit).map(fraction))
                    .size(px(22.))
                    .color(usage_color(limit)),
            ),
        )
        .children(harness_icon(id.as_str()).map(|icon| icon.icon_size(IconSize::XSmall)))
        .on_click(move |_, window, cx| {
            settings_ui::show_usage(cx);
            window.dispatch_action(OpenSettings.boxed_clone(), cx);
        })
        .with_hover_card(card.align(Align::End).delay(USAGE_CARD_DELAY))
        .into_any_element()
}

fn usage_card(id: &HarnessId, cx: &App) -> AnyElement {
    let host = Client::local(cx).host_store().read(cx);
    let Some((name, usage)) =
        (host.harness(id)).and_then(|info| Some((info.name.clone(), info.status.usage.clone()?)))
    else {
        return div().into_any_element();
    };
    div()
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(Text::new(name).weight(FontWeight::MEDIUM))
        .child(UsageMeters::new(usage))
        .into_any_element()
}

fn category_button(category: Category, selected: bool, cx: &App) -> Button {
    let action = category.action();
    Button::new(SharedString::from(format!("rail-{}", category.id())))
        .icon(category.icon())
        .variant(ButtonVariant::Ghost)
        .selected(selected)
        .with_tooltip(tooltip(category.label(), action.as_ref(), cx).side(Side::Right))
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

fn account_menu(cx: &App) -> impl IntoElement {
    let account = Account::global(cx);
    let trigger = match account.read(cx).profile() {
        Some(profile) => avatar_trigger(profile, &account, cx),
        None => Button::new("rail-account-trigger")
            .icon(IconName::User)
            .variant(ButtonVariant::Ghost)
            .with_tooltip(Tooltip::new("Account and settings").side(Side::Right))
            .into_any_element(),
    };
    DropdownMenu::new("rail-account")
        .trigger(trigger)
        .side(Side::Right)
        .align(Align::End)
        .menu(move |_, cx| menu(&account, cx))
}

fn avatar_trigger(profile: &Profile, account: &Entity<Account>, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    div()
        .id("rail-account-trigger")
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|style| style.bg(colors.hover))
        .active(|style| style.bg(colors.border))
        .child(
            Avatar::new(display_name(profile))
                .image(account.read(cx).avatar())
                .size(px(20.)),
        )
        .with_tooltip(Tooltip::new(profile.user.email.clone()).side(Side::Right))
        .into_any_element()
}

fn menu(account: &Entity<Account>, cx: &App) -> Menu {
    let account = account.read(cx);
    let menu = Menu::new().min_width(px(MENU_WIDTH));
    match account.state() {
        AccountState::SignedIn(profile) => {
            let profile = profile.clone();
            let avatar = account.avatar();
            menu.element(move |_, _| profile_card(&profile, avatar.clone()))
                .separator()
                .item(settings_item(cx))
                .separator()
                .item(action_item("Sign out", IconName::Logout, SignOut).keep_open(true))
        }
        AccountState::SigningIn => menu
            .element(|_, _| waiting_row())
            .item(
                action_item("Cancel sign-in", IconName::WindowClose, CancelSignIn).keep_open(true),
            )
            .separator()
            .item(settings_item(cx)),
        AccountState::SignedOut => {
            let error = account
                .error()
                .map(|error| SharedString::from(error.to_string()));
            let menu = menu.item(action_item("Sign in", IconName::Login, SignIn).keep_open(true));
            match error {
                Some(error) => menu.element(move |_, _| error_row(error.clone())),
                None => menu,
            }
            .separator()
            .item(settings_item(cx))
        }
    }
}

fn settings_item(cx: &App) -> MenuItem {
    let item = action_item("Settings", IconName::Settings, ToggleSettings);
    match keymap::keys_for(&ToggleSettings, cx) {
        Some(keys) => item.keybinding(keys_text(&keys)),
        None => item,
    }
}

fn action_item(label: &'static str, icon: IconName, action: impl Action) -> MenuItem {
    MenuItem::new(label)
        .icon(icon)
        .on_click(move |window: &mut Window, cx: &mut App| {
            window.dispatch_action(action.boxed_clone(), cx)
        })
}

fn profile_card(profile: &Profile, avatar: Option<std::sync::Arc<gpui::Image>>) -> AnyElement {
    let name = display_name(profile);
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(8.))
        .py(px(8.))
        .child(Avatar::new(name.clone()).image(avatar).size(px(32.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(Text::new(name).weight(FontWeight::MEDIUM).truncate(true))
                .child(
                    Text::new(profile.user.email.clone())
                        .size(TextSize::XSmall)
                        .color(Color::Muted)
                        .truncate(true),
                ),
        )
        .into_any_element()
}

fn waiting_row() -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .py(px(6.))
        .child(Spinner::new().size(IconSize::Small).color(Color::Muted))
        .child(
            Text::new("Finish signing in in your browser")
                .size(TextSize::XSmall)
                .color(Color::Muted),
        )
        .into_any_element()
}

fn error_row(error: SharedString) -> AnyElement {
    div()
        .px(px(8.))
        .pb(px(6.))
        .child(Text::new(error).size(TextSize::XSmall).color(Color::Danger))
        .into_any_element()
}

fn display_name(profile: &Profile) -> SharedString {
    profile
        .user
        .name
        .clone()
        .unwrap_or_else(|| profile.user.email.clone())
        .into()
}
