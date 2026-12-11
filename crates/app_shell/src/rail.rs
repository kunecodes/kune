use gpui::{Action, App, IntoElement, ParentElement, Styled, div, px};
use platform::TITLE_BAR_HEIGHT;
use ui::{Button, ButtonVariant, IconName, Side, TooltipExt};

use crate::{ToggleSettings, tooltip};

/// The narrow strip down the left edge, as wide as the title bar is tall. Categories stack at
/// the top; settings sits at the bottom.
pub(crate) fn rail(cx: &App) -> impl IntoElement {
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
                .gap(px(4.)),
        )
        .child(
            Button::new("rail-settings")
                .icon(IconName::Settings)
                .variant(ButtonVariant::Ghost)
                .with_tooltip(tooltip("Settings", &ToggleSettings, cx).side(Side::Right))
                .on_click(|_, window, cx| window.dispatch_action(ToggleSettings.boxed_clone(), cx)),
        )
}
