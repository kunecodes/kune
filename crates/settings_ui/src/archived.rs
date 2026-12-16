use std::rc::Rc;

use client::{Client, Hosts};
use gpui::{AnyElement, App, ElementId, IntoElement, ParentElement, Styled, TaskExt, div, px};
use protocol::{ThreadId, Timestamp};
use ui::{Button, ButtonVariant, Color, relative_time_long};

use crate::{
    OpenThreadHandler,
    categories::{Item, row_with_reset},
};

const KEYWORDS: [&str; 4] = ["archive", "unarchive", "restore", "thread"];

pub(crate) fn items(open: Option<&OpenThreadHandler>, cx: &App) -> Vec<Item> {
    let hosts = Hosts::global(cx).read(cx);
    let items: Vec<Item> = (hosts.clients())
        .flat_map(|client| {
            let host = client.host_store().read(cx);
            host.projects().iter().map(move |project| (host, project))
        })
        .flat_map(|(host, project)| {
            host.threads(project.id)
                .archived
                .into_iter()
                .map(|thread| {
                    let thread_id = thread.id;
                    let open = open.cloned();
                    Item {
                        label: thread.title.clone().into(),
                        keywords: KEYWORDS
                            .iter()
                            .map(|&word| word.into())
                            .chain([project.name.clone().into()])
                            .collect(),
                        section: Some(project.name.clone().into()),
                        row: Rc::new(move |cx| thread_row(thread_id, open.clone(), cx)),
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();
    if !items.is_empty() {
        return items;
    }
    vec![Item {
        label: "No archived threads".into(),
        keywords: KEYWORDS.iter().map(|&word| word.into()).collect(),
        section: None,
        row: Rc::new(|_| {
            row_with_reset(
                "No archived threads".into(),
                (
                    "Threads you archive from the sidebar show up here".into(),
                    Color::Muted,
                ),
                None,
                div(),
            )
        }),
    }]
}

fn thread_row(thread_id: ThreadId, open: Option<OpenThreadHandler>, cx: &App) -> AnyElement {
    let host = Client::for_thread(thread_id, cx).host_store().read(cx);
    let Some(thread) = host.thread(thread_id) else {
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
                        Client::for_thread(thread_id, cx)
                            .archive_thread(thread_id, false, cx)
                            .detach_and_log_err(cx);
                    }),
            ),
    )
}

fn button(kind: &str, thread_id: ThreadId) -> Button {
    Button::new(ElementId::Name(
        format!("settings-{kind}-{thread_id}").into(),
    ))
}
