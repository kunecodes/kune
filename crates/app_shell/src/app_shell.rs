use client::Client;
use command_palette::CommandPalette;
use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, Styled, Subscription, Window, div, px,
};
use settings_ui::SettingsModal;
use theme::ActiveTheme;

use crate::{
    AddProject, CONTEXT, ToggleCommandPalette, ToggleLeftSidebar, ToggleRightSidebar,
    ToggleSettings, rail::rail, top_bar::top_bar, workbench::Workbench,
};

/// The window's root view: the top bar across the top, the rail down the left and the
/// [`Workbench`] filling the rest.
pub struct AppShell {
    focus_handle: FocusHandle,
    workbench: Entity<Workbench>,
    settings_open: bool,
    command_palette_open: bool,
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
            command_palette_open: false,
            _workbench_observer,
        }
    }

    pub fn workbench(&self) -> &Entity<Workbench> {
        &self.workbench
    }

    fn toggle_settings(&mut self, _: &ToggleSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        cx.notify();
    }

    fn toggle_command_palette(
        &mut self,
        _: &ToggleCommandPalette,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_palette_open = !self.command_palette_open;
        cx.notify();
    }

    fn add_project(&mut self, _: &AddProject, _: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add project".into()),
        });
        cx.spawn(async move |_, cx| {
            let path = match paths.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(err)) => {
                    tracing::error!("folder picker failed: {err:#}");
                    None
                }
                _ => None,
            };
            let Some(path) = path else {
                return;
            };
            let created =
                cx.update(|cx| Client::global(cx).create_project(path.as_path().into(), None, cx));
            if let Err(err) = created.await {
                tracing::warn!(path = %path.display(), "couldn't add project: {err}");
            }
        })
        .detach();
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
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::add_project))
            .on_action(cx.listener(Self::toggle_left_sidebar))
            .on_action(cx.listener(Self::toggle_right_sidebar))
            .on_action(cx.listener(Self::toggle_settings))
            .on_action(cx.listener(Self::toggle_command_palette))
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
                cx,
            ))
            .child(
                div().flex_1().min_h_0().flex().child(rail(cx)).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .pr(px(6.))
                        .pb(px(6.))
                        .child(self.workbench.clone()),
                ),
            )
            // Before the settings: a command that opens them runs as the palette closes, and the
            // palette has to hand focus back first so the settings return it here, not to it.
            .child(
                CommandPalette::new("command-palette")
                    .open(self.command_palette_open)
                    .on_dismiss({
                        let this = cx.entity().downgrade();
                        move |_, cx| {
                            this.update(cx, |this, cx| {
                                this.command_palette_open = false;
                                cx.notify();
                            })
                            .ok();
                        }
                    }),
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
