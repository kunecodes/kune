use gpui::{
    Context, IntoElement, ParentElement, Pixels, Render, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;
use ui::{Color, Text, TextSize};

const LEFT_SIDEBAR_WIDTH: Pixels = px(256.);
const RIGHT_SIDEBAR_WIDTH: Pixels = px(320.);

/// The main area beside the rail: left sidebar, the conversation in the center and the right
/// sidebar (file tree and the like).
pub struct Workbench {
    left_sidebar_open: bool,
    right_sidebar_open: bool,
}

impl Workbench {
    pub fn new() -> Self {
        Self {
            left_sidebar_open: true,
            right_sidebar_open: true,
        }
    }

    pub fn left_sidebar_open(&self) -> bool {
        self.left_sidebar_open
    }

    pub fn right_sidebar_open(&self) -> bool {
        self.right_sidebar_open
    }

    pub fn toggle_left_sidebar(&mut self, cx: &mut Context<Self>) {
        self.left_sidebar_open = !self.left_sidebar_open;
        cx.notify();
    }

    pub fn toggle_right_sidebar(&mut self, cx: &mut Context<Self>) {
        self.right_sidebar_open = !self.right_sidebar_open;
        cx.notify();
    }
}

impl Default for Workbench {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;

        div()
            .size_full()
            .flex()
            .when(self.left_sidebar_open, |this| {
                this.child(
                    placeholder("Sidebar")
                        .w(LEFT_SIDEBAR_WIDTH)
                        .flex_none()
                        .bg(colors.surface)
                        .border_r_1()
                        .border_color(colors.border),
                )
            })
            .child(placeholder("Conversation").flex_1().min_w_0())
            .when(self.right_sidebar_open, |this| {
                this.child(
                    placeholder("Right sidebar")
                        .w(RIGHT_SIDEBAR_WIDTH)
                        .flex_none()
                        .bg(colors.surface)
                        .border_l_1()
                        .border_color(colors.border),
                )
            })
    }
}

fn placeholder(label: impl Into<SharedString>) -> gpui::Div {
    div().h_full().flex().items_center().justify_center().child(
        Text::new(label.into())
            .size(TextSize::Small)
            .color(Color::Muted),
    )
}
