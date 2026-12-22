use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, div, px,
};
use protocol::{Goal, GoalCheck, GoalVerdict, HarnessId, Item, Timestamp};
use ui::{
    Button, ButtonSize, ButtonVariant, Color, Icon, IconName, IconSize, LabeledDivider, ShelfItem,
    Text, TextSize, Tooltip, TooltipExt, keep_press,
};

use crate::{ThreadView, timeline::timeline_marker, tools};

// A condition can be thousands of characters.
const MAX_BODY: Pixels = px(180.);
// Of a check the agent goes on from; how a goal ended is shown whole.
const REASON_LINES: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pursuit {
    Working,
    // On something in the background, which the agent goes on from by itself.
    Waiting,
    // Until the next message.
    Paused,
}

impl Pursuit {
    pub(crate) fn of(working: bool, background: bool, harness: Option<&HarnessId>) -> Self {
        match working {
            true => Self::Working,
            // Codex starts no turn when background work ends.
            false if background && harness != Some(&HarnessId::CODEX) => Self::Waiting,
            false => Self::Paused,
        }
    }
}

fn checks(count: u32) -> String {
    match count {
        1 => "1 check".to_owned(),
        count => format!("{count} checks"),
    }
}

pub(crate) fn item(
    goal: &Goal,
    pursuit: Pursuit,
    open: bool,
    // How much of its body does.
    shown: f32,
    elapsed: bool,
    cx: &mut Context<ThreadView>,
) -> ShelfItem {
    let (title, color) = match pursuit {
        Pursuit::Working | Pursuit::Waiting => ("Goal", Color::Accent),
        Pursuit::Paused => ("Goal paused", Color::Muted),
    };
    let mark = Icon::new(IconName::Target)
        .icon_size(IconSize::Small)
        .color(color);
    let checked = (goal.checks > 0).then(|| checks(goal.checks));
    let took = (elapsed && pursuit != Pursuit::Paused)
        .then(|| tools::duration(Timestamp::now().0 - goal.started_at.0));
    let facts: Vec<String> = checked.into_iter().chain(took).collect();
    let tooltip = match pursuit {
        Pursuit::Working => "Stop and clear the goal",
        Pursuit::Waiting | Pursuit::Paused => "Clear the goal",
    };
    let clear = Button::new("goal-clear")
        .icon(IconName::WindowClose)
        .size(ButtonSize::XSmall)
        .variant(ButtonVariant::Ghost)
        .on_click(cx.listener(|this, _, _, cx| {
            // The row under it opens.
            cx.stop_propagation();
            this.clear_goal(cx)
        }))
        .with_tooltip(Tooltip::new(tooltip).side(ui::Side::Top));
    let end = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            Text::new(facts.join(" · "))
                .size(TextSize::Small)
                .color(Color::Muted),
        )
        .child(keep_press(
            div().debug_selector(|| "goal-clear".into()).child(clear),
        ));
    let item = ShelfItem::with_mark(mark, title)
        .detail(first_line(&goal.condition))
        .end(end)
        .fold(
            "goal",
            shown,
            cx.listener(|this, _, _, cx| this.toggle_goal(cx)),
        );
    if !open && shown == 0. {
        return item;
    }
    let reason = goal.reason.as_ref().map(|reason| {
        Text::new(format!("Last check: {reason}"))
            .size(TextSize::Small)
            .color(Color::Muted)
    });
    item.child(
        div()
            .id("goal-body")
            .debug_selector(|| "goal-body".into())
            .px(px(12.))
            .py(px(10.))
            .max_h(MAX_BODY)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(Text::new(goal.condition.clone()).size(TextSize::Small))
            .children(reason),
    )
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

pub(crate) fn marker(item: &Item, check: &GoalCheck, elapsed: bool) -> AnyElement {
    let (label, icon, color) = match check.verdict {
        GoalVerdict::NotMet => ("Goal not met yet", IconName::Target, Color::Muted),
        GoalVerdict::Met => ("Goal reached", IconName::CheckCircle, Color::Success),
        GoalVerdict::Impossible => (
            "Goal can't be reached",
            IconName::DangerCircle,
            Color::Danger,
        ),
        GoalVerdict::Blocked => ("Goal needs your help", IconName::Target, Color::Warning),
        GoalVerdict::Unknown => ("Goal checked", IconName::Target, Color::Muted),
    };
    let mut divider = LabeledDivider::new(format!("goal-{}", item.id), label)
        .icon(icon)
        .icon_color(color);
    if let Some(count) = check.checks.filter(|count| *count > 0) {
        divider = divider.detail(checks(count));
    }
    if let Some(ms) = check.duration_ms.filter(|_| elapsed) {
        divider = divider.detail(tools::duration(ms as i64));
    }
    let reason = check.reason.clone().map(|reason| {
        let reason = div()
            .px(px(32.))
            .pb(px(8.))
            .text_center()
            .child(Text::new(reason).size(TextSize::Small).color(Color::Muted));
        match check.verdict {
            GoalVerdict::NotMet => reason.line_clamp(REASON_LINES),
            _ => reason,
        }
    });
    div()
        .debug_selector(|| "goal-checked".into())
        .child(timeline_marker(divider))
        .children(reason)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_goal_waits_only_for_what_its_agent_goes_on_from() {
        let of = |working, background, harness| Pursuit::of(working, background, Some(&harness));
        assert!(of(true, true, HarnessId::CODEX) == Pursuit::Working);
        assert!(of(false, true, HarnessId::CLAUDE_CODE) == Pursuit::Waiting);
        assert!(of(false, true, HarnessId::CODEX) == Pursuit::Paused);
        assert!(of(false, false, HarnessId::CLAUDE_CODE) == Pursuit::Paused);
    }
}
