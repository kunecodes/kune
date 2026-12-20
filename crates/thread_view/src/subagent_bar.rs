use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use protocol::{ItemId, ItemStatus, Subagent, SubagentState, Timestamp};
use theme::ActiveTheme;
use ui::{Color, Icon, IconName, IconSize, Side, Text, TextSize, Tooltip, TooltipExt};

use crate::{
    composer,
    thread_view::ThreadView,
    timeline::{self, TurnStatus},
    tools,
};

// Where the composer would be, as tall as an empty one: the way back to the thread, how the
// subagent is doing, and the thread's other subagents.
pub(crate) fn subagent_bar(
    shown: Option<Subagent>,
    all: &[SubagentState],
    status: Option<&TurnStatus>,
    elapsed: bool,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let waiting = status.is_some_and(|status| status.waiting);
    let status = match status {
        Some(status) => Some(timeline::turn_status(status, elapsed, cx)),
        None => shown.map(|subagent| outcome(&subagent, elapsed, cx)),
    };
    div()
        .flex()
        .flex_col()
        .p(composer::PADDING)
        .rounded(composer::RADIUS_ROW)
        .bg(colors.surface)
        .border_1()
        .border_color(colors.border)
        .debug_selector(|| "subagent-bar".into())
        .child(
            div()
                .h(composer::ROW)
                .flex()
                .items_center()
                .gap(px(12.))
                // Equal sides keep the status in the middle, whatever is beside it.
                .child(div().flex_1().flex().child(back(waiting, cx)))
                .child(div().min_w_0().overflow_hidden().children(status))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .justify_end()
                        .children(shown.and_then(|subagent| switcher(subagent.call, all, cx))),
                ),
        )
        .into_any_element()
}

fn back(waiting: bool, cx: &Context<ThreadView>) -> impl IntoElement {
    let colors = &cx.theme().colors;
    // Its approvals are on the thread's card.
    let label = match waiting {
        true => "Answer in thread",
        false => "Back to thread",
    };
    let (text, hover_text, hover_bg) = match waiting {
        true => (
            colors.accent_fg,
            colors.accent_fg,
            colors.accent.opacity(0.9),
        ),
        false => (colors.muted, colors.text, colors.hover),
    };
    div()
        .id("subagent-back")
        .debug_selector(|| "subagent-back".into())
        .group("subagent-back")
        .flex_none()
        .h(composer::CONTROL)
        .pl(px(8.))
        .pr(px(12.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_full()
        .cursor_pointer()
        .when(waiting, |this| this.bg(colors.accent))
        .hover(move |style| style.bg(hover_bg).text_color(hover_text))
        .text_size(TextSize::Small.px())
        .text_color(text)
        .whitespace_nowrap()
        .child(
            Icon::new(IconName::ArrowLeft)
                .icon_size(IconSize::Small)
                .text_color(text)
                .group_hover("subagent-back", move |style| style.text_color(hover_text)),
        )
        .child(label)
        .on_click(cx.listener(|this, _, _, cx| this.open_thread(cx)))
}

fn outcome(subagent: &Subagent, elapsed: bool, cx: &Context<ThreadView>) -> AnyElement {
    let (color, label, joined) = match subagent.status {
        ItemStatus::Completed => (Color::Success, "Done", "in"),
        ItemStatus::Failed => (Color::Danger, "Failed", "after"),
        _ => (Color::Muted, "Stopped", "after"),
    };
    let took = (subagent.completed_at.filter(|_| elapsed))
        .map(|end: Timestamp| tools::duration(end.0 - subagent.started_at.0));
    let label: SharedString = match took {
        Some(took) => format!("{label} {joined} {took}").into(),
        None => label.into(),
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_none()
                .size(px(7.))
                .rounded_full()
                .bg(color.hsla(cx)),
        )
        .child(
            Text::new(label)
                .size(TextSize::Small)
                .color(Color::Muted)
                .truncate(true),
        )
        .into_any_element()
}

fn switcher(
    shown: ItemId,
    all: &[SubagentState],
    cx: &Context<ThreadView>,
) -> Option<impl IntoElement> {
    let at = all.iter().position(|state| state.subagent.call == shown)?;
    if all.len() < 2 {
        return None;
    }
    let call = |ix: Option<usize>| Some(all.get(ix?)?.subagent.call);
    let (previous, next) = (call(at.checked_sub(1)), call(Some(at + 1)));
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(step(
                "subagent-previous",
                IconName::ChevronLeft,
                "Previous subagent",
                previous,
                cx,
            ))
            .child(
                Text::new(format!("{} of {}", at + 1, all.len()))
                    .size(TextSize::Small)
                    .color(Color::Muted),
            )
            .child(step(
                "subagent-next",
                IconName::ChevronRight,
                "Next subagent",
                next,
                cx,
            )),
    )
}

fn step(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    to: Option<ItemId>,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let hover = colors.hover;
    let button = div()
        .id(id)
        .debug_selector(|| id.into())
        .size(composer::CONTROL)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .child(
            Icon::new(icon)
                .icon_size(IconSize::Small)
                .text_color(colors.muted),
        );
    let Some(call) = to else {
        return button.opacity(0.4).into_any_element();
    };
    button
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_subagent(call, cx)))
        .with_tooltip(Tooltip::new(label).side(Side::Top))
        .into_any_element()
}
