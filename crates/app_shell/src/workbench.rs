use gpui::{
    AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Render, StyleRefinement, Styled, Window, div, prelude::FluentBuilder,
    px,
};
use settings::Settings;
use sidebar::Sidebar;
use theme::ActiveTheme;
use ui::{ResizablePanel, Side};
use workspace::Workspace;

use crate::{Category, RightSidebar, file_tree::FileTree};

const RADIUS: Pixels = px(10.);

// Cached so a notify in one panel doesn't re-render its siblings. Each sits in a definite-size
// slot.
fn fill() -> StyleRefinement {
    StyleRefinement::default().size_full()
}

const LEFT_SIDEBAR: SidebarSize = SidebarSize {
    default: px(256.),
    min: px(180.),
    max: px(480.),
};
const RIGHT_SIDEBAR: SidebarSize = SidebarSize {
    default: px(420.),
    min: px(320.),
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
    sidebar: Entity<Sidebar>,
    right_sidebar: Entity<RightSidebar>,
}

impl Workbench {
    /// The sidebars come back from the device settings as they were last left.
    pub fn new(sidebar: Entity<Sidebar>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let right_sidebar = cx.new(RightSidebar::new);
        let file_tree = cx
            .device_settings()
            .workbench
            .file_tree_open
            .unwrap_or(true)
            .then(|| cx.new(|cx| FileTree::new(window, cx)));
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
            sidebar,
            right_sidebar,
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

    pub fn left_sidebar_open(&self) -> bool {
        self.left_sidebar_open
    }

    pub fn right_sidebar_open(&self) -> bool {
        self.right_sidebar_open
    }

    pub fn right_sidebar_maximized(&self) -> bool {
        self.right_sidebar_open && self.right_sidebar_maximized
    }

    pub fn left_sidebar_width(&self) -> Pixels {
        self.left_sidebar_width
    }

    pub fn right_sidebar_width(&self) -> Pixels {
        self.right_sidebar_width
    }

    pub fn file_tree_open(&self) -> bool {
        self.file_tree.is_some()
    }

    pub(super) fn file_search_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.file_tree
            .as_ref()
            .is_some_and(|tree| tree.read(cx).search_focused(window, cx))
    }

    pub fn toggle_file_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_tree = self
            .file_tree
            .is_none()
            .then(|| cx.new(|cx| FileTree::new(window, cx)));
        self.save(cx);
    }

    pub fn toggle_left_sidebar(&mut self, cx: &mut Context<Self>) {
        self.left_sidebar_open = !self.left_sidebar_open;
        self.save(cx);
    }

    pub fn toggle_right_sidebar(&mut self, cx: &mut Context<Self>) {
        self.right_sidebar_open = !self.right_sidebar_open;
        self.right_sidebar_maximized = false;
        self.save(cx);
    }

    pub fn toggle_right_sidebar_maximized(&mut self, cx: &mut Context<Self>) {
        if self.right_sidebar_open {
            self.right_sidebar_maximized = !self.right_sidebar_maximized;
            cx.notify();
        } else {
            self.right_sidebar_open = true;
            self.right_sidebar_maximized = true;
            self.save(cx);
        }
    }

    pub fn set_left_sidebar_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        self.left_sidebar_width = width.clamp(LEFT_SIDEBAR.min, LEFT_SIDEBAR.max);
        self.save(cx);
    }

    pub fn set_right_sidebar_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        self.right_sidebar_width = width.clamp(RIGHT_SIDEBAR.min, RIGHT_SIDEBAR.max);
        self.save(cx);
    }

    fn save(&self, cx: &mut Context<Self>) {
        let category = self.category.id().to_owned();
        let (left_open, right_open) = (self.left_sidebar_open, self.right_sidebar_open);
        let (left_width, right_width) = (self.left_sidebar_width, self.right_sidebar_width);
        cx.update_device_settings(|settings| {
            let state = &mut settings.workbench;
            state.file_tree_open = Some(self.file_tree_open());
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let this = cx.entity().downgrade();
        let (left, center) = match self.category {
            Category::Threads => (
                self.sidebar.clone().cached(fill()).into_any_element(),
                Workspace::global(cx).cached(fill()).into_any_element(),
            ),
        };
        let maximized = self.right_sidebar_maximized();
        let center = if maximized {
            self.right_sidebar.clone().cached(fill()).into_any_element()
        } else {
            center
        };

        div()
            .size_full()
            .flex()
            .bg(colors.bg)
            .border_1()
            .border_color(colors.border)
            .rounded(RADIUS)
            .overflow_hidden()
            .when(self.left_sidebar_open, |el| {
                let this = this.clone();
                el.child(
                    ResizablePanel::new("left-sidebar", Side::Right)
                        .size(self.left_sidebar_width)
                        .min_size(LEFT_SIDEBAR.min)
                        .max_size(LEFT_SIDEBAR.max)
                        .on_resize(move |width, _, cx| {
                            this.update(cx, |this, cx| this.set_left_sidebar_width(width, cx))
                                .ok();
                        })
                        .h_full()
                        .border_r_1()
                        .border_color(colors.border)
                        .child(left),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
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
            .when(self.right_sidebar_open && !maximized, |el| {
                let this = this.clone();
                el.child(
                    ResizablePanel::new("right-sidebar", Side::Left)
                        .size(self.right_sidebar_width)
                        .min_size(RIGHT_SIDEBAR.min)
                        .max_size(RIGHT_SIDEBAR.max)
                        .on_resize(move |width, _, cx| {
                            this.update(cx, |this, cx| this.set_right_sidebar_width(width, cx))
                                .ok();
                        })
                        .h_full()
                        .border_l_1()
                        .border_color(colors.border)
                        .child(self.right_sidebar.clone().cached(fill())),
                )
            })
            .when_some(self.file_tree.as_ref(), |el, tree| {
                el.child(
                    ResizablePanel::new("file-tree", Side::Left)
                        .size(self.file_tree_width)
                        .min_size(FILE_TREE.min)
                        .max_size(FILE_TREE.max)
                        .on_resize(move |width, _, cx| {
                            this.update(cx, |this, cx| {
                                this.file_tree_width = width.clamp(FILE_TREE.min, FILE_TREE.max);
                                this.save(cx);
                            })
                            .ok();
                        })
                        .h_full()
                        .border_l_1()
                        .border_color(colors.border)
                        .child(tree.clone().cached(fill())),
                )
            })
    }
}
