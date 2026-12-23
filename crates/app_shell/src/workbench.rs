use git_history::Ask;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Render, StyleRefinement, Styled, Window, div,
    prelude::FluentBuilder, px, transparent_black,
};
use platform::TITLE_BAR_HEIGHT;
use settings::Settings;
use sidebar::Sidebar;
use theme::ActiveTheme;
use ui::{ResizablePanel, Side};
use workspace::{Mention, OpenFile, Workspace, WorkspaceEvent};

use crate::{
    Category, RightSidebar,
    file_tree::FileTree,
    layout::{Layout, Panel, Wanted},
    right_sidebar::{FilePlace, RevealInTree},
    transition::{Columns, Fade},
};

pub(crate) const RADIUS: Pixels = px(10.);
pub(crate) const GUTTER: Pixels = px(6.);
// The shell's border and the workbench's own, on both sides.
const BORDERS: Pixels = px(4.);

// Cached so a notify in one panel doesn't re-render its siblings. Each sits in a definite-size
// slot.
fn fill() -> StyleRefinement {
    StyleRefinement::default().size_full()
}

// Any one panel at its `min` has to fit beside `CENTER_MIN` in the smallest window (`main.rs`), or
// opening it there does nothing.
const LEFT_SIDEBAR: SidebarSize = SidebarSize {
    default: px(256.),
    min: px(180.),
    max: px(480.),
};
const RIGHT_SIDEBAR: SidebarSize = SidebarSize {
    default: px(420.),
    min: px(300.),
    max: px(960.),
};

const FILE_TREE: SidebarSize = SidebarSize {
    default: px(240.),
    min: px(160.),
    max: px(480.),
};

struct SidebarSize {
    default: Pixels,
    min: Pixels,
    max: Pixels,
}

impl SidebarSize {
    fn of(panel: Panel) -> &'static Self {
        match panel {
            Panel::LeftSidebar => &LEFT_SIDEBAR,
            Panel::RightSidebar => &RIGHT_SIDEBAR,
            Panel::FileTree => &FILE_TREE,
        }
    }

    fn restore(&self, saved: Option<f32>) -> Pixels {
        saved
            .filter(|width| width.is_finite())
            .map_or(self.default, px)
            .clamp(self.min, self.max)
    }
}

pub struct Workbench {
    category: Category,
    left_sidebar_open: bool,
    right_sidebar_open: bool,
    right_sidebar_maximized: bool,
    left_sidebar_width: Pixels,
    right_sidebar_width: Pixels,
    file_tree: Option<Entity<FileTree>>,
    file_tree_width: Pixels,
    // Last opened first. In a narrow window the last of the open ones hide.
    recent: [Panel; 3],
    sidebar: Entity<Sidebar>,
    right_sidebar: Entity<RightSidebar>,
    // While a `Transition` draws the panels under it: how far the left, center and right have
    // come in.
    pub(crate) staged: Option<[Fade; 3]>,
}

