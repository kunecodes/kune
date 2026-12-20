use client::{Client, Hosts, ThreadRef};
use gpui::{AnyElement, App, ElementId, IntoElement, ParentElement, Styled, TaskExt, div, px};
use protocol::Timestamp;
use ui::{Button, ButtonVariant, Color, IconName, relative_time_long};

use crate::{
    OpenThreadHandler,
    categories::{Item, empty_state, row_with_reset},
};

const KEYWORDS: [&str; 5] = ["archive", "unarchive", "restore", "thread", "done"];

// Every host's archived threads, by project; another host's projects say which host.
pub(crate) fn items(open: Option<&OpenThreadHandler>, cx: &App) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for client in Hosts::global(cx).read(cx).clients() {
        let host = client.host_store().read(cx);
        for project in host.projects() {
            let section = match client.is_local() {
                true => project.name.clone(),
                false => format!("{} · {}", project.name, client.host().name),
            };
            let project_ref = client.project_ref(project.id);
            items.extend(host.threads(project.id).archived.into_iter().map(|found| {
                let thread = client.thread_ref(found.id);
                let open = open.cloned();
                let keywords = (KEYWORDS.iter().map(|&word| word.into()))
                    .chain([project.name.clone().into()])
                    .collect();
                Item::build(found.title.clone(), keywords, move |cx| {
                    thread_row(thread, open.clone(), cx)
                })
                .in_section(Some(section.clone()))
                .in_project(project_ref)
            }));
        }
    }
    if !items.is_empty() {
        return items;
    }
    let keywords = KEYWORDS.iter().map(|&word| word.into()).collect();
    vec![Item::build("No archived threads", keywords, |cx| {
        empty_state(
            IconName::Archive,
            "No archived threads",
            "Threads you mark as done, or that get cleaned up, show up here",
            cx,
        )
    })]
}

fn thread_row(thread_id: ThreadRef, open: Option<OpenThreadHandler>, cx: &App) -> AnyElement {
    let Some(client) = Client::for_host(thread_id.host, cx) else {
        return div().into_any_element();
    };
    let host = client.host_store().read(cx);
    let Some(thread) = host.thread(thread_id.thread) else {
        return div().into_any_element();
    };
    let harness = host.harness(&thread.harness).map_or_else(
        || thread.harness.to_string(),
        |harness| harness.name.clone(),
    );
    let updated = relative_time_long(thread.updated_at.0, Timestamp::now().0);
    row_with_reset(
        thread.title.clone().into(),
        (
            format!("{harness} · Updated {updated}").into(),
            Color::Muted,
        ),
        None,
        div()
            .flex()
            .gap(px(8.))
            .children(open.map(|open| {
                button("open", thread_id)
                    .label("Open")
                    .variant(ButtonVariant::Ghost)
                    .on_click(move |_, window, cx| open(thread_id, window, cx))
            }))
            .child(
                button("unarchive", thread_id)
                    .label("Unarchive")
                    .on_click(move |_, _, cx| {
                        if let Some(client) = Client::for_host(thread_id.host, cx) {
                            (client.archive_thread(thread_id.thread, false, false, cx))
                                .detach_and_log_err(cx);
                        }
                    }),
            ),
    )
}

fn button(kind: &str, thread_id: ThreadRef) -> Button {
    Button::new(ElementId::Name(
        format!("settings-{kind}-{thread_id}").into(),
    ))
}
