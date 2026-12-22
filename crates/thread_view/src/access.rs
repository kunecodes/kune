use gpui::{
    App, ClickEvent, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use protocol::{Access, HarnessInfo};
use theme::ActiveTheme;
use ui::{Icon, IconName, IconSize, IconSwap, Roll, Side, Tooltip, TooltipExt};

use crate::composer::CONTROL;

pub(crate) fn label(access: Access) -> &'static str {
    match access {
        Access::Supervised => "Supervised",
        Access::AcceptEdits => "Accept edits",
        Access::Auto => "Auto",
        Access::FullAccess => "Full access",
        Access::Unknown => "Unknown",
    }
}

fn icon(access: Access) -> IconName {
    match access {
        Access::Supervised | Access::Unknown => IconName::Lock,
        Access::AcceptEdits => IconName::Pen,
        Access::Auto => IconName::ShieldCheck,
        Access::FullAccess => IconName::LockUnlocked,
    }
}

pub(crate) fn levels(harness: &HarnessInfo) -> Vec<Access> {
    (harness.access.iter().copied())
        .filter(|access| *access != Access::Unknown)
        .collect()
}

pub(crate) fn next(levels: &[Access], current: Access) -> Option<Access> {
    if levels.len() < 2 {
        return None;
    }
    let ix = levels.iter().position(|access| *access == current);
    Some(levels[ix.map_or(0, |ix| (ix + 1) % levels.len())])
}

pub(crate) fn trigger(
    access: Access,
    next: Option<Access>,
    radius: Pixels,
    keys: Option<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let (hover, text, color) = (colors.hover, colors.text, colors.muted);

    let tooltip = Tooltip::new(label(access)).side(Side::Top);
    let tooltip = match keys.filter(|_| next.is_some()) {
        Some(keys) => tooltip.keybinding(keys),
        None => tooltip,
    };

    div()
        .id("composer-access")
        .group("composer-access")
        .flex_none()
        .h(CONTROL)
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(radius)
        .overflow_hidden()
        .text_size(px(13.))
        .text_color(color)
        .whitespace_nowrap()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .group_hover("composer-access", move |style| style.text_color(text))
                .child(IconSwap::new(
                    "composer-access-icon",
                    access,
                    move |access| {
                        Icon::new(icon(*access))
                            .icon_size(IconSize::Small)
                            .text_color(color)
                            .group_hover("composer-access", move |style| style.text_color(text))
                    },
                ))
                // One rank for all: it cycles, so it always rolls up.
                .child(Roll::new("composer-access-label", label(access), 0)),
        )
        .when(next.is_some(), |this| {
            this.cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(on_click)
        })
        .with_tooltip(tooltip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling_wraps_and_needs_a_choice() {
        let levels = [Access::Supervised, Access::AcceptEdits, Access::FullAccess];
        assert_eq!(next(&levels, Access::Supervised), Some(Access::AcceptEdits));
        assert_eq!(next(&levels, Access::FullAccess), Some(Access::Supervised));
        assert_eq!(next(&levels, Access::Auto), Some(Access::Supervised));
        assert_eq!(next(&[Access::Supervised], Access::Supervised), None);
    }
}
