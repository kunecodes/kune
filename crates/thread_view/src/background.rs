use client::ThreadStore;
use gpui::{
    Context, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use protocol::{BackgroundTask, HarnessId, ItemId, Timestamp, ToolKind};
use theme::ActiveTheme;
use ui::{
    AnimatedHeight, Button, ButtonSize, ButtonVariant, Color, Icon, IconName, IconSize, Rows,
    ShelfItem, Spinner, Text, TextSize, Tooltip, TooltipExt, inert, keep_press,
};

use crate::{
    ThreadView, status,
    timeline::{faint, tool_icon},
    tools,
};

const ROW: Pixels = px(32.);
// More rows than this scroll.
const ROWS: f32 = 6.;

#[derive(Clone)]
pub(crate) struct Running {
    task: BackgroundTask,
    // What a subagent does now; a command with a description, itself.
    detail: Option<String>,
    harness: Option<HarnessId>,
}

pub(crate) fn running(store: &ThreadStore, root: Option<&str>) -> Vec<(ItemId, Running)> {
    (store.background().iter())
        .map(|task| {
            let running = Running {
                detail: detail(store, task, root).filter(|detail| *detail != task.label),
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
        let command = tools::title(store.subagent_call(task.call)?);
        return command.lines().next().map(str::to_owned);
    }
    let state = store.subagent(task.call)?;
    let asked = (store.pending_approvals().iter()).filter_map(|approval| approval.item_id);
    let waits = |id: ItemId| state.items.iter().any(|item| item.id == id);
    Some(match asked.into_iter().any(waits) {
        true => "Waiting for you".to_owned(),
        false => tools::subagent_preview(state, root),
    })
}

pub(crate) fn item(
    tasks: &Rows<ItemId, Running>,
    open: bool,
    // How much of the list does.
    shown: f32,
    elapsed: bool,
    cx: &mut Context<ThreadView>,
) -> ShelfItem {
    let mark = Spinner::new().size(IconSize::Small).color(Color::Muted);
    let running = tasks.iter().filter(|task| !task.leaving).count();
    let title = format!("{running} running in the background");
    let item = ShelfItem::with_mark(mark, title).fold(
        "background-tasks",
        shown,
        cx.listener(|this, _, _, cx| this.toggle_background(cx)),
    );
    if !open && shown == 0. {
        return item;
    }
    let rows: Vec<_> = (tasks.iter())
        .map(|task| {
            let row = div()
                .opacity(task.shown)
                .child(row(task.value.clone(), elapsed, cx));
            let id = ElementId::Name(format!("background-row-{}", task.key).into());
            inert(AnimatedHeight::shown(id, task.shown, row), task.leaving)
        })
        .collect();
    item.child(
        div()
            .id("background-rows")
            .py(px(4.))
            .max_h(ROW * ROWS + px(8.))
            .overflow_y_scroll()
            .children(rows),
    )
}

fn row(running: Running, elapsed: bool, cx: &mut Context<ThreadView>) -> impl IntoElement + use<> {
    let Running {
        task,
        detail,
        harness,
    } = running;
    let call = task.call;
    let subagent = task.tool == ToolKind::Task;
    let icon = match subagent {
        true => status::thread_icon(harness.as_ref()),
        false => Icon::new(tool_icon(task.tool))
            .icon_size(IconSize::Small)
            .color(Color::Muted),
    };
    let hover = cx.theme().colors.hover.opacity(0.6);
    let detail = div().flex_1().min_w_0().children(detail.map(|detail| {
        div()
            .truncate()
            .text_size(TextSize::Small.px())
            .text_color(faint(cx))
            .child(detail)
    }));
    let took = elapsed.then(|| {
        div()
            .flex_none()
            .text_size(TextSize::Small.px())
            .text_color(faint(cx))
            .child(tools::duration(Timestamp::now().0 - task.started_at.0))
    });
    let stop = Button::new(ElementId::Name(format!("background-stop-{call}").into()))
        .icon(IconName::StopFilled)
        .size(ButtonSize::XSmall)
        .variant(ButtonVariant::Ghost)
        .on_click(cx.listener(move |this, _, _, cx| {
            // The row under it opens the subagent.
            cx.stop_propagation();
            this.stop_background(call, cx)
        }))
        .with_tooltip(Tooltip::new("Stop").side(ui::Side::Top));
    div()
        .id(ElementId::Name(format!("background-task-{call}").into()))
        .debug_selector(|| "background-task".into())
        .flex_none()
        .h(ROW)
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .whitespace_nowrap()
        .when(subagent, |row| {
            keep_press(row)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| this.open_subagent(call, cx)))
        })
        .child(icon)
        .child(
            div()
                .min_w_0()
                .child(Text::new(task.label).size(TextSize::Small).truncate(true)),
        )
        .child(detail)
        .children(took)
        .child(keep_press(
            div()
                .debug_selector(|| "background-stop".into())
                .child(stop),
        ))
}
