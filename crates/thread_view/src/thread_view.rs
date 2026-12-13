use std::collections::HashSet;

use client::{Client, ConnectionStatus, HostStore, ThreadStore, ThreadStoreEvent};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, FollowMode,
    FontWeight, InteractiveElement, IntoElement, ListAlignment, ListState, ParentElement, Pixels,
    Render, Styled, Subscription, Window, div, list, prelude::FluentBuilder, px,
};
use protocol::{ContentBlock, DEFAULT_THREAD_TITLE, HarnessId, ItemId, ItemKind, ThreadId};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, IconName, IconSize, Side, Spinner, Text, TextInput,
    TextInputEvent, TextSize, Tooltip, TooltipExt,
};

use crate::{CONTEXT, Interrupt, items::item_content, title::title_from_message};

const COLUMN_WIDTH: Pixels = px(760.);
const SIDE_PADDING: Pixels = px(20.);

/// One open thread: the timeline and the composer. Holding it keeps the thread's stream
/// subscribed: it owns the thread's `ThreadStore`, which unsubscribes once the last handle goes.
pub struct ThreadView {
    thread_id: ThreadId,
    store: Entity<ThreadStore>,
    host_store: Entity<HostStore>,
    status: Entity<ConnectionStatus>,
    list: ListState,
    composer: Entity<TextInput>,
    /// Reasoning items shown open.
    expanded: HashSet<ItemId>,
    /// A `SendMessage` is on its way.
    sending: bool,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ThreadView {
    pub fn new(thread_id: ThreadId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let client = Client::global(cx);
        let store = client.open_thread(thread_id, cx);
        let host_store = client.host_store();
        let status = client.status();

        let list = ListState::new(
            store.read(cx).items().len(),
            ListAlignment::Bottom,
            px(1024.),
        );
        list.set_follow_mode(FollowMode::Tail);
        // The jump-to-bottom button depends on the scroll position.
        let view = cx.entity().downgrade();
        list.set_scroll_handler(move |_, _, cx| {
            view.update(cx, |_, cx| cx.notify()).ok();
        });

        let composer = cx.new(|cx| {
            TextInput::new(window, cx)
                .multiline(true)
                .min_rows(1)
                .max_rows(10)
                .submit_on_enter(true)
                .bordered(false)
                .filled(false)
                .placeholder("Message")
        });

        let _subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&store, Self::on_store_event),
            cx.observe(&host_store, |_, _, cx| cx.notify()),
            cx.observe(&status, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submitted => this.send(window, cx),
                    TextInputEvent::Changed => cx.notify(),
                    _ => {}
                },
            ),
        ];

        Self {
            thread_id,
            store,
            host_store,
            status,
            list,
            composer,
            expanded: HashSet::new(),
            sending: false,
            focus_handle: cx.focus_handle(),
            _subscriptions,
        }
    }

    pub fn thread_id(&self) -> ThreadId {
        self.thread_id
    }

    pub fn store(&self) -> &Entity<ThreadStore> {
        &self.store
    }

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.composer.focus_handle(cx), cx);
    }

    fn on_store_event(
        &mut self,
        store: Entity<ThreadStore>,
        event: &ThreadStoreEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            ThreadStoreEvent::Reset => self.list.reset(store.read(cx).items().len()),
            ThreadStoreEvent::ItemsInserted { range } => {
                self.list.splice(range.start..range.start, range.len())
            }
            ThreadStoreEvent::ItemChanged { index } => self.list.splice(*index..*index + 1, 1),
        }
    }

    fn turn_running(&self, cx: &App) -> bool {
        self.store.read(cx).active_turn().is_some()
    }

    fn can_send(&self, cx: &App) -> bool {
        !self.sending && !self.turn_running(cx) && !self.composer.read(cx).value().trim().is_empty()
    }

    /// Sends the composer's text. Typing goes on during a turn, but sending waits for it to
    /// end: the host refuses `SendMessage` while a turn runs.
    fn send(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send(cx) {
            return;
        }
        let text = self.composer.read(cx).value().trim().to_owned();
        let first_message = !self
            .store
            .read(cx)
            .items()
            .iter()
            .any(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
        let untitled = self
            .host_store
            .read(cx)
            .thread(self.thread_id)
            .is_some_and(|thread| thread.title == DEFAULT_THREAD_TITLE);
        let title = (first_message && untitled)
            .then(|| title_from_message(&text))
            .flatten();

        self.composer
            .update(cx, |composer, cx| composer.set_text("", cx));
        self.sending = true;
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();

        let thread_id = self.thread_id;
        let content = vec![ContentBlock::Text { text: text.clone() }];
        let sent = Client::global(cx).send_message(thread_id, content, cx);
        cx.spawn(async move |this, cx| {
            let result = sent.await;
            this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(()) => {
                        if let Some(title) = title {
                            rename(thread_id, title, cx);
                        }
                    }
                    Err(err) => {
                        tracing::warn!(%thread_id, "couldn't send the message: {err}");
                        // Give the text back, unless something new was typed meanwhile.
                        this.composer.update(cx, |composer, cx| {
                            if composer.value().is_empty() {
                                composer.set_text(text, cx);
                            }
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn interrupt(&mut self, _: &Interrupt, _: &mut Window, cx: &mut Context<Self>) {
        if !self.turn_running(cx) {
            cx.propagate();
            return;
        }
        self.stop(cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let thread_id = self.thread_id;
        let interrupted = Client::global(cx).interrupt(thread_id, cx);
        cx.spawn(async move |_, _| {
            if let Err(err) = interrupted.await {
                tracing::warn!(%thread_id, "couldn't interrupt the turn: {err}");
            }
        })
        .detach();
    }

    fn toggle_reasoning(&mut self, id: ItemId, cx: &mut Context<Self>) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        let items = self.store.read(cx).items();
        if let Some(ix) = items.iter().position(|item| item.id == id) {
            self.list.splice(ix..ix + 1, 1);
        }
        cx.notify();
    }

    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let count = store.items().len();
        let Some(item) = store.items().get(ix) else {
            return div().into_any_element();
        };
        let id = item.id;
        let on_toggle = Box::new(cx.listener(move |this, _, _, cx| this.toggle_reasoning(id, cx)));
        let content = item_content(item, self.expanded.contains(&id), on_toggle, cx);
        column(content)
            .pt(if ix == 0 { px(20.) } else { px(6.) })
            .pb(if ix + 1 == count { px(20.) } else { px(6.) })
            .into_any_element()
    }

    fn timeline(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        if store.is_loading() {
            return centered(Spinner::new().size(IconSize::Large).color(Color::Muted));
        }
        if store.items().is_empty() {
            return self.empty_state(cx);
        }
        let away_from_end = self.list.is_scrolled_to_end() == Some(false);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list(self.list.clone(), cx.processor(Self::render_row)).size_full())
            .when(away_from_end, |this| {
                this.child(
                    div()
                        .absolute()
                        .bottom(px(12.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(
                            Button::new("jump-to-bottom")
                                .icon(IconName::ArrowDown)
                                .size(ButtonSize::Small)
                                .with_tooltip(Tooltip::new("Jump to bottom"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.list.set_follow_mode(FollowMode::Tail);
                                    cx.notify();
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn empty_state(&self, cx: &App) -> AnyElement {
        let thread = self.host_store.read(cx).thread(self.thread_id);
        let harness = thread.map_or_else(String::new, |thread| harness_name(&thread.harness));
        let place = match thread.and_then(|thread| thread.worktree.as_ref()) {
            Some(worktree) => format!("On branch {}, in its own worktree", worktree.branch),
            None => "In the project folder".to_owned(),
        };
        centered(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(
                    Text::new(harness)
                        .size(TextSize::Large)
                        .weight(FontWeight::MEDIUM),
                )
                .child(Text::new(place).size(TextSize::Small).color(Color::Muted))
                .child(
                    div().pt(px(12.)).child(
                        Text::new("Send a message to start")
                            .size(TextSize::Small)
                            .color(Color::Muted),
                    ),
                ),
        )
    }

    /// Only while not connected.
    fn connection_banner(&self, cx: &App) -> Option<AnyElement> {
        let (color, label) = match self.status.read(cx) {
            ConnectionStatus::Connected { .. } => return None,
            ConnectionStatus::Connecting => (Color::Warning, "Connecting to the host…".to_owned()),
            ConnectionStatus::Reconnecting { attempt } => (
                Color::Warning,
                format!("Connection lost. Reconnecting (attempt {attempt})…"),
            ),
            ConnectionStatus::Disconnected { error } => {
                (Color::Danger, format!("Disconnected: {error}"))
            }
        };
        let hsla = color.hsla(cx);
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(hsla.opacity(0.1))
                .border_1()
                .border_color(hsla.opacity(0.4))
                .child(div().flex_none().size(px(7.)).rounded_full().bg(hsla))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Text::new(label).size(TextSize::Small).truncate(true)),
                )
                .into_any_element(),
        )
    }

    fn composer_box(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let button = if self.turn_running(cx) {
            let tooltip = Tooltip::new("Stop");
            let tooltip = match keymap::keys_for(&Interrupt, cx) {
                Some(keys) => tooltip.keybinding(keys),
                None => tooltip,
            };
            Button::new("composer-stop")
                .icon(IconName::Stop)
                .size(ButtonSize::Small)
                .with_tooltip(tooltip.side(Side::Top))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        } else {
            Button::new("composer-send")
                .icon(IconName::ArrowUp)
                .size(ButtonSize::Small)
                .variant(ButtonVariant::Accent)
                .disabled(!self.can_send(cx))
                .loading(self.sending)
                .with_tooltip(Tooltip::new("Send").keybinding("enter").side(Side::Top))
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
        };

        column(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(self.connection_banner(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .p(px(8.))
                        .rounded(px(12.))
                        .bg(colors.raised)
                        .border_1()
                        .border_color(colors.border)
                        .child(self.composer.clone())
                        .child(div().flex().justify_end().child(button)),
                ),
        )
        .flex_none()
        .pb(px(16.))
        .into_any_element()
    }
}

impl Focusable for ThreadView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ThreadView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::interrupt))
            .size_full()
            .flex()
            .flex_col()
            .child(self.timeline(cx))
            .child(self.composer_box(cx))
    }
}

/// A full-width row with `content` in the centered reading column.
fn column(content: impl IntoElement) -> Div {
    div()
        .w_full()
        .flex()
        .justify_center()
        .px(SIDE_PADDING)
        .child(div().w_full().max_w(COLUMN_WIDTH).child(content))
}

fn centered(content: impl IntoElement) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .child(content)
        .into_any_element()
}

fn harness_name(id: &HarnessId) -> String {
    match id.as_str() {
        "claude_code" => "Claude Code".to_owned(),
        "codex" => "Codex".to_owned(),
        other => other.to_owned(),
    }
}

fn rename(thread_id: ThreadId, title: String, cx: &mut App) {
    let renamed = Client::global(cx).rename_thread(thread_id, title, cx);
    cx.spawn(async move |_| {
        if let Err(err) = renamed.await {
            tracing::warn!(%thread_id, "couldn't title the thread: {err}");
        }
    })
    .detach();
}
