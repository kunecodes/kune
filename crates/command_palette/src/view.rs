use client::{ProjectRef, ThreadRef};
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;
use ui::{
    Color, IconName, InputSize, Kbd, KbdSize, Scrollbar, Text, TextInput, TextInputEvent, TextSize,
};
use workspace::{OpenFile, Workspace};

use crate::{
    CONTEXT, DismissHandler, OpenInNewTab, SelectFirst, SelectLast, SelectNext, SelectPrev,
    entries::{self, COMMANDS_ONLY, Entry, Section, Target},
};

const LIST_MAX_HEIGHT: Pixels = px(400.);
const LIST_PADDING: Pixels = px(6.);
const ROW_HEIGHT: Pixels = px(32.);
const NOTE_MAX_WIDTH: Pixels = px(260.);

pub(crate) struct PaletteView {
    query: Entity<TextInput>,
    selected: usize,
    scroll: ScrollHandle,
    open: bool,
    // As they were on opening: a thread that's working would move rows from under the selection.
    threads: Vec<ThreadRef>,
    files: Vec<OpenFile>,
    pub(crate) project: Option<ProjectRef>,
    pub(crate) on_dismiss: Option<DismissHandler>,
    _query_events: Subscription,
}

impl PaletteView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Find a chat, run a command or just ask")
                .start_icon(IconName::Search)
                .size(InputSize::Large)
                .bordered(false)
                .filled(false)
        });
        let _query_events = cx.subscribe_in(
            &query,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => this.select(0, window, cx),
                TextInputEvent::Submitted => this.confirm(this.selected, false, window, cx),
                _ => {}
            },
        );
        Self {
            query,
            selected: 0,
            scroll: ScrollHandle::new(),
            open: false,
            threads: Vec::new(),
            files: Vec::new(),
            project: None,
            on_dismiss: None,
            _query_events,
        }
    }

    /// Each time it opens: clears the query and focuses it.
    pub(crate) fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open && !self.open {
            self.threads = entries::by_recency(cx);
            self.files = entries::recent_files(cx);
            self.query.update(cx, |query, cx| query.set_text("", cx));
            self.select(0, window, cx);
            // The modal focuses its panel on the first frame; take focus after that.
            let focus = self.query.read(cx).focus_handle(cx);
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        self.open = open;
    }

    fn sections(&self, window: &Window, cx: &App) -> Vec<Section> {
        let query = self.query.read(cx).value();
        entries::sections(query, &self.threads, &self.files, self.project, window, cx)
    }

    fn select(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = ix;
        let child = child_index(&self.sections(window, cx), ix);
        self.scroll.scroll_to_item(child);
        cx.notify();
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = count(&self.sections(window, cx));
        if len == 0 {
            return;
        }
        let ix = (self.selected.min(len - 1) as isize + delta).rem_euclid(len as isize);
        self.select(ix as usize, window, cx);
    }

    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        self.step(1, window, cx);
    }

    fn select_prev(&mut self, _: &SelectPrev, window: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, window, cx);
    }

    fn select_first(&mut self, _: &SelectFirst, window: &mut Window, cx: &mut Context<Self>) {
        self.select(0, window, cx);
    }

    fn select_last(&mut self, _: &SelectLast, window: &mut Window, cx: &mut Context<Self>) {
        let len = count(&self.sections(window, cx));
        self.select(len.saturating_sub(1), window, cx);
    }

    fn open_in_new_tab(&mut self, _: &OpenInNewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(self.selected, true, window, cx);
    }

    fn confirm(&mut self, ix: usize, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        let entries = (self.sections(window, cx).into_iter()).flat_map(|section| section.entries);
        let Some(target) = entries.map(|entry| entry.target).nth(ix) else {
            return;
        };
        // Runs on what has focus inside the palette, so it bubbles up to the views around it.
        if let Target::Command(action) = &target {
            window.dispatch_action(action.boxed_clone(), cx);
        }
        if let Some(dismiss) = self.on_dismiss.clone() {
            dismiss(window, cx);
        }
        Workspace::global(cx).update(cx, |workspace, cx| {
            match target {
                Target::Command(_) => return,
                // Takes the focus itself.
                Target::File(file) => return workspace.open_file(file, cx),
                Target::Thread(thread) => workspace.open_thread(thread, new_tab, window, cx),
                Target::NewThread(project) => workspace.new_thread(project, window, cx),
                Target::Ask(project, text) => {
                    workspace.new_thread_with_text(project, text, window, cx)
                }
            }
            workspace.focus_active(window, cx);
        });
    }

    fn row(&self, ix: usize, entry: Entry, cx: &mut Context<Self>) -> AnyElement {
        let colors = &cx.theme().colors;
        div()
            .id(("entry", ix))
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
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.confirm(ix, event.modifiers().secondary(cx), window, cx)
            }))
            .child(
                div()
                    .flex_none()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(entry.mark.render()),
            )
            .child(div().min_w_0().child(Text::new(entry.label).truncate(true)))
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
            .children(entry.note.map(|note| {
                div().flex_none().max_w(NOTE_MAX_WIDTH).child(
                    Text::new(note)
                        .size(TextSize::Small)
                        .color(Color::Muted)
                        .truncate(true),
                )
            }))
            .children(entry.keys.map(|keys| {
                div()
                    .flex_none()
                    .child(Kbd::new(keys).size(KbdSize::XSmall))
            }))
            .into_any_element()
    }
}

