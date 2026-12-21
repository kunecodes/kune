use client::{Client, HostStoreEvent};
use command_palette::CommandPalette;
use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, MouseButton,
    NavigationDirection, ParentElement, Render, StyleRefinement, Styled, Subscription, Window, div,
};
use notifications::{Notifier, NotifierEvent};
use settings_ui::SettingsModal;
use sidebar::{NavItem, Sidebar};
use theme::ActiveTheme;
use thread_view::CycleAccess;
use ui::{IconName, SansFont};
use workspace::Workspace;

use crate::{
    ActivateLastTab, ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5,
    ActivateTab6, ActivateTab7, ActivateTab8, AddProject, CONTEXT, Category, CloseTab, GoBack,
    GoForward, NewThread, NextTab, PreviousTab, ReopenTab, ShowThreads, ToggleCommandPalette,
    ToggleFileTree, ToggleLeftSidebar, ToggleRightSidebar, ToggleRightSidebarMaximized,
    ToggleSettings,
    approval::approval_dialog,
    connection::ConnectionToast,
    layout::Panel,
    rail::rail,
    top_bar::top_bar,
    workbench::{GUTTER, Workbench},
};

pub struct AppShell {
    focus_handle: FocusHandle,
    sidebar: Entity<Sidebar>,
    workbench: Entity<Workbench>,
    settings_open: bool,
    command_palette_open: bool,
    _connection_toast: Entity<ConnectionToast>,
    _notifier: Entity<Notifier>,
    _observers: Vec<Subscription>,
}

