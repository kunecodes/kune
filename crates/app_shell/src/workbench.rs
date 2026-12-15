use gpui::{
    Context, Entity, IntoElement, ParentElement, Pixels, Render, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use settings::{Settings, WorkbenchState};
use sidebar::Sidebar;
use theme::ActiveTheme;
use ui::{Color, ResizablePanel, Side, Text, TextSize};
use workspace::Workspace;

use crate::Category;

const RADIUS: Pixels = px(10.);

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
    sidebar: Entity<Sidebar>,
}

impl Workbench {
    /// The sidebars come back from the device settings as they were last left.
    pub fn new(sidebar: Entity<Sidebar>, cx: &mut Context<Self>) -> Self {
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
            sidebar,
        }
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
        let state = WorkbenchState {
            category: Some(self.category.id().to_owned()),
            left_sidebar_open: Some(self.left_sidebar_open),
            right_sidebar_open: Some(self.right_sidebar_open),
            left_sidebar_width: Some(self.left_sidebar_width.as_f32()),
            right_sidebar_width: Some(self.right_sidebar_width.as_f32()),
        };
        cx.update_device_settings(|settings| settings.workbench = state);
        cx.notify();
    }
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let this = cx.entity().downgrade();
        let (left, center) = match self.category {
            Category::Threads => (
                self.sidebar.clone().into_any_element(),
                Workspace::global(cx).into_any_element(),
            ),
        };
        let maximized = self.right_sidebar_maximized();
        let center = if maximized {
            right_sidebar().into_any_element()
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
            .child(div().flex_1().min_w_0().h_full().child(center))
            .when(self.right_sidebar_open && !maximized, |el| {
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
                        .child(right_sidebar()),
                )
            })
    }
}

fn right_sidebar() -> gpui::Div {
    placeholder("Right sidebar")
}

fn placeholder(label: impl Into<SharedString>) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            Text::new(label.into())
                .size(TextSize::Small)
                .color(Color::Muted),
        )
}
