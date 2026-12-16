use std::sync::Arc;

use client::Client;
use gpui::{
    AnyElement, App, FontWeight, Image, IntoElement, ParentElement, Styled, StyledImage, div, img,
    px,
};
use protocol::{HarnessInfo, Thread, ThreadId, ThreadStatus, Timestamp};
use thread_view::ThreadStatusIcon;
use ui::{Color, Divider, HoverCard, Icon, IconName, IconSize, Text, TextSize};

use crate::relative_time::relative_time_long;

pub(crate) fn thread_card(thread_id: ThreadId, project_icon: Option<Arc<Image>>) -> HoverCard {
    HoverCard::new(move |_, cx| content(thread_id, project_icon.clone(), cx))
}

struct Details {
    title: String,
    status: Option<(ThreadStatusIcon, &'static str, Color)>,
    updated: String,
    rows: Vec<(AnyElement, String)>,
}

fn details(thread_id: ThreadId, project_icon: Option<Arc<Image>>, cx: &App) -> Option<Details> {
    let store = Client::global(cx).host_store().read(cx);
    let thread = store.thread(thread_id)?;
    let harness = store.harness(&thread.harness);

    let status_icon = ThreadStatusIcon::new(thread.status).harness(thread.harness.clone());
    let status = match thread.status {
        ThreadStatus::Running => Some((status_icon, "Working", Color::Default)),
        ThreadStatus::AwaitingApproval => Some((status_icon, "Waiting for you", Color::Warning)),
        ThreadStatus::Errored => Some((status_icon, "Errored", Color::Danger)),
        ThreadStatus::Idle | ThreadStatus::Unknown if thread.archived => {
            Some((status_icon, "Archived", Color::Muted))
        }
        ThreadStatus::Idle | ThreadStatus::Unknown => None,
    };

    let mut rows = Vec::new();
    if let Some(project) = store.project(thread.project_id) {
        rows.push((project_mark(project_icon), project.name.clone()));
    }
    if let Some(worktree) = &thread.worktree {
        rows.push((
            muted_icon(IconName::GitBranch).into_any_element(),
            worktree.branch.clone(),
        ));
    }
    let model = model_text(thread, harness)
        .unwrap_or_else(|| harness.map_or_else(|| thread.harness.to_string(), |h| h.name.clone()));
    rows.push((
        model_picker::harness_mark(&thread.harness).into_any_element(),
        model,
    ));

    Some(Details {
        title: thread.title.clone(),
        status,
        updated: format!(
            "Updated {}",
            relative_time_long(thread.updated_at, Timestamp::now())
        ),
        rows,
    })
}

fn model_text(thread: &Thread, harness: Option<&HarnessInfo>) -> Option<String> {
    let Some(harness) = harness else {
        return thread.config.model.clone();
    };
    let config = harness.fit(&thread.config);
    let label = harness
        .model(&config)
        .map(|model| model.label.clone())
        .or(config.model)?;
    let mut parts = vec![label];
    parts.extend(
        config
            .effort
            .map(|effort| model_picker::effort_label(effort).to_owned()),
    );
    if config.fast_mode {
        parts.push("Fast".to_owned());
    }
    Some(parts.join(" · "))
}

fn muted_icon(name: IconName) -> Icon {
    Icon::new(name)
        .icon_size(IconSize::Small)
        .color(Color::Muted)
}

fn project_mark(image: Option<Arc<Image>>) -> AnyElement {
    match image {
        Some(image) => img(image)
            .size(px(14.))
            .rounded(px(3.))
            .with_fallback(|| muted_icon(IconName::Folder).into_any_element())
            .into_any_element(),
        None => muted_icon(IconName::Folder).into_any_element(),
    }
}

fn content(thread_id: ThreadId, project_icon: Option<Arc<Image>>, cx: &mut App) -> AnyElement {
    let Some(details) = details(thread_id, project_icon, cx) else {
        return div().into_any_element();
    };

    let meta = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .children(details.status.map(|(icon, label, color)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(icon)
                .child(Text::new(label).size(TextSize::XSmall).color(color))
                .child(Text::new("·").size(TextSize::XSmall).color(Color::Muted))
        }))
        .child(
            Text::new(details.updated)
                .size(TextSize::XSmall)
                .color(Color::Muted),
        );

    let header = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(12.))
        .pt(px(10.))
        .pb(px(10.))
        .child(
            Text::new(details.title)
                .size(TextSize::Medium)
                .weight(FontWeight::MEDIUM),
        )
        .child(meta);

    let rows = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(12.))
        .pt(px(8.))
        .pb(px(10.))
        .children(details.rows.into_iter().map(|(icon, value)| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Text::new(value).size(TextSize::Small).truncate(true)),
                )
        }));

    div()
        .flex()
        .flex_col()
        .child(header)
        .child(Divider::horizontal())
        .child(rows)
        .into_any_element()
}