impl AppShell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        // With nothing focused GPUI dispatches actions at the window root, above this view's
        // handlers.
        window.focus(&focus_handle, cx);
        let workspace = Workspace::init(window, cx);
        let sidebar = cx.new(|cx| {
            Sidebar::new(
                vec![
                    NavItem::new("New thread", IconName::Plus, NewThread).opens_draft(),
                    NavItem::new("Search", IconName::Search, ToggleCommandPalette),
                    NavItem::new("Add project", IconName::AddFolder, AddProject),
                ],
                cx,
            )
        });
        let workbench = cx.new(|cx| Workbench::new(sidebar.clone(), window, cx));
        let mut observers = vec![
            cx.observe(&workbench, |_, _, cx| cx.notify()),
            // The tabs and back / forward live in the top bar.
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            // Who's signed in shows in the rail.
            cx.observe(&account::Account::global(cx), |_, _, cx| cx.notify()),
            // So does the agents' usage.
            cx.subscribe(&Client::local(cx).host_store(), |_, _, event, cx| {
                if matches!(
                    event,
                    HostStoreEvent::HarnessUpdated | HostStoreEvent::Snapshot
                ) {
                    cx.notify();
                }
            }),
            // A narrower window can hide panels.
            cx.observe_window_bounds(window, Self::keep_focus),
        ];
        // Devices asking to control this one.
        if let Some(devices) = devices::Devices::try_global(cx) {
            observers.push(cx.observe(&devices, |_, _, cx| cx.notify()));
        }
        let notifier = cx.new(|cx| Notifier::new(&workspace, window, cx));
        observers.push(cx.subscribe_in(&notifier, window, Self::on_notification));
        Self {
            focus_handle,
            sidebar,
            workbench,
            settings_open: false,
            command_palette_open: false,
            _connection_toast: cx.new(|cx| ConnectionToast::new(&workspace, cx)),
            _notifier: notifier,
            _observers: observers,
        }
    }

    // Shows the notification's thread; for a device asking to pair, its dialog is up already.
    fn on_notification(
        &mut self,
        _: &Entity<Notifier>,
        event: &NotifierEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.activate(true);
        window.activate_window();
        let NotifierEvent::Activated(Some(thread)) = *event else {
            return;
        };
        self.settings_open = false;
        self.command_palette_open = false;
        cx.notify();
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.open_thread(thread, false, window, cx);
            workspace.focus_active(window, cx);
        });
    }

    pub fn workbench(&self) -> &Entity<Workbench> {
        &self.workbench
    }

    fn toggle_settings(&mut self, _: &ToggleSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        cx.notify();
    }

    fn show_device_settings(
        &mut self,
        _: &settings_ui::ShowDeviceSettings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        settings_ui::show_devices(cx);
        self.settings_open = true;
        cx.notify();
    }

    fn open_settings(
        &mut self,
        _: &settings_ui::OpenSettings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_open = true;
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
        sidebar::add_project(cx);
    }

    fn new_thread(&mut self, _: &NewThread, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.sidebar.read(cx).selected_project(cx) else {
            return;
        };
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.new_thread(project, window, cx)
        });
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.close_active_tab(window, cx));
    }

    fn reopen_tab(&mut self, _: &ReopenTab, window: &mut Window, cx: &mut Context<Self>) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.reopen_tab(window, cx));
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.next_tab(window, cx));
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.previous_tab(window, cx));
    }

    fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.activate_at(ix, window, cx));
    }

    fn activate_last_tab(
        &mut self,
        _: &ActivateLastTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.activate_last(window, cx));
    }

    fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.go_back(window, cx));
    }

    fn go_forward(&mut self, _: &GoForward, window: &mut Window, cx: &mut Context<Self>) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.go_forward(window, cx));
    }

    // Focus outside the thread view (sidebar, top bar, nothing in particular) still switches
    // the shown thread's access.
    fn cycle_access(&mut self, _: &CycleAccess, _: &mut Window, cx: &mut Context<Self>) {
        let view = Workspace::global(cx)
            .read(cx)
            .active_tab()
            .map(|tab| tab.view().clone());
        if let Some(view) = view {
            view.update(cx, |view, cx| view.cycle_access(cx));
        }
    }

    fn show_category(&mut self, category: Category, cx: &mut Context<Self>) {
        self.workbench
            .update(cx, |workbench, cx| workbench.set_category(category, cx));
    }

    fn toggle_left_sidebar(
        &mut self,
        _: &ToggleLeftSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_panel(Panel::LeftSidebar, window, cx);
    }

    fn toggle_right_sidebar(
        &mut self,
        _: &ToggleRightSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_panel(Panel::RightSidebar, window, cx);
    }

    fn toggle_file_tree(
        &mut self,
        _: &ToggleFileTree,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_panel(Panel::FileTree, window, cx);
    }

    fn toggle_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        // Asked before the toggle, as closing the file tree drops it.
        let had_focus = (self.workbench.read(cx)).panel_focused(panel, window, cx);
        self.workbench
            .update(cx, |workbench, cx| workbench.toggle(panel, window, cx));
        if had_focus && !self.workbench.read(cx).shows(panel, window) {
            self.focus_workspace(window, cx);
        } else {
            self.keep_focus(window, cx);
        }
    }

    // A focused view leaving the tree leaves nothing focused, and actions then dispatch above
    // the shell's handlers.
    fn keep_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workbench.read(cx).hides_focus(window, cx) {
            self.focus_workspace(window, cx);
        }
    }

    fn focus_workspace(&self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = Workspace::global(cx);
        if workspace.read(cx).active_tab().is_some()
            && !self.workbench.read(cx).right_sidebar_maximized()
        {
            workspace.update(cx, |workspace, cx| workspace.focus_active(window, cx));
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn toggle_right_sidebar_maximized(
        &mut self,
        _: &ToggleRightSidebarMaximized,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workbench.update(cx, |workbench, cx| {
            workbench.toggle_right_sidebar_maximized(cx)
        });
        self.keep_focus(window, cx);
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
            .on_action(cx.listener(Self::new_thread))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::reopen_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(|this, _: &ActivateTab1, w, cx| this.activate_tab(0, w, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab2, w, cx| this.activate_tab(1, w, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab3, w, cx| this.activate_tab(2, w, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab4, w, cx| this.activate_tab(3, w, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab5, w, cx| this.activate_tab(4, w, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab6, w, cx| this.activate_tab(5, w, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab7, w, cx| this.activate_tab(6, w, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab8, w, cx| this.activate_tab(7, w, cx)))
            .on_action(cx.listener(Self::activate_last_tab))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::go_forward))
            .on_action(cx.listener(Self::cycle_access))
            .on_action(
                cx.listener(|this, _: &ShowThreads, _, cx| {
                    this.show_category(Category::Threads, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go_back(&GoBack, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go_forward(&GoForward, window, cx)),
            )
            .on_action(cx.listener(Self::toggle_file_tree))
            .on_action(cx.listener(Self::toggle_left_sidebar))
            .on_action(cx.listener(Self::toggle_right_sidebar))
            .on_action(cx.listener(Self::toggle_right_sidebar_maximized))
            .on_action(cx.listener(Self::toggle_settings))
            .on_action(cx.listener(Self::show_device_settings))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::toggle_command_palette))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.surface)
            .border_1()
            .border_color(colors.border)
            .sans()
            .text_color(colors.text)
            .child(top_bar(
                workbench.shows(Panel::LeftSidebar, window),
                workbench.shows(Panel::RightSidebar, window),
                workbench.right_sidebar_maximized(),
                workbench.shows(Panel::FileTree, window),
                window,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(rail(workbench.category(), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pr(GUTTER)
                            .pb(GUTTER)
                            .child(
                                self.workbench
                                    .clone()
                                    .cached(StyleRefinement::default().size_full()),
                            ),
                    ),
            )
            // Before the settings: a command that opens them runs as the palette closes, and the
            // palette has to hand focus back first so the settings return it here, not to it.
            .child(
                CommandPalette::new("command-palette")
                    .open(self.command_palette_open)
                    .project(self.sidebar.read(cx).selected_project(cx))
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
            // After the settings, so it's drawn over them.
            .children(approval_dialog(cx))
            .child(ui::toast_layer(cx))
            .children(platform::resize_handles(window))
    }
}
