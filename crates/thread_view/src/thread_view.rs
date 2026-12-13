use client::{Client, HostStore, ThreadStore};
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, div, px,
};
use protocol::ThreadId;
use ui::{Color, Text, TextSize};

/// One open thread. Holding it keeps the thread's stream subscribed: it owns the thread's
/// `ThreadStore`, which unsubscribes once the last handle goes.
pub struct ThreadView {
    thread_id: ThreadId,
    store: Entity<ThreadStore>,
    host_store: Entity<HostStore>,
    focus_handle: FocusHandle,
    _observers: [Subscription; 2],
}

impl ThreadView {
    pub fn new(thread_id: ThreadId, cx: &mut Context<Self>) -> Self {
        let client = Client::global(cx);
        let store = client.open_thread(thread_id, cx);
        let host_store = client.host_store();
        let _observers = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&host_store, |_, _, cx| cx.notify()),
        ];
        Self {
            thread_id,
            store,
            host_store,
            focus_handle: cx.focus_handle(),
            _observers,
        }
    }

    pub fn thread_id(&self) -> ThreadId {
        self.thread_id
    }

    pub fn store(&self) -> &Entity<ThreadStore> {
        &self.store
    }

    /// Moves focus to where you type a message. Until the composer exists, that's the view.
    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }
}

impl Focusable for ThreadView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ThreadView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .host_store
            .read(cx)
            .thread(self.thread_id)
            .map(|thread| thread.title.clone())
            .unwrap_or_default();
        let store = self.store.read(cx);
        let detail = if store.is_loading() {
            "Loading…".to_owned()
        } else {
            match store.items().len() {
                1 => "1 item".to_owned(),
                n => format!("{n} items"),
            }
        };

        div()
            .key_context("ThreadView")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .child(Text::new(title).weight(FontWeight::MEDIUM).truncate(true))
            .child(Text::new(detail).size(TextSize::Small).color(Color::Muted))
    }
}
