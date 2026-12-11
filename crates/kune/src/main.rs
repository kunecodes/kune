// Hide the console window in release builds; debug builds keep it for logs and panics.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use assets::Assets;
use gpui::{
    App, AppContext, Context, IntoElement, ParentElement, QuitMode, Render, SharedString, Styled,
    TaskExt, Window, WindowOptions, div, px, size,
};
use gpui_platform::application;
use platform::TitleBar;
use theme::ActiveTheme;

struct HelloWorld {
    text: SharedString,
}

impl Render for HelloWorld {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.bg)
            .border_1()
            .border_color(colors.border)
            .text_color(colors.text)
            .child(TitleBar::new())
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_center()
                    .items_center()
                    .text_xl()
                    .child(format!("Hello, {}!", self.text)),
            )
            .children(platform::resize_handles(window))
    }
}

fn main() {
    paths::ensure_dirs().expect("failed to create Kune data directories");
    let _log_guard = logging::init("kune");

    application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            theme::init(cx);
            ui::init(cx);
            platform::init(cx);
            let (window_bounds, display_id) =
                platform::restore_window_bounds(size(px(1200.0), px(800.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(window_bounds),
                    display_id,
                    window_min_size: Some(size(px(800.0), px(500.0))),
                    ..platform::window_options()
                },
                |window, cx| {
                    cx.new(|cx| {
                        platform::persist_window_state(window, cx);
                        HelloWorld {
                            text: "World".into(),
                        }
                    })
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
