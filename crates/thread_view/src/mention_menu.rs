use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use client::Client;
use gpui::{
    App, AppContext, AsyncApp, Context, Div, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, ParentElement, Render, ScrollStrategy,
    StatefulInteractiveElement, Styled, Task, UniformListScrollHandle, Window, actions, div, img,
    prelude::FluentBuilder, px, uniform_list,
};
use protocol::FileRoot;
use theme::ActiveTheme;
use ui::{Color, Popover, Scrollbar, Side, Text, TextInput, TextInputEvent, TextSize};

const TABS: [&str; 2] = ["All", "Files"];
// Like `file_search`'s own wait before a local search, so typing doesn't send a request per key.
const REMOTE_SEARCH_DELAY: Duration = Duration::from_millis(140);

actions!(
    mention_menu,
    [NextTab, NextFile, PreviousFile, CloseIfEmpty]
);

pub(crate) fn init(cx: &mut App) {
    let context = Some("MentionMenu > TextInput");
    cx.bind_keys([
        KeyBinding::new("tab", NextTab, context),
        KeyBinding::new("down", NextFile, context),
        KeyBinding::new("up", PreviousFile, context),
        KeyBinding::new("backspace", CloseIfEmpty, context),
    ]);
}

pub(crate) struct FilePicked(pub String);

impl EventEmitter<FilePicked> for MentionMenu {}

// Where the files are: on this device, or on another device's host, asked over the relay.
#[derive(Clone)]
pub(crate) enum FileSource {
    Local(PathBuf),
    Host { client: Client, root: FileRoot },
}

impl FileSource {
    async fn search(self, query: String, cx: &mut AsyncApp) -> file_search::Matches {
        let (client, root) = match self {
            FileSource::Local(root) => return file_search::search(root, query, cx).await,
            FileSource::Host { client, root } => (client, root),
        };
        if !query.is_empty() {
            cx.background_executor().timer(REMOTE_SEARCH_DELAY).await;
        }
        let found = cx
            .update(|cx| client.search_files(root, query, true, cx))
            .await;
        match found {
            Ok(files) => file_search::Matches {
                paths: files.paths.into_iter().map(PathBuf::from).collect(),
                hidden: files.hidden,
                truncated: files.truncated,
                incomplete: files.incomplete,
            },
            Err(error) => {
                tracing::warn!(%error, "couldn't search the host's files");
                file_search::Matches {
                    incomplete: true,
                    ..Default::default()
                }
            }
        }
    }
}

pub(crate) struct MentionMenu {
    search: Entity<TextInput>,
    active: usize,
    selected: usize,
    pending_steps: isize,
    pending_enter: bool,
    open: bool,
    focus_search: bool,
    source: Option<FileSource>,
    task: Option<Task<()>>,
    matches: Option<file_search::Matches>,
    scroll: UniformListScrollHandle,
}

