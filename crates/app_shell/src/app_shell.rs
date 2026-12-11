use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Subscription, Window, div, px,
};
use settings_ui::SettingsModal;
use theme::ActiveTheme;

use crate::{
    OpenSettings, ToggleLeftSidebar, ToggleRightSidebar, rail::rail, top_bar::top_bar,
    workbench::Workbench,
};

/// The window's root view: the top bar across the top, the rail down the left and the
/// [`Workbench`] filling the rest.
pub struct AppShell {
    focus_handle: FocusHandle,
    workbench: Entity<Workbench>,
    settings_open: bool,
    _workbench_observer: Subscription,
}

impl AppShell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        // With nothing focused GPUI dispatches actions at the window root, above this view's
        // handlers.
        window.focus(&focus_handle, cx);
        let workbench = cx.new(Workbench::new);
        let _workbench_observer = cx.observe(&workbench, |_, _, cx| cx.notify());
        Self {
            focus_handle,
            workbench,
            settings_open: false,
            _workbench_observer,
        }
    }

    pub fn workbench(&self) -> &Entity<Workbench> {
        &self.workbench
    }

    fn open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = true;
        cx.notify();
    }

    fn toggle_left_sidebar(
        &mut self,
        _: &ToggleLeftSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workbench
            .update(cx, |workbench, cx| workbench.toggle_left_sidebar(cx));
    }

    fn toggle_right_sidebar(
        &mut self,
        _: &ToggleRightSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workbench
            .update(cx, |workbench, cx| workbench.toggle_right_sidebar(cx));
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let workbench = self.workbench.read(cx);

        div()
            .key_context("AppShell")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::toggle_left_sidebar))
            .on_action(cx.listener(Self::toggle_right_sidebar))
            .on_action(cx.listener(Self::open_settings))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.surface)
            .border_1()
            .border_color(colors.border)
            .text_color(colors.text)
            .child(top_bar(
                workbench.left_sidebar_open(),
                workbench.right_sidebar_open(),
                window,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(rail())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pr(px(6.))
                            .pb(px(6.))
                            .child(self.workbench.clone()),
                    ),
            )
            .child(
                SettingsModal::new("settings")
                    .open(self.settings_open)
                    .on_dismiss({
                        let this = cx.entity().downgrade();
                        move |_, cx| {
                            this.update(cx, |this, cx| {
                                this.settings_open = false;
                                cx.notify();
                            })
                            .ok();
                        }
                    }),
            )
            .children(platform::resize_handles(window))
    }
}
