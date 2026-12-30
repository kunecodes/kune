use client::ThreadStore;
use gpui::{
    Context, ElementId, InteractiveElement, ParentElement, Pixels, StatefulInteractiveElement,
    Styled, div, prelude::FluentBuilder, px,
};
use protocol::{BackgroundTask, HarnessId, ItemId, Timestamp, ToolKind};
use ui::{
    AnimatedHeight, Color, Icon, IconName, IconSize, Rows, ShelfLine, Spinner, Tooltip, inert,
};

use crate::{ThreadView, row_action::row_action, status, timeline::tool_icon, tools};

const ROW: Pixels = px(28.);
// More rows than this scroll.
const ROWS: f32 = 6.;

#[derive(Clone)]
pub(crate) struct Running {
    task: BackgroundTask,
    // What a subagent does now; a command with a description, itself.
    detail: Option<String>,
    // A subagent, for the user's yes.
    waits: bool,
    harness: Option<HarnessId>,
}

pub(crate) fn running(store: &ThreadStore, root: Option<&str>) -> Vec<(ItemId, Running)> {
    (store.background().iter())
        .map(|task| {
            let waits = waits(store, task);
            let running = Running {
                detail: detail(store, task, root).filter(|detail| *detail != task.label && !waits),
                waits,
                task: task.clone(),
                harness: (store.sessions().iter())
                    .find(|session| session.id == task.session_id)
                    .map(|session| session.harness.clone()),
            };
            (task.call, running)
        })
        .collect()
}

fn detail(store: &ThreadStore, task: &BackgroundTask, root: Option<&str>) -> Option<String> {
    if task.tool != ToolKind::Task {
        let command = tools::title(store.tool_call(task.call)?);
        return command.lines().next().map(str::to_owned);
    }
    Some(tools::subagent_preview(store.subagent(task.call)?, root))
}

fn waits(store: &ThreadStore, task: &BackgroundTask) -> bool {
    let Some(state) = store.subagent(task.call) else {
        return false;
    };
    let mut asked = (store.pending_approvals().iter()).filter_map(|approval| approval.item_id);
    asked.any(|id| state.items.iter().any(|item| item.id == id))
}

fn going(tasks: &Rows<ItemId, Running>) -> impl Iterator<Item = &Running> {
    (tasks.iter())
        .filter(|task| !task.leaving)
        .map(|task| &task.value)
}

// A single one is its own row, so there's nothing to open.
pub(crate) fn opens(tasks: &Rows<ItemId, Running>) -> bool {
    going(tasks).nth(1).is_some()
}

pub(crate) fn item(
    tasks: &Rows<ItemId, Running>,
    open: bool,
    // How much of the list shows.
    shown: f32,
    elapsed: bool,
    cx: &mut Context<ThreadView>,
) -> ShelfLine {
    let mark = || Spinner::new().size(IconSize::Small).color(Color::Muted);
    let several = opens(tasks);
    if !several
        && shown == 0.
        && let Some(running) = going(tasks).next()
    {
        let line = ShelfLine::with_mark("background-task", mark(), running.task.label.clone());
        return task_line(line.verb("Running"), running, elapsed, cx);
    }
    let names: Vec<&str> = going(tasks)
        .map(|running| running.task.label.as_str())
        .collect();
    let asking = match going(tasks).filter(|running| running.waits).count() {
        0 => None,
        1 => Some("1 needs approval".to_owned()),
        count => Some(format!("{count} need approval")),
    };
    let line = ShelfLine::with_mark("background-tasks", mark(), names.join(", "))
        .verb("Running")
        .when_some(asking, |line, asking| {
            line.colored_note(asking, Color::Warning)
        })
        .fold(
            shown,
            cx.listener(|this, _, _, cx| this.toggle_background(cx)),
        );
    if !open && shown == 0. {
        return line;
    }
    let rows: Vec<_> = (tasks.iter())
        .map(|task| {
            let call = task.key;
            let running = &task.value;
            let icon = match running.task.tool {
                ToolKind::Task => status::thread_icon(running.harness.as_ref()),
                tool => Icon::new(tool_icon(tool)).color(Color::Muted),
            };
            let icon = icon.icon_size(IconSize::Small);
            let id = format!("background-task-{call}");
            let line = ShelfLine::with_mark(id, icon, running.task.label.clone()).nested();
            let row = div()
                .debug_selector(|| "background-row".into())
                .opacity(task.shown)
                .child(task_line(line, running, elapsed, cx));
            let id = ElementId::Name(format!("background-row-{call}").into());
            inert(AnimatedHeight::shown(id, task.shown, row), task.leaving)
        })
        .collect();
    line.child(
        div()
            .id("background-rows")
            .pb(px(4.))
            .max_h(ROW * ROWS + px(4.))
            .overflow_y_scroll()
            .children(rows),
    )
}

fn task_line(
    line: ShelfLine,
    running: &Running,
    elapsed: bool,
    cx: &mut Context<ThreadView>,
) -> ShelfLine {
    let task = &running.task;
    let call = task.call;
    let stop = row_action(
        format!("background-stop-{call}"),
        IconName::StopFilled,
        Tooltip::new("Stop"),
        cx.listener(move |this, _, _, cx| this.stop_background(call, cx)),
    );
    line.when_some(running.detail.clone(), ShelfLine::detail)
        .when(elapsed, |line| {
            line.note(tools::rough_duration(
                Timestamp::now().0 - task.started_at.0,
            ))
        })
        .when(running.waits, |line| {
            line.colored_note("needs approval", Color::Warning)
        })
        .when(task.tool == ToolKind::Task, |line| {
            line.on_click(cx.listener(move |this, _, _, cx| this.open_subagent(call, cx)))
        })
        .action(
            div()
                .debug_selector(|| "background-stop".into())
                .child(stop),
        )
}
