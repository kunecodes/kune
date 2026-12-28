use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use protocol::{Goal, GoalCheck, GoalVerdict, HarnessId, Item, Timestamp};
use ui::{Color, IconName, LabeledDivider, ShelfLine, Text, TextSize, Tooltip};

use crate::{ThreadView, row_action::row_action, timeline::timeline_marker, tools};

const MAX_REASON: Pixels = px(120.);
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
) -> ShelfLine {
    let paused = pursuit == Pursuit::Paused;
    let condition = match open {
        true => goal.condition.trim().to_owned(),
        false => first_line(&goal.condition),
    };
    let tooltip = match pursuit {
        Pursuit::Working => "Stop and clear the goal",
        Pursuit::Waiting | Pursuit::Paused => "Clear the goal",
    };
    let clear = row_action(
        "goal-clear",
        IconName::WindowClose,
        Tooltip::new(tooltip),
        cx.listener(|this, _, _, cx| this.clear_goal(cx)),
    );
    let line = ShelfLine::new("goal", IconName::Flag, "Goal", condition)
        .whole(open)
        .fold(shown, cx.listener(|this, _, _, cx| this.toggle_goal(cx)))
        .action(clear)
        .map(|line| match paused {
            true => line.title_color(Color::Muted).note("paused"),
            false => line
                .when(goal.checks > 0, |line| line.note(checks(goal.checks)))
                .when(elapsed, |line| {
                    let took = Timestamp::now().0 - goal.started_at.0;
                    line.note(tools::rough_duration(took))
                }),
        });
    let reason = (goal.reason.clone()).filter(|_| open || shown > 0.);
    line.children(reason.map(|reason| {
        div()
            .id("goal-body")
            .debug_selector(|| "goal-body".into())
            .pl(px(34.))
            .pr(px(12.))
            .pb(px(9.))
            .max_h(MAX_REASON)
            .overflow_y_scroll()
            .child(Text::new(reason).color(Color::Muted))
    }))
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

pub(crate) fn marker(item: &Item, check: &GoalCheck, elapsed: bool) -> AnyElement {
    let (label, icon, color) = match check.verdict {
        GoalVerdict::NotMet => ("Goal not met yet", IconName::Flag, Color::Muted),
        GoalVerdict::Met => ("Goal reached", IconName::CheckCircle, Color::Success),
        GoalVerdict::Impossible => (
            "Goal can't be reached",
            IconName::DangerCircle,
            Color::Danger,
        ),
        GoalVerdict::Blocked => ("Goal needs your help", IconName::Flag, Color::Warning),
        GoalVerdict::Unknown => ("Goal checked", IconName::Flag, Color::Muted),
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