impl Workbench {
    /// The sidebars come back from the device settings as they were last left.
    pub fn new(sidebar: Entity<Sidebar>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let right_sidebar = cx.new(RightSidebar::new);
        cx.subscribe_in(
            &Workspace::global(cx),
            window,
            |this, _, event, window, cx| match event {
                WorkspaceEvent::OpenFile(file) => this.open_file(file.clone(), window, cx),
                WorkspaceEvent::ActiveTabChanged => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &right_sidebar,
            window,
            |this, _, file: &Mention, window, cx| {
                // The chat is under it.
                if this.right_sidebar_maximized() {
                    this.toggle_right_sidebar_maximized(cx);
                }
                Workspace::global(cx)
                    .update(cx, |workspace, cx| workspace.mention(file, window, cx));
            },
        )
        .detach();
        cx.subscribe_in(&right_sidebar, window, |this, _, ask: &Ask, window, cx| {
            if this.right_sidebar_maximized() {
                this.toggle_right_sidebar_maximized(cx);
            }
            Workspace::global(cx).update(cx, |workspace, cx| {
                workspace.new_thread_with_text(ask.project, ask.text.clone(), window, cx)
            });
        })
        .detach();
        cx.subscribe_in(
            &right_sidebar,
            window,
            |this, _, RevealInTree(place), window, cx| {
                if !this.shows(Panel::FileTree, window) {
                    this.toggle(Panel::FileTree, window, cx);
                }
                if let Some(tree) = &this.file_tree {
                    tree.update(cx, |tree, cx| tree.reveal(place, window, cx));
                }
            },
        )
        .detach();
        // Which file it shows is the file tree's to know too.
        cx.observe(&right_sidebar, |_, _, cx| cx.notify()).detach();
        let file_tree = cx
            .device_settings()
            .workbench
            .file_tree_open
            .unwrap_or(true)
            .then(|| Self::new_file_tree(window, cx));
        let saved = &cx.device_settings().workbench;
        Self {
            category: (saved.category.as_deref())
                .and_then(Category::from_id)
                .unwrap_or_default(),
            left_sidebar_open: saved.left_sidebar_open.unwrap_or(true),
            right_sidebar_open: saved.right_sidebar_open.unwrap_or(false),
            right_sidebar_maximized: false,
            left_sidebar_width: LEFT_SIDEBAR.restore(saved.left_sidebar_width),
            right_sidebar_width: RIGHT_SIDEBAR.restore(saved.right_sidebar_width),
            file_tree,
            file_tree_width: FILE_TREE.restore(saved.file_tree_width),
            recent: [Panel::LeftSidebar, Panel::FileTree, Panel::RightSidebar],
            sidebar,
            right_sidebar,
            staged: None,
        }
    }

    fn new_file_tree(window: &mut Window, cx: &mut Context<Self>) -> Entity<FileTree> {
        let this = cx.entity();
        cx.new(|cx| FileTree::new(&this, window, cx))
    }

    pub(crate) fn file_moved(&mut self, from: &FilePlace, to: &str, cx: &mut Context<Self>) {
        (self.right_sidebar).update(cx, |sidebar, cx| sidebar.file_moved(from, to, cx));
    }

    // The file on screen in the right sidebar.
    pub(crate) fn viewed_file<'a>(&self, window: &Window, cx: &'a App) -> Option<&'a FilePlace> {
        let file = self.right_sidebar.read(cx).active_file()?;
        self.shows(Panel::RightSidebar, window).then_some(file)
    }

    // GPUI reuses a cached view by where it was in the frame before, and that's out of date for
    // the views in one that was itself reused there. Under a cached view it draws them again, but
    // while it's staged this one isn't cached.
    fn embed<V: Render>(&self, view: &Entity<V>) -> AnyElement {
        match self.staged {
            None => view.clone().cached(fill()).into_any_element(),
            Some(_) => div().size_full().child(view.clone()).into_any_element(),
        }
    }

    pub(crate) fn columns(&self, window: &Window) -> Columns {
        let layout = self.layout(window);
        Columns {
            left: layout.width(Panel::LeftSidebar).unwrap_or_default(),
            right: [Panel::RightSidebar, Panel::FileTree]
                .into_iter()
                .filter_map(|panel| layout.width(panel))
                .collect(),
        }
    }

    pub fn right_sidebar(&self) -> &Entity<RightSidebar> {
        &self.right_sidebar
    }

    pub fn category(&self) -> Category {
        self.category
    }

    pub fn set_category(&mut self, category: Category, cx: &mut Context<Self>) {
        if self.category != category {
            self.category = category;
            self.save(cx);
        }
    }

    fn is_open(&self, panel: Panel) -> bool {
        match panel {
            Panel::LeftSidebar => self.left_sidebar_open,
            Panel::RightSidebar => self.right_sidebar_open,
            Panel::FileTree => self.file_tree.is_some(),
        }
    }

    fn width(&mut self, panel: Panel) -> &mut Pixels {
        match panel {
            Panel::LeftSidebar => &mut self.left_sidebar_width,
            Panel::RightSidebar => &mut self.right_sidebar_width,
            Panel::FileTree => &mut self.file_tree_width,
        }
    }

    fn layout(&self, window: &Window) -> Layout {
        let maximized = self.right_sidebar_maximized();
        let wanted = (self.recent.into_iter())
            .filter(|panel| self.is_open(*panel))
            // It's in the center's place then.
            .filter(|panel| !(maximized && *panel == Panel::RightSidebar))
            .map(|panel| Wanted {
                panel,
                width: match panel {
                    Panel::LeftSidebar => self.left_sidebar_width,
                    Panel::RightSidebar => self.right_sidebar_width,
                    Panel::FileTree => self.file_tree_width,
                },
                min: SidebarSize::of(panel).min,
            })
            .collect();
        let available = window.viewport_size().width - TITLE_BAR_HEIGHT - GUTTER - BORDERS;
        Layout::fit(available, wanted)
    }

    /// Whether the panel is on screen: one that's open can be hidden for lack of room.
    pub(crate) fn shows(&self, panel: Panel, window: &Window) -> bool {
        (panel == Panel::RightSidebar && self.right_sidebar_maximized())
            || self.layout(window).width(panel).is_some()
    }

    pub fn right_sidebar_maximized(&self) -> bool {
        self.right_sidebar_open && self.right_sidebar_maximized
    }

    pub(crate) fn panel_focused(&self, panel: Panel, window: &Window, cx: &App) -> bool {
        match panel {
            Panel::LeftSidebar => (self.sidebar.focus_handle(cx)).contains_focused(window, cx),
            Panel::RightSidebar => {
                (self.right_sidebar.focus_handle(cx)).contains_focused(window, cx)
            }
            Panel::FileTree => (self.file_tree.as_ref())
                .is_some_and(|tree| tree.read(cx).contains_focused(window, cx)),
        }
    }

    /// Whether focus is in a panel that's no longer shown.
    pub(crate) fn hides_focus(&self, window: &Window, cx: &App) -> bool {
        (self.recent.into_iter())
            .any(|panel| self.panel_focused(panel, window, cx) && !self.shows(panel, window))
    }

    /// Closes the panel if it's on screen. Otherwise opens it, over others if there's no room.
    pub(crate) fn toggle(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        let open = !self.shows(panel, window);
        if open {
            self.bring_forward(panel);
        }
        match panel {
            Panel::LeftSidebar => self.left_sidebar_open = open,
            Panel::RightSidebar => {
                self.right_sidebar_open = open;
                self.right_sidebar_maximized = false;
            }
            Panel::FileTree if !open => self.file_tree = None,
            Panel::FileTree => {
                (self.file_tree).get_or_insert_with(|| Self::new_file_tree(window, cx));
            }
        }
        self.save(cx);
    }

    fn open_file(&mut self, file: OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows(Panel::RightSidebar, window) {
            self.toggle(Panel::RightSidebar, window, cx);
        }
        (self.right_sidebar).update(cx, |sidebar, cx| sidebar.open_file(file, window, cx));
    }

    // Keeps the order of the others.
    fn bring_forward(&mut self, panel: Panel) {
        self.recent.sort_by_key(|other| *other != panel);
    }

    pub fn toggle_right_sidebar_maximized(&mut self, cx: &mut Context<Self>) {
        self.bring_forward(Panel::RightSidebar);
        if self.right_sidebar_open {
            self.right_sidebar_maximized = !self.right_sidebar_maximized;
            cx.notify();
        } else {
            self.right_sidebar_open = true;
            self.right_sidebar_maximized = true;
            self.save(cx);
        }
    }

    fn resize(&mut self, panel: Panel, width: Pixels, window: &Window, cx: &mut Context<Self>) {
        // The others stay as they're drawn. Left at their wider sizes, they'd take up the room
        // this one gives.
        for (shown, width) in self.layout(window).panels() {
            *self.width(*shown) = *width;
        }
        let size = SidebarSize::of(panel);
        *self.width(panel) = width.clamp(size.min, size.max);
        self.save(cx);
    }

    fn panel(
        &self,
        panel: Panel,
        layout: &Layout,
        content: AnyElement,
        cx: &Context<Self>,
    ) -> Option<ResizablePanel> {
        let width = layout.width(panel)?;
        let size = SidebarSize::of(panel);
        let max = layout.max_width(panel)?.min(size.max);
        let (id, edge) = match panel {
            Panel::LeftSidebar => ("left-sidebar", Side::Right),
            Panel::RightSidebar => ("right-sidebar", Side::Left),
            Panel::FileTree => ("file-tree", Side::Left),
        };
        let this = cx.entity().downgrade();
        Some(
            ResizablePanel::new(id, edge)
                .size(width)
                .min_size(size.min)
                .max_size(max)
                .on_resize(move |width, window, cx| {
                    this.update(cx, |this, cx| this.resize(panel, width, window, cx))
                        .ok();
                })
                .h_full()
                .map(|el| match edge {
                    Side::Right => el.border_r_1(),
                    _ => el.border_l_1(),
                })
                .border_color(match self.staged {
                    Some(_) => transparent_black(),
                    None => cx.theme().colors.border,
                })
                .child(match (self.staged, panel) {
                    (None, _) => content,
                    (Some([left, ..]), Panel::LeftSidebar) => left.wrap(content),
                    (Some([.., right]), _) => right.wrap(content),
                }),
        )
    }

    fn save(&self, cx: &mut Context<Self>) {
        let category = self.category.id().to_owned();
        let (left_open, right_open) = (self.left_sidebar_open, self.right_sidebar_open);
        let (left_width, right_width) = (self.left_sidebar_width, self.right_sidebar_width);
        cx.update_device_settings(|settings| {
            let state = &mut settings.workbench;
            state.file_tree_open = Some(self.file_tree.is_some());
            state.file_tree_width = Some(self.file_tree_width.as_f32());
            state.category = Some(category);
            state.left_sidebar_open = Some(left_open);
            state.right_sidebar_open = Some(right_open);
            state.left_sidebar_width = Some(left_width.as_f32());
            state.right_sidebar_width = Some(right_width.as_f32());
        });
        cx.notify();
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let layout = self.layout(window);
        let (left, center) = match self.category {
            Category::Threads => (
                self.embed(&self.sidebar),
                self.embed(&Workspace::global(cx)),
            ),
        };
        let maximized = self.right_sidebar_maximized();
        let center = if maximized {
            self.embed(&self.right_sidebar)
        } else {
            center
        };
        let center = match self.staged {
            Some([_, fade, _]) => fade.wrap(center),
            None => center,
        };
        let (bg, border) = match self.staged {
            Some(_) => (transparent_black(), transparent_black()),
            None => (colors.bg, colors.border),
        };

        div()
            .size_full()
            .flex()
            .bg(bg)
            .border_1()
            .border_color(border)
            .rounded(RADIUS)
            .overflow_hidden()
            .children(self.panel(Panel::LeftSidebar, &layout, left, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    // Most of a thread view takes no focus on click, which would leave it in the
                    // right sidebar and send its keys (close tab) there.
                    .when(!maximized, |el| {
                        let right_sidebar = self.right_sidebar.clone();
                        el.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            if right_sidebar.focus_handle(cx).contains_focused(window, cx) {
                                Workspace::global(cx)
                                    .update(cx, |workspace, cx| workspace.focus_active(window, cx));
                            }
                        })
                    })
                    .child(center),
            )
            .children(self.panel(
                Panel::RightSidebar,
                &layout,
                self.embed(&self.right_sidebar),
                cx,
            ))
            .children(
                self.file_tree
                    .as_ref()
                    .and_then(|tree| self.panel(Panel::FileTree, &layout, self.embed(tree), cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use client::{ClientInfo, Connection, HostInfo, Transport, TransportError};
    use futures::{FutureExt, future::BoxFuture};
    use gpui::{TestAppContext, VisualTestContext, size};
    use protocol::DeviceId;
    use settings::{DeviceSettings, SyncedSettings};

    use super::*;
    use crate::fake_host;

    struct Unreachable;

    impl Transport for Unreachable {
        fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
            futures::future::pending().boxed()
        }
    }

    fn setup(width: f32, cx: &mut TestAppContext) -> (Entity<Workbench>, &mut VisualTestContext) {
        cx.update(|cx| {
            settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
            cx.set_global(theme::Theme::dark());
            ui::init(cx);
            let id = DeviceId::generate();
            let host = HostInfo {
                id,
                name: "test".into(),
                local: true,
            };
            let info = ClientInfo {
                device_id: id,
                name: "test".into(),
                version: "0.0.0".into(),
            };
            client::init(host, Unreachable, info, cx);
        });
        open_window(width, cx)
    }

    fn open_window(
        width: f32,
        cx: &mut TestAppContext,
    ) -> (Entity<Workbench>, &mut VisualTestContext) {
        let (workbench, cx) = cx.add_window_view(|window, cx| {
            Workspace::init(window, cx);
            let sidebar = cx.new(|cx| Sidebar::new(Vec::new(), cx));
            Workbench::new(sidebar, window, cx)
        });
        resize_window(width, cx);
        (workbench, cx)
    }

    fn resize_window(width: f32, cx: &mut VisualTestContext) {
        cx.simulate_resize(size(px(width), px(600.)));
        cx.run_until_parked();
    }

    fn shown(workbench: &Entity<Workbench>, cx: &mut VisualTestContext) -> Vec<Panel> {
        workbench.update_in(cx, |workbench, window, _| {
            [Panel::LeftSidebar, Panel::RightSidebar, Panel::FileTree]
                .into_iter()
                .filter(|panel| workbench.shows(*panel, window))
                .collect()
        })
    }

    fn toggle(workbench: &Entity<Workbench>, panel: Panel, cx: &mut VisualTestContext) {
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.toggle(panel, window, cx)
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn panels_hidden_for_lack_of_room_come_back(cx: &mut TestAppContext) {
        use Panel::*;
        let (workbench, cx) = setup(1400., cx);
        toggle(&workbench, RightSidebar, cx);
        assert_eq!(shown(&workbench, cx), [LeftSidebar, RightSidebar, FileTree]);
        resize_window(1100., cx);
        assert_eq!(shown(&workbench, cx), [LeftSidebar, RightSidebar]);
        resize_window(800., cx);
        assert_eq!(shown(&workbench, cx), [RightSidebar]);
        resize_window(1400., cx);
        assert_eq!(shown(&workbench, cx), [LeftSidebar, RightSidebar, FileTree]);
    }

    #[gpui::test]
    fn opening_a_panel_makes_room_for_it(cx: &mut TestAppContext) {
        use Panel::*;
        let (workbench, cx) = setup(800., cx);
        assert_eq!(shown(&workbench, cx), [LeftSidebar]);
        toggle(&workbench, FileTree, cx);
        assert_eq!(shown(&workbench, cx), [FileTree]);
        toggle(&workbench, RightSidebar, cx);
        assert_eq!(shown(&workbench, cx), [RightSidebar]);
        toggle(&workbench, RightSidebar, cx);
        assert_eq!(shown(&workbench, cx), [FileTree]);
        toggle(&workbench, FileTree, cx);
        assert_eq!(shown(&workbench, cx), [LeftSidebar]);
    }

    #[gpui::test]
    fn dragging_a_squeezed_panel_gives_the_center_room(cx: &mut TestAppContext) {
        use Panel::*;
        let (workbench, cx) = setup(900., cx);
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.left_sidebar_width = px(400.);
            workbench.file_tree_width = px(400.);
            let before = workbench.layout(window);
            let tree = before.width(FileTree);
            assert!(tree.unwrap() < px(400.));
            let narrower = before.width(LeftSidebar).unwrap() - px(10.);
            workbench.resize(LeftSidebar, narrower, window, cx);
            let after = workbench.layout(window);
            assert_eq!(after.width(LeftSidebar), Some(narrower));
            assert_eq!(after.width(FileTree), tree);
        });
    }

    #[gpui::test]
    fn focus_in_a_panel_that_hides_is_noticed(cx: &mut TestAppContext) {
        let (workbench, cx) = setup(1400., cx);
        toggle(&workbench, Panel::RightSidebar, cx);
        workbench.update_in(cx, |workbench, window, cx| {
            let focus = workbench.sidebar.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        workbench.update_in(cx, |workbench, window, cx| {
            assert!(!workbench.hides_focus(window, cx));
            workbench.left_sidebar_open = false;
            assert!(workbench.hides_focus(window, cx));
        });
    }

    #[gpui::test]
    fn adding_a_file_to_the_chat_shows_the_chat(cx: &mut TestAppContext) {
        let (workbench, cx) = setup(1400., cx);
        let sidebar = workbench.update(cx, |workbench, cx| {
            workbench.toggle_right_sidebar_maximized(cx);
            assert!(workbench.right_sidebar_maximized());
            workbench.right_sidebar.clone()
        });
        sidebar.update(cx, |_, cx| {
            cx.emit(Mention {
                client: client::Client::local(cx),
                root: protocol::FileRoot {
                    project_id: protocol::ProjectId::generate(),
                    thread_id: None,
                },
                path: "a.rs".into(),
                directory: false,
                lines: None,
            })
        });
        cx.run_until_parked();
        assert!(!workbench.read_with(cx, |workbench, _| workbench.right_sidebar_maximized()));
        assert!(shown(&workbench, cx).contains(&Panel::RightSidebar));
    }

    #[gpui::test]
    fn the_tree_knows_the_file_on_screen(cx: &mut TestAppContext) {
        let project = fake_host::project();
        let root = protocol::FileRoot {
            project_id: project.id,
            thread_id: None,
        };
        let state = protocol::HostState {
            projects: vec![project],
            ..protocol::HostState::default()
        };
        let _connections = fake_host::init(Some(state), DeviceSettings::default(), cx);
        let (workbench, cx) = open_window(1400., cx);
        let open = |root, path: &str, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let file = OpenFile {
                    client: client::Client::local(cx),
                    root,
                    path: path.into(),
                    line: None,
                };
                Workspace::global(cx).update(cx, |workspace, cx| workspace.open_file(file, cx));
            });
            cx.run_until_parked();
        };
        let viewed = |cx: &mut VisualTestContext| {
            workbench.read_with(cx, |workbench, cx| {
                let tree = workbench.file_tree.as_ref().unwrap().read(cx);
                tree.viewed_path().map(str::to_owned)
            })
        };
        cx.update(|window, cx| {
            let project = client::ProjectRef {
                host: client::Client::local(cx).host_id(),
                project: root.project_id,
            };
            Workspace::global(cx).update(cx, |workspace, cx| {
                workspace.new_thread(project, window, cx)
            });
        });
        cx.run_until_parked();
        assert_eq!(viewed(cx), None);
        open(root, "src/a.rs", cx);
        assert_eq!(viewed(cx).as_deref(), Some("src/a.rs"));
        open(root, "b.rs", cx);
        assert_eq!(viewed(cx).as_deref(), Some("b.rs"));

        toggle(&workbench, Panel::RightSidebar, cx);
        assert_eq!(viewed(cx), None, "it's not on screen");
        toggle(&workbench, Panel::RightSidebar, cx);
        assert_eq!(viewed(cx).as_deref(), Some("b.rs"));
        toggle(&workbench, Panel::FileTree, cx);
        toggle(&workbench, Panel::FileTree, cx);
        assert_eq!(viewed(cx).as_deref(), Some("b.rs"));

        let elsewhere = protocol::FileRoot {
            project_id: protocol::ProjectId::generate(),
            ..root
        };
        open(elsewhere, "b.rs", cx);
        assert_eq!(viewed(cx), None, "it's another project's");
        let sidebar = workbench.read_with(cx, |workbench, _| workbench.right_sidebar.clone());
        sidebar.update_in(cx, |sidebar, window, cx| sidebar.close_active(window, cx));
        cx.run_until_parked();
        assert_eq!(viewed(cx).as_deref(), Some("b.rs"));
    }

    #[gpui::test]
    fn a_files_tab_leads_to_it_in_the_tree(cx: &mut TestAppContext) {
        let project = fake_host::project();
        let root = protocol::FileRoot {
            project_id: project.id,
            thread_id: None,
        };
        let state = protocol::HostState {
            projects: vec![project],
            ..protocol::HostState::default()
        };
        let mut connections = fake_host::init(Some(state), DeviceSettings::default(), cx);
        let (workbench, cx) = open_window(1400., cx);
        let mut connection = connections.try_recv().unwrap();
        let mut list = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            while let Ok(message) = connection.received.try_recv() {
                let protocol::ClientMessage::Request {
                    id,
                    command: protocol::Command::ListDirectory { path, .. },
                } = message
                else {
                    continue;
                };
                let entry = |name: String, directory| protocol::DirEntry {
                    hidden: name.starts_with('.'),
                    name,
                    directory,
                };
                let mut entries: Vec<_> =
                    (0..50).map(|n| entry(format!("{n}.rs"), false)).collect();
                if path.split('/').count() < 3 {
                    entries.push(entry("in".into(), true));
                    entries.push(entry(".in".into(), true));
                }
                let result = Ok(protocol::Reply::Entries { entries });
                (connection.host)
                    .try_send(protocol::HostMessage::Response { id, result })
                    .unwrap();
                cx.run_until_parked();
            }
        };
        cx.update(|window, cx| {
            let project = client::ProjectRef {
                host: client::Client::local(cx).host_id(),
                project: root.project_id,
            };
            Workspace::global(cx).update(cx, |workspace, cx| {
                workspace.new_thread(project, window, cx)
            });
        });
        let reveal = |root, path: &str, cx: &mut VisualTestContext| {
            let place = FilePlace {
                host: cx.update(|_, cx| client::Client::local(cx).host_id()),
                root,
                path: path.into(),
            };
            let in_tree = cx.update(|_, cx| place.is_in_tree(cx));
            let sidebar = workbench.read_with(cx, |workbench, _| workbench.right_sidebar.clone());
            sidebar.update(cx, |_, cx| cx.emit(RevealInTree(place)));
            in_tree
        };
        // The row it's in, if it's in view.
        let shown = |path: &str, cx: &mut VisualTestContext| {
            workbench.read_with(cx, |workbench, cx| {
                let (paths, scrolled) = workbench.file_tree.as_ref()?.read(cx).shown_paths();
                let row = paths.iter().position(|shown| *shown == path)?;
                let top = px(26.) * row as f32 - scrolled;
                (top >= px(0.) && top < px(500.)).then_some(row)
            })
        };

        toggle(&workbench, Panel::FileTree, cx);
        assert_eq!(shown("0.rs", cx), None);
        assert!(reveal(root, "in/in/40.rs", cx));
        list(cx);
        assert_eq!(shown("in/in/40.rs", cx), Some(50 + 1 + 50 + 1 + 40));

        assert!(reveal(root, "gone/a.rs", cx));
        list(cx);
        assert!(shown("in/in/40.rs", cx).is_some(), "it stays where it is");

        reveal(root, "in/.in/3.rs", cx);
        list(cx);
        assert!(shown("in/.in/3.rs", cx).is_some(), "hidden files show then");

        let elsewhere = protocol::FileRoot {
            project_id: protocol::ProjectId::generate(),
            ..root
        };
        assert!(!reveal(elsewhere, "0.rs", cx));
        list(cx);
        assert!(shown("in/.in/3.rs", cx).is_some());
    }

    #[gpui::test]
    fn the_tree_follows_what_git_says(cx: &mut TestAppContext) {
        use protocol::{ClientMessage, Command, GitChange, GitStatus, HostMessage, Reply};
        let project = fake_host::project();
        let root = protocol::FileRoot {
            project_id: project.id,
            thread_id: None,
        };
        let state = protocol::HostState {
            projects: vec![project],
            ..protocol::HostState::default()
        };
        let mut connections = fake_host::init(Some(state), DeviceSettings::default(), cx);
        let (workbench, cx) = open_window(1400., cx);
        let mut connection = connections.try_recv().unwrap();
        cx.update(|window, cx| {
            let project = client::ProjectRef {
                host: client::Client::local(cx).host_id(),
                project: root.project_id,
            };
            Workspace::global(cx).update(cx, |workspace, cx| {
                workspace.new_thread(project, window, cx)
            });
        });
        let host = connection.host.clone();
        // How often it asked, each time told that `a.rs` is `status`.
        let mut answer = |status, cx: &mut VisualTestContext| {
            cx.run_until_parked();
            let mut asked = 0;
            while let Ok(message) = connection.received.try_recv() {
                if let ClientMessage::Request {
                    id,
                    command: Command::ListChanges { root: of },
                } = message
                {
                    assert_eq!(of, root);
                    asked += 1;
                    let changes = vec![GitChange {
                        path: "src/a.rs".into(),
                        status,
                    }];
                    let result = Ok(Reply::Changes { changes });
                    (connection.host)
                        .try_send(HostMessage::Response { id, result })
                        .unwrap();
                    cx.run_until_parked();
                }
            }
            asked
        };
        let shown = |cx: &mut VisualTestContext| {
            workbench.read_with(cx, |workbench, cx| {
                let tree = workbench.file_tree.as_ref().unwrap().read(cx);
                assert_eq!(tree.change("src"), tree.change("src/a.rs"));
                tree.change("src/a.rs")
            })
        };
        let pause = |cx: &mut VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(2));
        };
        assert_eq!(answer(GitStatus::New, cx), 1);
        assert_eq!(shown(cx), Some(GitStatus::New));

        for _ in 0..3 {
            host.try_send(HostMessage::FilesChanged {
                root,
                paths: vec!["src/a.rs".into()],
                rescan: false,
            })
            .unwrap();
            cx.run_until_parked();
        }
        assert_eq!(answer(GitStatus::Modified, cx), 0, "it asked just now");
        pause(cx);
        assert_eq!(answer(GitStatus::Modified, cx), 1);
        assert_eq!(shown(cx), Some(GitStatus::Modified));
        pause(cx);
        assert_eq!(answer(GitStatus::New, cx), 0, "nothing changed");

        let head = Some(protocol::GitHead {
            branch: Some("main".into()),
            commit: Some("abc".into()),
        });
        host.try_send(HostMessage::GitHead { root, head }).unwrap();
        assert_eq!(answer(GitStatus::New, cx), 1);
        assert_eq!(shown(cx), Some(GitStatus::New));
    }

    // As the shell does it: over other text, and uncached around a restart.
    struct Shell {
        workbench: Entity<Workbench>,
        lines: usize,
        cached: bool,
    }

    impl Render for Shell {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let workbench = match self.cached {
                true => self.workbench.clone().cached(fill()).into_any_element(),
                false => self.workbench.clone().into_any_element(),
            };
            div()
                .size_full()
                .child(
                    (div().absolute()).children((0..self.lines).map(|line| format!("line {line}"))),
                )
                .child(workbench)
        }
    }

    #[gpui::test]
    fn staging_right_after_the_cached_panels_were_reused(cx: &mut TestAppContext) {
        let (workbench, _) = setup(1400., cx);
        let (shell, cx) = cx.add_window_view(|_, _| Shell {
            workbench,
            lines: 40,
            cached: true,
        });
        resize_window(1400., cx);
        let mut draw = |lines, cached, staged| {
            shell.update(cx, |shell, cx| {
                (shell.lines, shell.cached) = (lines, cached);
                shell.workbench.update(cx, |this, _| this.staged = staged);
                cx.notify();
            });
            cx.run_until_parked();
        };
        let shown = Fade {
            opacity: 1.,
            rise: 0.,
        };
        draw(0, true, None);
        draw(0, false, Some([shown; 3]));
        draw(0, false, Some([shown; 3]));
        draw(0, false, None);
        draw(0, true, None);
    }
}
