use gpui::{
    App, AppContext as _, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, WindowBounds,
    WindowOptions, div, prelude::FluentBuilder, px, size,
};
use platform::TitleBar;
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, SansFont, Scrollbar, Text, TextSize};

struct StartupError {
    reason: SharedString,
    scroll: ScrollHandle,
}

// Call after `theme::init` and `ui::init`. Closing the window quits.
pub fn show(error: &anyhow::Error, cx: &mut App) {
    let mut reason = format!("{error:#}");
    if let Some(first) = reason.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let reason = reason.into();
    let bounds = WindowBounds::centered(None, size(px(520.), px(300.)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(bounds),
            window_min_size: Some(size(px(400.), px(240.))),
            ..platform::window_options()
        },
        |_, cx| {
            cx.new(|_| StartupError {
                reason,
                scroll: ScrollHandle::new(),
            })
        },
    );
    cx.spawn(async move |cx| {
        if let Err(error) = opened.await {
            tracing::error!("couldn't show why Kune didn't start: {error:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
    cx.activate(true);
}

impl Render for StartupError {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let reason = div()
            .relative()
            .flex_1()
            .min_h_0()
            .rounded(px(8.))
            .bg(colors.bg)
            .border_1()
            .border_color(colors.border)
            .child(
                div()
                    .id("startup-error-reason")
                    .size_full()
                    .p(px(12.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(Text::new(self.reason.clone()).size(TextSize::Small)),
            )
            .child(Scrollbar::vertical(&self.scroll));
        let buttons = div()
            .flex_none()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(
                Button::new("startup-error-quit")
                    .label("Quit")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Large)
                    .on_click(|_, _, cx| cx.quit()),
            )
            // Missing if Kune's folders couldn't be made.
            .when(paths::logs_dir().is_dir(), |this| {
                this.child(
                    Button::new("startup-error-logs")
                        .label("Open logs")
                        .variant(ButtonVariant::Accent)
                        .size(ButtonSize::Large)
                        .on_click(|_, _, cx| cx.open_with_system(paths::logs_dir())),
                )
            });

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.surface)
            .border_1()
            .border_color(colors.border)
            .sans()
            .text_color(colors.text)
            .child(TitleBar::new())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(24.))
                    .pb(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Kune couldn't start"),
                    )
                    .child(reason)
                    .child(buttons),
            )
            .children(platform::resize_handles(window))
    }
}
