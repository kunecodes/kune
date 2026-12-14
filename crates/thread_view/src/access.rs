use std::time::{Duration, Instant};

use gpui::{
    App, ClickEvent, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, Window, div, ease_out_quint, prelude::FluentBuilder, px,
};
use protocol::{Access, HarnessInfo};
use theme::ActiveTheme;
use ui::{Icon, IconName, IconSize, Side, Tooltip, TooltipExt};

use crate::composer::CONTROL;

const FLIP: Duration = Duration::from_millis(220);
const RISE: Pixels = px(6.);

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

// The access last drawn and when it changed, so a new one rises into place whatever changed it.
#[derive(Default)]
pub(crate) struct Flip {
    shown: Option<Access>,
    since: Option<Instant>,
}

impl Flip {
    // 0 when the access just changed, 1 once it has settled.
    pub(crate) fn progress(&mut self, access: Access, window: &mut Window, cx: &App) -> f32 {
        let now = Instant::now();
        if self
            .shown
            .replace(access)
            .is_some_and(|shown| shown != access)
        {
            self.since = Some(now);
        }
        let Some(since) = self.since.filter(|_| !cx.reduce_motion()) else {
            return 1.;
        };
        let t = now.duration_since(since).as_secs_f32() / FLIP.as_secs_f32();
        if t >= 1. {
            self.since = None;
            return 1.;
        }
        window.request_animation_frame();
        ease_out_quint()(t)
    }
}

pub(crate) fn trigger(
    access: Access,
    next: Option<Access>,
    progress: f32,
    radius: Pixels,
    keys: Option<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let (hover, text) = (colors.hover, colors.text);
    // Full access stays orange, hovered or not; the rest are muted and brighten on hover.
    let warning = (access == Access::FullAccess).then_some(colors.warning);
    let color = warning.unwrap_or(colors.muted);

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
                .relative()
                .top(RISE * (1. - progress))
                .opacity(progress)
                .flex()
                .items_center()
                .gap(px(6.))
                .when(warning.is_none(), |this| {
                    this.group_hover("composer-access", move |style| style.text_color(text))
                })
                .child(
                    Icon::new(icon(access))
                        .icon_size(IconSize::Small)
                        .text_color(color)
                        .when(warning.is_none(), |icon| {
                            icon.group_hover("composer-access", move |style| style.text_color(text))
                        }),
                )
                .child(label(access)),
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