impl MentionMenu {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Search files")
                .bordered(false)
                .filled(false)
                .padding_x(px(0.))
        });
        cx.subscribe(&search, |this, _, event: &TextInputEvent, cx| {
            if this.open {
                match event {
                    TextInputEvent::Changed => this.refresh(cx),
                    TextInputEvent::Submitted => this.confirm(cx),
                    _ => {}
                }
            }
        })
        .detach();
        Self {
            search,
            source: None,
            task: None,
            matches: None,
            scroll: UniformListScrollHandle::new(),
            active: 0,
            selected: 0,
            pending_steps: 0,
            pending_enter: false,
            open: false,
            focus_search: false,
        }
    }

    pub(crate) fn open(&mut self, source: Option<FileSource>, cx: &mut Context<Self>) {
        self.source = source;
        self.matches = None;
        self.search.update(cx, |input, cx| input.set_text("", cx));
        self.active = 0;
        self.open = true;
        self.focus_search = true;
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.pending_steps = 0;
        self.pending_enter = false;
        self.task = self.source.clone().map(|source| {
            let query = self.search.read(cx).value().trim().to_owned();
            cx.spawn(async move |this, cx| {
                let matches = source.search(query, cx).await;
                this.update(cx, |this, cx| {
                    this.scroll = UniformListScrollHandle::new();
                    this.selected = 0;
                    this.matches = Some(matches);
                    this.task = None;
                    if this.pending_steps != 0 {
                        this.step(this.pending_steps, cx);
                    }
                    if std::mem::take(&mut this.pending_enter) {
                        this.confirm(cx);
                    }
                    cx.notify();
                })
                .ok();
            })
        });
        cx.notify();
    }

    fn step(&mut self, direction: isize, cx: &mut Context<Self>) {
        if self.task.is_some() {
            self.pending_steps += direction;
            return;
        }
        let count = self.matches.as_ref().map_or(0, |m| m.paths.len());
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + direction).rem_euclid(count as isize) as usize;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            self.pending_enter = true;
            return;
        }
        let Some(path) = self
            .matches
            .as_ref()
            .and_then(|m| m.paths.get(self.selected))
        else {
            return;
        };
        let path = path
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        self.close(cx);
        cx.emit(FilePicked(path));
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.task = None;
        cx.notify();
    }

    fn results(&self, window: &Window, cx: &Context<Self>) -> Div {
        let area = div()
            .border_t_1()
            .border_color(cx.theme().colors.border)
            .pt(px(4.));
        let hint = |text| {
            div()
                .px(px(8.))
                .py(px(6.))
                .child(Text::new(text).size(TextSize::Small).color(Color::Muted))
        };
        let Some(matches) = &self.matches else {
            return area.child(hint(if self.source.is_some() {
                "Searching…"
            } else {
                "Project unavailable"
            }));
        };
        let count = matches.paths.len();
        if count == 0 && !matches.incomplete {
            return area.child(hint("No matching files"));
        }
        area.when(matches.incomplete, |area| {
            area.child(hint("Couldn’t search all folders"))
        })
        .when(count > 0, |area| {
            let list = uniform_list(
                "mention-files",
                count,
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    let Some(matches) = &this.matches else {
                        return Vec::new();
                    };
                    let selection = this.task.is_none().then_some(this.selected);
                    range
                        .map(|i| file_row(i, &matches.paths[i], selection, cx))
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full();
            let heading = div().flex().items_center().h(px(22.)).px(px(8.)).child(
                Text::new("Files")
                    .size(TextSize::XSmall)
                    .color(Color::Muted),
            );
            area.child(heading).child(
                div()
                    .relative()
                    .h(px(28. * count.min(10) as f32).min(window.viewport_size().height * 0.45))
                    .child(list)
                    .child(Scrollbar::vertical(&self.scroll.0.borrow().base_handle)),
            )
        })
    }

    fn panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if std::mem::take(&mut self.focus_search) {
            window.focus(&self.search.focus_handle(cx), cx);
        }
        let hover = cx.theme().colors.hover;
        let count = match &self.matches {
            Some(m) if m.truncated => format!("{}+", m.paths.len()),
            Some(m) => m.paths.len().to_string(),
            None => "0".into(),
        };
        let tabs = TABS.into_iter().enumerate().map(|(index, label)| {
            let active = self.active == index;
            div()
                .id(label)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .map(|tab| {
                    if active {
                        tab.bg(hover)
                    } else {
                        tab.hover(move |tab| tab.bg(hover.opacity(0.5)))
                    }
                })
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active = index;
                    cx.notify();
                }))
                .child(Text::new(label).size(TextSize::Small).color(if active {
                    Color::Default
                } else {
                    Color::Muted
                }))
                .child(
                    Text::new(count.clone())
                        .size(TextSize::XSmall)
                        .color(Color::Muted),
                )
        });
        div()
            .key_context("MentionMenu")
            .on_action(cx.listener(|this, _: &CloseIfEmpty, _, cx| {
                if this.search.read(cx).value().is_empty() {
                    this.close(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &NextFile, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousFile, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| {
                this.active = (this.active + 1) % TABS.len();
                cx.notify();
            }))
            .flex()
            .flex_col()
            .w(px(438.))
            .max_w(window.viewport_size().width - px(20.))
            .p(px(4.))
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .h(px(32.))
                    .child(Text::new("@").color(Color::Muted))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(div().flex().flex_wrap().gap(px(2.)).children(tabs))
            .child(self.results(window, cx))
    }
}

impl Render for MentionMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = cx.entity();
        let state = menu.clone();
        Popover::new("mention-menu")
            .side(Side::Top)
            .offset(px(8.))
            .open(self.open)
            .on_open_change(move |open, _, cx| {
                if !open {
                    state.update(cx, MentionMenu::close);
                }
            })
            .content(move |window, cx| menu.update(cx, |menu, cx| menu.panel(window, cx)))
    }
}

