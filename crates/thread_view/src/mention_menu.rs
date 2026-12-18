use std::time::Duration;

use client::{Client, FileMatches};
use gpui::{
    App, AppContext, Context, Div, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, ParentElement, Render, ScrollStrategy,
    StatefulInteractiveElement, Styled, Task, UniformListScrollHandle, Window, actions, div, img,
    prelude::FluentBuilder, px, uniform_list,
};
use protocol::{FileMatch, FileRoot};
use theme::ActiveTheme;
use ui::{Color, Popover, Scrollbar, Side, Text, TextInput, TextInputEvent, TextSize};

const TABS: [&str; 2] = ["All", "Files"];
// Typing pauses this long before a search goes to the host; an empty one goes at once.
const SEARCH_DELAY: Duration = Duration::from_millis(140);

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

pub(crate) struct MentionMenu {
    search: Entity<TextInput>,
    active: usize,
    selected: usize,
    pending_steps: isize,
    pending_enter: bool,
    open: bool,
    focus_search: bool,
    files: Option<(Client, FileRoot)>,
    task: Option<Task<()>>,
    matches: Option<FileMatches>,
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
            files: None,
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

    pub(crate) fn open(&mut self, files: Option<(Client, FileRoot)>, cx: &mut Context<Self>) {
        self.files = files;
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
        self.task = self.files.clone().map(|(client, root)| {
            let query = self.search.read(cx).value().trim().to_owned();
            cx.spawn(async move |this, cx| {
                if !query.is_empty() {
                    cx.background_executor().timer(SEARCH_DELAY).await;
                }
                let search = cx.update(|cx| client.search_files(root, query, true, cx));
                let matches = search.await.unwrap_or_else(|error| {
                    tracing::debug!(%error, "couldn't search the project's files");
                    FileMatches {
                        incomplete: true,
                        ..FileMatches::default()
                    }
                });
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
        let count = self.matches.as_ref().map_or(0, |m| m.matches.len());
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
            .and_then(|m| m.matches.get(self.selected))
        else {
            return;
        };
        let path = path.path.clone();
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
            .flex()
            .flex_col()
            .min_h_0()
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
            return area.child(hint(if self.files.is_some() {
                "Searching…"
            } else {
                "Project unavailable"
            }));
        };
        let count = matches.matches.len();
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
                        .map(|i| file_row(i, &matches.matches[i], selection, cx))
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full();
            let heading = div()
                .flex_none()
                .flex()
                .items_center()
                .h(px(22.))
                .px(px(8.))
                .child(
                    Text::new("Files")
                        .size(TextSize::XSmall)
                        .color(Color::Muted),
                );
            area.child(heading).child(
                div()
                    .relative()
                    .min_h_0()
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
            Some(m) if m.truncated => format!("{}+", m.matches.len()),
            Some(m) => m.matches.len().to_string(),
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
            .debug_selector(|| "mention-menu-panel".into())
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
            .min_h_0()
            .w(px(438.))
            .max_w(window.viewport_size().width - px(20.))
            .p(px(4.))
            .gap(px(4.))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .h(px(32.))
                    .child(Text::new("@").color(Color::Muted))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .gap(px(2.))
                    .children(tabs),
            )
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
            .fit(true)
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
    file: &FileMatch,
    selection: Option<usize>,
    cx: &Context<MentionMenu>,
) -> impl IntoElement + use<> {
    let (parent, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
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
            img(assets::file_icon(name, false))
                .size(px(16.))
                .flex_none(),
        )
        .child(
            div().min_w_0().max_w_full().child(
                Text::new(name.to_owned())
                    .size(TextSize::Small)
                    .truncate(true),
            ),
        )
        .child(div().flex_1().min_w_0())
        .when(!parent.is_empty(), |row| {
            row.child(
                div().min_w_0().max_w(px(210.)).child(
                    Text::new(parent.to_owned())
                        .size(TextSize::XSmall)
                        .color(Color::Muted)
                        .truncate(true),
                ),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc};

    use client::{ClientInfo, ConnectionStatus, HostInfo, Transport, TransportError};
    use futures::{FutureExt, future::BoxFuture};
    use gpui::{Entity, TestAppContext};
    use host::{Host, HostConfig};
    use identity::Identity;
    use tempfile::TempDir;

    use super::*;

    struct InProcess(Arc<Host>);

    impl Transport for InProcess {
        fn connect(&self) -> BoxFuture<'static, Result<client::Connection, TransportError>> {
            let host::Connection { tx, rx } = self.0.connect();
            futures::future::ready(Ok(client::Connection { tx, rx })).boxed()
        }
    }

    // This device's host, with a project in each folder.
    async fn host_with(
        folders: &[&Path],
        cx: &mut TestAppContext,
    ) -> (TempDir, Vec<(Client, FileRoot)>) {
        // The host answers from its own threads.
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::load_or_create_in(dir.path()).unwrap();
        let info = ClientInfo {
            device_id: identity.id(),
            name: "test".into(),
            version: "0.0.0".into(),
        };
        let host_info = HostInfo {
            id: identity.id(),
            name: "test host".into(),
            local: true,
        };
        let config = HostConfig::new(identity, dir.path().join("host.db"));
        let host = Arc::new(Host::start(config).unwrap());
        cx.update(|cx| client::init(host_info, InProcess(host), info, cx));
        let status = cx.update(|cx| Client::local(cx).status());
        cx.condition(&status, |status, _| {
            matches!(status, ConnectionStatus::Connected { .. })
        })
        .await;
        let mut roots = Vec::new();
        for folder in folders {
            let client = cx.update(|cx| Client::local(cx));
            let created = cx.update(|cx| client.create_project((*folder).into(), None, cx));
            let project = created.await.unwrap();
            let root = FileRoot {
                project_id: project.id,
                thread_id: None,
            };
            roots.push((client, root));
        }
        (dir, roots)
    }

    async fn searched(menu: &Entity<MentionMenu>, cx: &mut TestAppContext) {
        cx.condition(menu, |menu, _| menu.task.is_none()).await;
    }

    fn paths(menu: &MentionMenu, _: &App) -> Vec<String> {
        let matches = &menu.matches.as_ref().unwrap().matches;
        matches.iter().map(|file| file.path.clone()).collect()
    }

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
    async fn arrows_wrap_scroll_and_ignore_empty_results(cx: &mut TestAppContext) {
        setup(cx);
        let project = tempfile::tempdir().unwrap();
        for i in 0..20 {
            std::fs::write(project.path().join(format!("{i}.rs")), "").unwrap();
        }
        let (_host, roots) = host_with(&[project.path()], cx).await;
        let (menu, cx) = cx.add_window_view(MentionMenu::new);
        menu.update(cx, |menu, cx| menu.open(Some(roots[0].clone()), cx));
        searched(&menu, cx).await;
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
        cx.executor().advance_clock(SEARCH_DELAY);
        searched(&menu, cx).await;
        cx.simulate_keystrokes("up enter");
        menu.read_with(cx, |menu, _| {
            assert!(menu.matches.as_ref().unwrap().matches.is_empty());
            assert!(menu.open);
        });
    }

    struct AboveComposer(Entity<MentionMenu>);

    impl Render for AboveComposer {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().pt(px(300.)).child(self.0.clone())
        }
    }

    #[gpui::test]
    async fn results_shrink_to_stay_above_the_composer(cx: &mut TestAppContext) {
        setup(cx);
        let project = tempfile::tempdir().unwrap();
        for i in 0..20 {
            std::fs::write(project.path().join(format!("{i}.rs")), "").unwrap();
        }
        let (_host, roots) = host_with(&[project.path()], cx).await;
        let (view, cx) = cx
            .add_window_view(|window, cx| AboveComposer(cx.new(|cx| MentionMenu::new(window, cx))));
        cx.update(|_, cx| cx.set_reduce_motion(true));
        cx.simulate_resize(gpui::size(px(900.), px(800.)));
        let menu = view.read_with(cx, |view, _| view.0.clone());
        menu.update(cx, |menu, cx| menu.open(Some(roots[0].clone()), cx));
        searched(&menu, cx).await;
        cx.run_until_parked();
        let panel = cx.debug_bounds("mention-menu-panel").unwrap();
        assert!(panel.top() >= px(8.), "{panel:?}");
        assert!(panel.bottom() <= px(292.), "{panel:?}");

        cx.simulate_keystrokes("up");
        cx.run_until_parked();
        let last = cx.debug_bounds("mention-file-19").unwrap();
        assert!(last.bottom() <= panel.bottom(), "{last:?} {panel:?}");
    }

    #[gpui::test]
    async fn searches_only_the_open_project(cx: &mut TestAppContext) {
        setup(cx);
        let project = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join("src")).unwrap();
        for path in ["src/main.rs", "notes.md"] {
            std::fs::write(project.path().join(path), "").unwrap();
        }
        std::fs::write(other.path().join("other.rs"), "").unwrap();
        let (_host, roots) = host_with(&[project.path(), other.path()], cx).await;
        let (menu, cx) = cx.add_window_view(MentionMenu::new);
        menu.update(cx, |menu, cx| menu.open(Some(roots[0].clone()), cx));
        searched(&menu, cx).await;
        assert_eq!(menu.read_with(cx, paths).len(), 2);
        cx.simulate_input("s");
        cx.simulate_input("rc");
        cx.executor().advance_clock(SEARCH_DELAY);
        searched(&menu, cx).await;
        assert_eq!(menu.read_with(cx, paths), ["src/main.rs"]);
        cx.simulate_keystrokes("backspace backspace backspace");
        searched(&menu, cx).await;
        assert_eq!(menu.read_with(cx, paths).len(), 2);
        cx.simulate_input("notes");
        cx.simulate_keystrokes("escape");
        menu.update(cx, |menu, cx| menu.open(Some(roots[1].clone()), cx));
        searched(&menu, cx).await;
        assert_eq!(menu.read_with(cx, paths), ["other.rs"]);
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
