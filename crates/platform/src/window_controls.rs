use gpui::{
    App, Decorations, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;
use ui::{Icon, IconName, IconSize};

use crate::{MAC, WINDOWS};

/// Minimize/maximize/close for Windows and Linux with client-side decorations; `None` on macOS
/// (native traffic lights) and when the Linux compositor draws its own frame.
pub(crate) fn window_controls(window: &Window, cx: &App) -> Option<impl IntoElement> {
    let client_drawn = WINDOWS || matches!(window.window_decorations(), Decorations::Client { .. });
    if MAC || !client_drawn {
        return None;
    }
    let (max_icon, max_label) = if window.is_maximized() {
        (IconName::WindowRestore, "Restore")
    } else {
        (IconName::WindowMaximize, "Maximize")
    };
    Some(
        div()
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .pr(px(8.))
            .child(control(
                WindowControlArea::Min,
                IconName::WindowMinimize,
                "Minimize",
                cx,
            ))
            .child(control(WindowControlArea::Max, max_icon, max_label, cx))
            .child(control(
                WindowControlArea::Close,
                IconName::WindowClose,
                "Close",
                cx,
            )),
    )
}

fn control(
    area: WindowControlArea,
    icon: IconName,
    label: &'static str,
    cx: &App,
) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let close = area == WindowControlArea::Close;
    let hover_bg = if close {
        colors.danger.opacity(0.5)
    } else {
        colors.hover
    };
    let hover_fg: Hsla = if close { gpui::white() } else { colors.text };
    let group = SharedString::from(format!("window-control-{label}"));

    div()
        .id(group.clone())
        .group(group.clone())
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .window_control_area(area)
        .size(px(28.))
        .rounded(px(6.))
        .hover(move |style| style.bg(hover_bg))
        .child(
            Icon::new(icon)
                .icon_size(IconSize::Small)
                .text_color(colors.muted)
                .group_hover(group, move |style| style.text_color(hover_fg)),
        )
        // Windows maps these areas to native caption buttons (snap layouts included) and handles
        // the click itself.
        .when(!WINDOWS, |this| {
            this.on_click(move |_, window, _| match area {
                WindowControlArea::Min => window.minimize_window(),
                WindowControlArea::Max => window.zoom_window(),
                WindowControlArea::Close => window.remove_window(),
                WindowControlArea::Drag => {}
            })
        })
}
