use client::{Client, ConnectionStatus, HostStore};
use gpui::{
    Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use ui::{Color, Text, TextSize};

/// A stand-in for the real sidebar: the connection status, then every project with its
/// threads, straight from the `HostStore`.
pub struct ProjectList {
    host_store: Entity<HostStore>,
    status: Entity<ConnectionStatus>,
    _observers: [Subscription; 2],
}

impl ProjectList {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let client = Client::global(cx);
        let host_store = client.host_store();
        let status = client.status();
        let _observers = [
            cx.observe(&host_store, |_, _, cx| cx.notify()),
            cx.observe(&status, |_, _, cx| cx.notify()),
        ];
        Self {
            host_store,
            status,
            _observers,
        }
    }
}

impl Render for ProjectList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (dot, label) = match self.status.read(cx) {
            ConnectionStatus::Connecting => (Color::Warning, "Connecting…".to_owned()),
            ConnectionStatus::Connected { host_name, .. } => (Color::Success, host_name.clone()),
            ConnectionStatus::Reconnecting { attempt } => {
                (Color::Warning, format!("Reconnecting (attempt {attempt})…"))
            }
            ConnectionStatus::Disconnected { error } => (Color::Danger, error.to_string()),
        };
        let status = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .pb(px(8.))
            .child(
                div()
                    .flex_none()
                    .size(px(8.))
                    .rounded_full()
                    .bg(dot.hsla(cx)),
            )
            .child(
                Text::new(label)
                    .size(TextSize::Small)
                    .color(Color::Muted)
                    .truncate(true),
            );

        let store = self.host_store.read(cx);
        let mut list = div()
            .id("project-list")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(10.))
            .child(status);
        if !store.is_loaded() {
            return list.child(muted("Loading…"));
        }
        if store.projects().is_empty() {
            return list.child(muted(
                "No projects. Run “Add project…” from the command palette.",
            ));
        }
        for project in store.projects() {
            let threads = store.threads(project.id);
            list = list
                .child(
                    div().pt(px(6.)).child(
                        Text::new(project.name.clone())
                            .size(TextSize::Small)
                            .weight(FontWeight::MEDIUM)
                            .truncate(true),
                    ),
                )
                .children(threads.active.iter().map(|thread| {
                    div().pl(px(10.)).child(
                        Text::new(thread.title.clone())
                            .size(TextSize::Small)
                            .color(Color::Muted)
                            .truncate(true),
                    )
                }));
            if !threads.archived.is_empty() {
                let archived = format!("{} archived", threads.archived.len());
                list = list.child(div().pl(px(10.)).child(muted(archived)));
            }
        }
        list
    }
}

fn muted(text: impl Into<gpui::SharedString>) -> Text {
    Text::new(text).size(TextSize::Small).color(Color::Muted)
}