fn count(sections: &[Section]) -> usize {
    sections.iter().map(|section| section.entries.len()).sum()
}

// Where the entry is among the list's children, which have titles and notes between them. A
// section's first scrolls its title into view.
fn child_index(sections: &[Section], mut ix: usize) -> usize {
    let mut child = 0;
    for section in sections {
        let len = section.entries.len();
        if ix < len {
            return if ix == 0 { child } else { child + 1 + ix };
        }
        ix -= len;
        child += 1 + len + usize::from(section.empty.is_some());
    }
    0
}

fn small(text: impl Into<SharedString>) -> Text {
    Text::new(text).size(TextSize::XSmall).color(Color::Muted)
}

fn heading(title: SharedString, first: bool) -> AnyElement {
    div()
        .flex_none()
        .px(px(10.))
        .pt(px(if first { 4. } else { 10. }))
        .pb(px(4.))
        .child(small(title).weight(FontWeight::MEDIUM))
        .into_any_element()
}

fn empty_note(text: &'static str) -> AnyElement {
    div()
        .h(ROW_HEIGHT)
        .flex_none()
        .flex()
        .items_center()
        .px(px(10.))
        .opacity(0.7)
        .child(Text::new(text).size(TextSize::Small).color(Color::Muted))
        .into_any_element()
}

fn hint(keys: &'static str, label: &'static str) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(Kbd::new(keys).size(KbdSize::XSmall))
        .child(small(label))
        .into_any_element()
}

impl Render for PaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.sections(window, cx);
        self.selected = self.selected.min(count(&sections).saturating_sub(1));
        let colors = cx.theme().colors.clone();

        let selected = (sections.iter())
            .flat_map(|section| &section.entries)
            .nth(self.selected);
        let hints = match selected.map(|entry| &entry.target) {
            Some(Target::Command(_)) => vec![hint("enter", "Run")],
            Some(Target::Thread(_)) => vec![
                hint("enter", "Open"),
                hint("secondary-enter", "Open in a new tab"),
            ],
            Some(Target::File(_)) => vec![hint("enter", "Open")],
            Some(Target::NewThread(_) | Target::Ask(..)) => vec![hint("enter", "Start a chat")],
            None => Vec::new(),
        };
        let commands_only = (self.query.read(cx).value().trim_start()).starts_with(COMMANDS_ONLY);

        let list = if sections.is_empty() {
            div()
                .py(px(28.))
                .flex()
                .justify_center()
                .child(Text::new("Nothing here goes by that name").color(Color::Muted))
                .into_any_element()
        } else {
            let mut children = Vec::new();
            let mut ix = 0;
            for section in sections {
                children.push(heading(section.title, children.is_empty()));
                children.extend(section.empty.map(empty_note));
                for entry in section.entries {
                    children.push(self.row(ix, entry, cx));
                    ix += 1;
                }
            }
            // Scrolling to a row puts it flush with the scrolled area's edge, so the space above
            // and below the rows has to be outside it.
            div()
                .py(LIST_PADDING)
                .child(
                    div()
                        .relative()
                        .child(
                            div()
                                .id("command-palette-list")
                                .max_h(LIST_MAX_HEIGHT)
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .px(LIST_PADDING)
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .children(children),
                        )
                        .child(Scrollbar::vertical(&self.scroll)),
                )
                .into_any_element()
        };

        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::open_in_new_tab))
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
            .child(
                div()
                    .h(px(34.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .px(px(16.))
                    .border_t_1()
                    .border_color(colors.border)
                    .children(hints)
                    .child(div().flex_1())
                    .when(!commands_only, |this| {
                        this.child(hint(">", "Only commands"))
                    }),
            )
    }
}