fn file_row(
    index: usize,
    path: &Path,
    selection: Option<usize>,
    cx: &Context<MentionMenu>,
) -> impl IntoElement + use<> {
    let name = path.file_name().unwrap().to_string_lossy();
    let parent = path.parent().unwrap().to_string_lossy();
    let hover = cx.theme().colors.hover;
    div()
        .id(("mention-file", index))
        .debug_selector(|| format!("mention-file-{index}"))
        .h(px(28.))
        .w_full()
        .flex()
        .items_center()
        .gap(px(7.))
        .px(px(8.))
        .rounded(px(4.))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .when_some(selection, |row, selected| {
            let row = row
                .cursor_pointer()
                .on_click(cx.listener(move |menu, _, _, cx| {
                    if menu.open && menu.task.is_none() {
                        menu.selected = index;
                        menu.confirm(cx);
                    }
                }));
            if selected == index {
                row.bg(hover)
            } else {
                row.hover(move |row| row.bg(hover.opacity(0.5)))
            }
        })
        .child(
            img(assets::file_icon(&name, false))
                .size(px(16.))
                .flex_none(),
        )
        .child(
            div().min_w_0().max_w_full().child(
                Text::new(name.into_owned())
                    .size(TextSize::Small)
                    .truncate(true),
            ),
        )
        .child(div().flex_1().min_w_0())
        .when(!parent.is_empty(), |row| {
            row.child(
                div().min_w_0().max_w(px(210.)).child(
                    Text::new(parent.into_owned())
                        .size(TextSize::XSmall)
                        .color(Color::Muted)
                        .truncate(true),
                ),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            settings::init_in_memory(Default::default(), Default::default(), cx);
            cx.set_global(theme::Theme::dark());
            ui::init(cx);
            init(cx);
        });
    }

    #[gpui::test]
    fn backspace_closes_only_an_already_empty_search(cx: &mut gpui::TestAppContext) {
        setup(cx);
        let (menu, cx) = cx.add_window_view(MentionMenu::new);
        menu.update(cx, |menu, cx| menu.open(None, cx));
        cx.run_until_parked();
        cx.simulate_input("x");
        cx.simulate_keystrokes("backspace");
        menu.read_with(cx, |menu, cx| {
            assert!(menu.open);
            assert!(menu.search.read(cx).value().is_empty());
        });
        cx.simulate_keystrokes("backspace");
        assert!(!menu.read_with(cx, |menu, _| menu.open));
    }

    #[gpui::test]
    fn arrows_wrap_scroll_and_ignore_empty_results(cx: &mut gpui::TestAppContext) {
        setup(cx);
        let project = tempfile::tempdir().unwrap();
        for i in 0..20 {
            std::fs::write(project.path().join(format!("{i}.rs")), "").unwrap();
        }
        let (menu, cx) = cx.add_window_view(MentionMenu::new);
        menu.update(cx, |menu, cx| {
            menu.open(Some(FileSource::Local(project.path().into())), cx)
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("up");
        menu.read_with(cx, |menu, _| {
            assert_eq!(menu.selected, 19);
            assert!(menu.scroll.0.borrow().base_handle.offset().y < px(0.));
        });
        cx.simulate_keystrokes("down");
        menu.read_with(cx, |menu, _| {
            assert_eq!(menu.selected, 0);
            assert_eq!(menu.scroll.0.borrow().base_handle.offset().y, px(0.));
        });
        cx.simulate_input("absent");
        cx.simulate_keystrokes("down enter");
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(150));
        cx.run_until_parked();
        cx.simulate_keystrokes("up enter");
        menu.read_with(cx, |menu, _| {
            assert!(menu.matches.as_ref().unwrap().paths.is_empty());
            assert!(menu.open);
        });
    }

    #[gpui::test]
    fn searches_only_the_open_project(cx: &mut gpui::TestAppContext) {
        setup(cx);
        let project = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join("src")).unwrap();
        for path in ["src/main.rs", "notes.md"] {
            std::fs::write(project.path().join(path), "").unwrap();
        }
        std::fs::write(other.path().join("other.rs"), "").unwrap();
        let (menu, cx) = cx.add_window_view(MentionMenu::new);
        let paths = |menu: &MentionMenu, _: &App| menu.matches.as_ref().unwrap().paths.clone();
        menu.update(cx, |menu, cx| {
            menu.open(Some(FileSource::Local(project.path().into())), cx)
        });
        cx.run_until_parked();
        assert_eq!(menu.read_with(cx, paths).len(), 2);
        cx.simulate_input("s");
        cx.simulate_input("rc");
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(150));
        cx.run_until_parked();
        assert_eq!(menu.read_with(cx, paths), [Path::new("src/main.rs")]);
        cx.simulate_keystrokes("backspace backspace backspace");
        cx.run_until_parked();
        assert_eq!(menu.read_with(cx, paths).len(), 2);
        cx.simulate_input("notes");
        cx.simulate_keystrokes("escape");
        menu.update(cx, |menu, cx| {
            menu.open(Some(FileSource::Local(other.path().into())), cx)
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(150));
        cx.run_until_parked();
        assert_eq!(menu.read_with(cx, paths), [Path::new("other.rs")]);
    }

    #[gpui::test]
    fn tab_cycles_without_leaving_search(cx: &mut gpui::TestAppContext) {
        setup(cx);
        let (menu, cx) = cx.add_window_view(MentionMenu::new);
        menu.update(cx, |menu, cx| menu.open(None, cx));
        cx.run_until_parked();
        cx.simulate_input("src");
        for expected in ["Files", "All"] {
            cx.simulate_keystrokes("tab");
            menu.update_in(cx, |menu, window, cx| {
                assert_eq!(TABS[menu.active], expected);
                assert!(menu.search.focus_handle(cx).is_focused(window));
                assert_eq!(menu.search.read(cx).value().as_ref(), "src");
            });
        }
    }
}
