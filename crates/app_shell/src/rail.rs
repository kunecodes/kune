use gpui::{Action, App, IntoElement, ParentElement, SharedString, Styled, div, px};
use platform::TITLE_BAR_HEIGHT;
use ui::{Button, ButtonVariant, IconName, Side, TooltipExt};

use crate::{Category, ToggleSettings, tooltip};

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
            Button::new("rail-settings")
                .icon(IconName::Settings)
                .variant(ButtonVariant::Ghost)
                .with_tooltip(tooltip("Settings", &ToggleSettings, cx).side(Side::Right))
                .on_click(|_, window, cx| window.dispatch_action(ToggleSettings.boxed_clone(), cx)),
        )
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
