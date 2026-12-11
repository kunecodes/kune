use gpui::{
    Action, AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;
use ui::{
    Color, IconName, InputSize, Kbd, KbdSize, Scrollbar, Text, TextInput, TextInputEvent, TextSize,
};

use crate::{CONTEXT, DismissHandler, SelectFirst, SelectLast, SelectNext, SelectPrev};

const LIST_MAX_HEIGHT: Pixels = px(320.);
const ROW_HEIGHT: Pixels = px(32.);

struct Entry {
    action: Box<dyn Action>,
    label: SharedString,
    description: Option<SharedString>,
    keys: Option<SharedString>,
}

pub(crate) struct PaletteView {
    query: Entity<TextInput>,
    selected: usize,
    scroll: ScrollHandle,
    open: bool,
    pub(crate) on_dismiss: Option<DismissHandler>,
    _query_events: Subscription,
}

impl PaletteView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Type a command")
                .start_icon(IconName::Search)
                .size(InputSize::Large)
                .bordered(false)
                .filled(false)
        });
        let _query_events = cx.subscribe_in(
            &query,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => this.select(0, cx),
                TextInputEvent::Submitted => this.confirm(this.selected, window, cx),
                _ => {}
            },
        );
        Self {
            query,
            selected: 0,
            scroll: ScrollHandle::new(),
            open: false,
            on_dismiss: None,
            _query_events,
        }
    }

    /// Each time it opens: clears the query and focuses it.
    pub(crate) fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open && !self.open {
            self.query.update(cx, |query, cx| query.set_text("", cx));
            self.select(0, cx);
            // The modal focuses its panel on the first frame; take focus after that.
            let focus = self.query.read(cx).focus_handle(cx);
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        self.open = open;
    }

    /// Commands matching the query that can run from here, best first.
    fn entries(&self, window: &Window, cx: &App) -> Vec<Entry> {
        let query = self.query.read(cx).value().trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let mut ranked: Vec<(u8, Entry)> = keymap::commands(cx)
            .iter()
            .filter(|command| command.shows_in_palette())
            .filter(|command| window.is_action_available(command.action(), cx))
            .filter_map(|command| {
                let label = command.label().to_lowercase();
                let haystack = [
                    Some(command.label()),
                    command.description_text(),
                    command.group_label(),
                ]
                .into_iter()
                .flatten()
                .map(|text| text.to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");
                if !words.iter().all(|word| haystack.contains(word)) {
                    return None;
                }
                let rank = if label.starts_with(&query) {
                    0
                } else if label.contains(&query) {
                    1
                } else {
                    2
                };
                Some((
                    rank,
                    Entry {
                        action: command.action().boxed_clone(),
                        label: command.label().clone(),
                        description: command.description_text().cloned(),
                        keys: command.keys(cx),
                    },
                ))
            })
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        ranked.into_iter().map(|(_, entry)| entry).collect()
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix;
        self.scroll.scroll_to_item(ix);
        cx.notify();
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.entries(window, cx).len();
        if len == 0 {
            return;
        }
        let ix = (self.selected.min(len - 1) as isize + delta).rem_euclid(len as isize);
        self.select(ix as usize, cx);
    }

    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        self.step(1, window, cx);
    }

    fn select_prev(&mut self, _: &SelectPrev, window: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, window, cx);
    }

    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        self.select(0, cx);
    }

    fn select_last(&mut self, _: &SelectLast, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.entries(window, cx).len();
        self.select(len.saturating_sub(1), cx);
    }

    /// Closes the palette and runs the command on what had focus inside it, so the action
    /// bubbles up to the views around the palette.
    fn confirm(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries(window, cx).into_iter().nth(ix) else {
            return;
        };
        window.dispatch_action(entry.action, cx);
        if let Some(dismiss) = self.on_dismiss.clone() {
            dismiss(window, cx);
        }
    }

    fn row(&self, ix: usize, entry: Entry, cx: &mut Context<Self>) -> AnyElement {
        let colors = &cx.theme().colors;
        div()
            .id(("command", ix))
            .h(ROW_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .rounded(px(6.))
            .cursor_pointer()
            .when(ix == self.selected, |this| this.bg(colors.hover))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.selected != ix {
                    this.selected = ix;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.confirm(ix, window, cx)))
            .child(div().flex_none().child(Text::new(entry.label)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(entry.description.map(|description| {
                        Text::new(description)
                            .size(TextSize::Small)
                            .color(Color::Muted)
                            .truncate(true)
                    })),
            )
            .children(entry.keys.map(|keys| {
                div()
                    .flex_none()
                    .child(Kbd::new(keys).size(KbdSize::XSmall))
            }))
            .into_any_element()
    }
}

impl Render for PaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.entries(window, cx);
        self.selected = self.selected.min(entries.len().saturating_sub(1));
        let colors = cx.theme().colors.clone();

        let list = if entries.is_empty() {
            div()
                .py(px(20.))
                .flex()
                .justify_center()
                .child(Text::new("No matching commands").color(Color::Muted))
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = entries
                .into_iter()
                .enumerate()
                .map(|(ix, entry)| self.row(ix, entry, cx))
                .collect();
            div()
                .relative()
                .child(
                    div()
                        .id("command-palette-list")
                        .max_h(LIST_MAX_HEIGHT)
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .p(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(rows),
                )
                .child(Scrollbar::vertical(&self.scroll))
                .into_any_element()
        };

        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .border_b_1()
                    .border_color(colors.border)
                    .child(div().flex_1().child(self.query.clone())),
            )
            .child(list)
    }
}
