use std::f32::consts::FRAC_PI_2;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Transformation, Window, div, prelude::FluentBuilder, px,
    radians, relative,
};
use markdown::{Markdown, MarkdownStyle, render_markdown};
use protocol::{ContentBlock, Item, ItemKind, ItemStatus, ToolCall, ToolKind};
use theme::ActiveTheme;
use ui::{Color, Icon, IconName, IconSize, Spinner, Text, TextSize};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub(crate) fn item_content(
    item: &Item,
    markdown: Option<&Markdown>,
    expanded: bool,
    awaiting_approval: bool,
    on_toggle: ClickHandler,
    cx: &App,
) -> AnyElement {
    match &item.kind {
        ItemKind::UserMessage { content } => user_message(content, cx),
        ItemKind::AssistantMessage { .. } => assistant_message(item, markdown, cx),
        ItemKind::Reasoning { .. } => reasoning(item, markdown, expanded, on_toggle, cx),
        ItemKind::ToolCall(call) => tool_call(call, item.status, awaiting_approval),
        ItemKind::Error { message } => error_banner(message, cx),
        ItemKind::Unknown => div().into_any_element(),
    }
}

fn user_message(content: &[ContentBlock], cx: &App) -> AnyElement {
    let text = content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            ContentBlock::Image { .. } => Some("[image]".to_owned()),
            ContentBlock::FileRef { path } => Some(path.to_string()),
            ContentBlock::Unknown => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    div()
        .flex()
        .justify_end()
        .child(
            div()
                .max_w(relative(0.8))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(12.))
                .bg(cx.theme().colors.raised)
                .border_1()
                .border_color(cx.theme().colors.border)
                .child(Text::new(text)),
        )
        .into_any_element()
}

fn assistant_message(item: &Item, markdown: Option<&Markdown>, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .text_color(cx.theme().colors.text)
        .children(markdown.map(|markdown| {
            render_markdown(
                markdown,
                format!("markdown-{}", item.id),
                MarkdownStyle::default(),
                cx,
            )
        }))
        .children(status_note(item.status))
        .into_any_element()
}

fn reasoning(
    item: &Item,
    markdown: Option<&Markdown>,
    expanded: bool,
    on_toggle: ClickHandler,
    cx: &App,
) -> AnyElement {
    let running = item.status == ItemStatus::InProgress;
    let chevron = Icon::new(IconName::ChevronRight)
        .icon_size(IconSize::XSmall)
        .color(Color::Muted);
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .id(ElementId::Name(format!("reasoning-{}", item.id).into()))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .on_click(on_toggle)
                .child(if running {
                    Spinner::new()
                        .size(IconSize::Small)
                        .color(Color::Muted)
                        .into_any_element()
                } else {
                    Icon::new(IconName::Lightbulb)
                        .icon_size(IconSize::Small)
                        .color(Color::Muted)
                        .into_any_element()
                })
                .child(
                    Text::new("Thinking…")
                        .size(TextSize::Small)
                        .color(Color::Muted),
                )
                .child(if expanded {
                    chevron.transform(Transformation::rotate(radians(FRAC_PI_2)))
                } else {
                    chevron
                }),
        )
        .when_some(markdown.filter(|_| expanded), |this, markdown| {
            let style = MarkdownStyle {
                text_size: TextSize::Small.px(),
            };
            this.child(div().pl(px(20.)).text_color(cx.theme().colors.muted).child(
                render_markdown(markdown, format!("markdown-{}", item.id), style, cx),
            ))
        })
        .into_any_element()
}

fn tool_call(call: &ToolCall, status: ItemStatus, awaiting_approval: bool) -> AnyElement {
    let title = if call.title.is_empty() {
        call.name.clone()
    } else {
        call.title.clone()
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            Icon::new(tool_icon(call.tool))
                .icon_size(IconSize::Small)
                .color(Color::Muted),
        )
        .child(
            div().flex_1().min_w_0().child(
                Text::new(title)
                    .size(TextSize::Small)
                    .monospace(call.tool == ToolKind::Shell)
                    .truncate(true),
            ),
        )
        .child(if awaiting_approval && status == ItemStatus::InProgress {
            Icon::new(IconName::Danger)
                .icon_size(IconSize::Small)
                .color(Color::Warning)
                .into_any_element()
        } else {
            tool_status(status)
        })
        .into_any_element()
}

fn tool_icon(kind: ToolKind) -> IconName {
    match kind {
        ToolKind::Shell => IconName::ToolShell,
        ToolKind::Read => IconName::ToolRead,
        ToolKind::Edit => IconName::ToolEdit,
        ToolKind::Write => IconName::ToolWrite,
        ToolKind::Search => IconName::Search,
        ToolKind::Fetch => IconName::ToolFetch,
        ToolKind::Task => IconName::ToolTask,
        ToolKind::Other => IconName::ToolOther,
    }
}

fn tool_status(status: ItemStatus) -> AnyElement {
    let icon = |name, color| {
        Icon::new(name)
            .icon_size(IconSize::Small)
            .color(color)
            .into_any_element()
    };
    match status {
        ItemStatus::InProgress => Spinner::new()
            .size(IconSize::Small)
            .color(Color::Muted)
            .into_any_element(),
        ItemStatus::Completed => icon(IconName::Check, Color::Success),
        ItemStatus::Failed => icon(IconName::WindowClose, Color::Danger),
        ItemStatus::Interrupted => icon(IconName::Stop, Color::Muted),
        ItemStatus::Unknown => div().into_any_element(),
    }
}

fn status_note(status: ItemStatus) -> Option<Text> {
    let note = match status {
        ItemStatus::Interrupted => "Interrupted",
        ItemStatus::Failed => "Failed",
        _ => return None,
    };
    Some(Text::new(note).size(TextSize::XSmall).color(Color::Muted))
}

fn error_banner(message: &str, cx: &App) -> AnyElement {
    let danger = cx.theme().colors.danger;
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .bg(danger.opacity(0.1))
        .border_1()
        .border_color(danger.opacity(0.4))
        .child(
            Icon::new(IconName::Danger)
                .icon_size(IconSize::Small)
                .color(Color::Danger),
        )
        .child(
            div().flex_1().min_w_0().child(
                Text::new(message.to_owned())
                    .size(TextSize::Small)
                    .color(Color::Danger),
            ),
        )
        .into_any_element()
}
