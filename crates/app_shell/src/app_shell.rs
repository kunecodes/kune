use std::time::Duration;

use client::{Client, ConnectionStatus, HostStoreEvent};
use command_palette::CommandPalette;
use gpui::{
    App, AppContext, Context, DismissEvent, Entity, FocusHandle, InteractiveElement, IntoElement,
    MouseButton, NavigationDirection, ParentElement, Render, StyleRefinement, Styled, Subscription,
    Window, canvas, div, prelude::FluentBuilder,
};
use notifications::{Notifier, NotifierEvent};
use platform::{TITLE_BAR_HEIGHT, TitleBar};
use settings::Settings;
use settings_ui::{FolderBrowser, SettingsModal, folder_browser_modal};
use sidebar::{NavItem, Sidebar};
use theme::{ActiveTheme, Themes};
use thread_view::{AddFirstProject, CycleAccess, SetUpDictation};
use ui::{IconName, Presence, SansFont, Toast, ToastKind, inert};
use updater::{Baton, Updater};
use workspace::Workspace;

use crate::{
    ActivateLastTab, ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5,
    ActivateTab6, ActivateTab7, ActivateTab8, AddProject, CONTEXT, Category, CloseTab, GoBack,
    GoForward, NewTerminal, NewThread, NextTab, PanelKind, PreviousTab, ReopenTab, ShowThreads,
    ShowWelcome, ToggleChanges, ToggleCommandPalette, ToggleFileTree, ToggleHistory,
    ToggleLeftSidebar, ToggleRightSidebar, ToggleRightSidebarMaximized, ToggleSettings,
    approval::approval_dialog,
    connection::ConnectionToast,
    layout::Panel,
    rail::rail,
    top_bar::top_bar,
    transition::{Pose, Transition},
    update,
    welcome::{Welcome, WelcomeEvent},
    workbench::{GUTTER, Workbench},
};

// The first run's screen, over everything but the dialogs.
struct WelcomeState {
    // Until the host has said whether there are projects, which decides if it's needed.
    undecided: bool,
    open: bool,
    // Kept until it has faded out.
    view: Option<(Entity<Welcome>, Subscription)>,
    presence: Presence,
}

const WELCOME_FADE: Duration = Duration::from_millis(260);

pub struct AppShell {
    focus_handle: FocusHandle,
    sidebar: Entity<Sidebar>,
    workbench: Entity<Workbench>,
    settings_open: bool,
    command_palette_open: bool,
    folder_browser: Option<(Entity<FolderBrowser>, Subscription)>,
    welcome: WelcomeState,
    transition: Option<Transition>,
    // What the new version says once it has unfolded.
    arrival: Option<Toast>,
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
                    NavItem::new("New thread", IconName::Plus, NewThread),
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
            cx.subscribe_in(
                &Client::local(cx).host_store(),
                window,
                |this, _, event, window, cx| {
                    if matches!(
                        event,
                        HostStoreEvent::HarnessUpdated | HostStoreEvent::Snapshot
                    ) {
                        this.decide_welcome(window, cx);
                        cx.notify();
                    }
                },
            ),
            cx.observe(&Client::local(cx).status(), |_, _, cx| cx.notify()),
            // A narrower window can hide panels.
            cx.observe_window_bounds(window, Self::keep_focus),
        ];
        theme::follow_system(window);
        observers.push(cx.observe_global::<Themes>(|_, cx| announce_themes(cx)));
        // Devices asking to control this one.
        if let Some(devices) = devices::Devices::try_global(cx) {
            observers.push(cx.observe(&devices, |_, _, cx| cx.notify()));
        }
        if let Some(updater) = Updater::try_global(cx) {
            observers.push(cx.observe(&updater, |_, _, cx| cx.notify()));
            observers.push(cx.subscribe(&updater, |_, _, event, cx| update::on_event(event, cx)));
        }
        let notifier = cx.new(|cx| Notifier::new(&workspace, window, cx));
        observers.push(cx.subscribe_in(&notifier, window, Self::on_notification));
        let mut this = Self {
            focus_handle,
            sidebar,
            workbench,
            settings_open: false,
            command_palette_open: false,
            folder_browser: None,
            welcome: WelcomeState {
                undecided: !cx.device_settings().welcomed,
                open: false,
                view: None,
                presence: Presence::with_timing(WELCOME_FADE, WELCOME_FADE, |t| {
                    1. - (1. - t).powi(3)
                }),
            },
            transition: None,
            arrival: None,
            _connection_toast: cx.new(|cx| ConnectionToast::new(&workspace, cx)),
            _notifier: notifier,
            _observers: observers,
        };
        this.decide_welcome(window, cx);
        this
    }

    // Someone who has projects from before there was a welcome doesn't need one.
    fn decide_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = Client::local(cx).host_store();
        if !self.welcome.undecided || !store.read(cx).is_loaded() {
            return;
        }
        self.welcome.undecided = false;
        if store.read(cx).projects().is_empty() {
            self.open_welcome(window, cx);
            self.welcome.presence.snap(true);
        } else {
            cx.update_device_settings(|settings| settings.welcomed = true);
        }
    }

    fn open_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome.open {
            return;
        }
        let view = cx.new(|cx| Welcome::new(window, cx));
        let done = cx.subscribe_in(&view, window, Self::on_welcome_done);
        self.welcome.view = Some((view.clone(), done));
        self.welcome.open = true;
        // What's under it leaves the tree, focus with it.
        view.update(cx, |view, cx| view.focus(window, cx));
        cx.notify();
    }

    fn on_welcome_done(
        &mut self,
        _: &Entity<Welcome>,
        event: &WelcomeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let project = match *event {
            WelcomeEvent::Done(project) => project,
            WelcomeEvent::Rested => {
                // Its mark stands where the transition's starts. Something else may have closed
                // it on the way, or an update begun.
                if self.welcome.open && self.transition.is_none() {
                    self.welcome.presence.snap(false);
                    self.transition = Some(Transition::open());
                }
                self.welcome.open = false;
                return;
            }
        };
        cx.update_device_settings(|settings| settings.welcomed = true);
        if let Some(project) = project {
            Workspace::global(cx).update(cx, |workspace, cx| {
                workspace.new_thread(project, window, cx)
            });
        }
        if cx.reduce_motion() {
            self.welcome.open = false;
            self.focus_workspace(window, cx);
        } else {
            // The workspace isn't drawn until it unfolds, and gets the focus after.
            window.focus(&self.focus_handle, cx);
        }
    }

    fn show_welcome(&mut self, _: &ShowWelcome, window: &mut Window, cx: &mut Context<Self>) {
        self.open_welcome(window, cx);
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
        self.folder_browser = None;
        self.welcome.open = false;
        cx.notify();
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.open_thread(thread, false, window, cx);
            workspace.focus_active(window, cx);
        });
    }

    // Folds the app into the mark, for the next version to take over from. It doesn't unfold
    // again.
    pub fn fold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let version = Updater::global(cx).read(cx).current().to_string();
        let faded = cx.reduce_motion() || self.welcome.open;
        self.transition = Some(Transition::fold(version.into(), faded));
        self.settings_open = false;
        self.command_palette_open = false;
        self.folder_browser = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    // How long until the mark stands still, for the next version to be drawn over it.
    pub fn rest(&mut self) -> Duration {
        (self.transition.as_mut()).map_or(Duration::ZERO, Transition::rest)
    }

    // Starts as the version before left off: as the still mark.
    pub fn arrive(&mut self, baton: &Baton, cx: &mut Context<Self>) {
        let version = Updater::global(cx).read(cx).current().clone();
        let to = version.to_string();
        // After a failed update it's the same version again.
        self.arrival = Some(match &baton.failed {
            None => update::success_toast(&version, baton.stopped),
            Some(failed) => update::failure_toast(
                format!("{failed} didn't start"),
                format!("You're still on {version}"),
            ),
        });
        self.transition = Some(Transition::arrive(
            baton.from.clone().into(),
            to.into(),
            cx.reduce_motion(),
        ));
        cx.notify();
    }

    // Unfolds, once the version before has closed its window.
    pub fn unfold(&mut self, cx: &mut Context<Self>) {
        if let Some(transition) = &mut self.transition {
            transition.go();
            cx.notify();
        }
    }

    fn step_transition(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Pose> {
        let transition = self.transition.as_mut()?;
        if self.welcome.open {
            transition.only_fade();
        }
        let loaded = !self.welcome.undecided && Workspace::global(cx).read(cx).is_restored();
        let pose = transition.pose(loaded);
        if pose.is_some() {
            window.request_animation_frame();
            return pose;
        }
        self.transition = None;
        if let Some(toast) = self.arrival.take() {
            toast.show(cx);
        }
        let this = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            this.update(cx, |this, cx| {
                if !this.welcome.open {
                    this.focus_workspace(window, cx);
                }
                cx.notify();
            })
            .ok();
        });
        None
    }

    pub fn workbench(&self) -> &Entity<Workbench> {
        &self.workbench
    }

    fn toggle_settings(&mut self, _: &ToggleSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        self.folder_browser = None;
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

    // A draft that has the agent write a theme into the themes folder, for the user to finish.
    fn make_theme(
        &mut self,
        _: &settings_ui::MakeTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The folder is on this device, so the agent has to be too.
        let local = Client::local(cx);
        let selected = (self.sidebar.read(cx).selected_project(cx))
            .filter(|project| project.host == local.host_id());
        let first = || Some(local.project_ref(local.host_store().read(cx).projects().first()?.id));
        let Some(project) = selected.or_else(first) else {
            Toast::new(ToastKind::Info, "Add a project on this device first").show(cx);
            return;
        };
        let guide = match theme::guide(cx) {
            Ok(guide) => guide,
            Err(err) => {
                tracing::warn!("couldn't write the themes guide: {err}");
                Toast::new(ToastKind::Error, "Couldn't open the themes folder")
                    .description(err.to_string())
                    .show(cx);
                return;
            }
        };
        let text = format!(
            "Make a new Kune theme. Read {} for the format, and save it as a file in that folder. \
             It should look like: ",
            guide.display()
        );
        self.settings_open = false;
        cx.notify();
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.new_thread_with_text(project, text.into(), window, cx);
            workspace.focus_active(window, cx);
        });
    }

    fn toggle_command_palette(
        &mut self,
        _: &ToggleCommandPalette,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_palette_open = !self.command_palette_open;
        self.folder_browser = None;
        cx.notify();
    }

    fn add_project(&mut self, _: &AddProject, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome.open {
            if let Some((welcome, _)) = &self.welcome.view {
                welcome.update(cx, |welcome, cx| welcome.choose_folder(window, cx));
            }
            return;
        }
        if self.folder_browser.is_some() {
            return;
        }
        // Two open modals pull the focus from each other.
        self.settings_open = false;
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.close_folder_browser(cx));
        let browser = cx.new(|cx| FolderBrowser::new(Client::local(cx), window, cx));
        let closed = cx.subscribe(&browser, |this, _, _: &DismissEvent, cx| {
            this.folder_browser = None;
            cx.notify();
        });
        self.folder_browser = Some((browser, closed));
        cx.notify();
    }

    fn new_thread(&mut self, _: &NewThread, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.sidebar.read(cx).selected_project(cx);
        Workspace::global(cx).update(cx, |workspace, cx| match project {
            Some(project) => workspace.new_thread(project, window, cx),
            // The draft without one is up already.
            None => workspace.focus_active(window, cx),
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

    fn new_terminal(&mut self, _: &NewTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if !self.workbench.read(cx).shows(Panel::RightSidebar, window) {
            self.toggle_panel(Panel::RightSidebar, window, cx);
        }
        let workbench = self.workbench.read(cx);
        if workbench.shows(Panel::RightSidebar, window) {
            let right_sidebar = workbench.right_sidebar().clone();
            right_sidebar.update(cx, |sidebar, cx| {
                sidebar.open(PanelKind::Terminal, window, cx)
            });
        }
    }

    fn toggle_changes(&mut self, _: &ToggleChanges, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_tab(PanelKind::Changes, window, cx);
    }

    fn toggle_history(&mut self, _: &ToggleHistory, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_tab(PanelKind::History, window, cx);
    }

    // Hides it only from inside, so the same key gets there from anywhere and back.
    fn toggle_tab(&mut self, kind: PanelKind, window: &mut Window, cx: &mut Context<Self>) {
        let workbench = self.workbench.read(cx);
        let right_sidebar = workbench.right_sidebar().clone();
        let shown = workbench.shows(Panel::RightSidebar, window);
        if !shown || right_sidebar.read(cx).is_focused(kind, window, cx) {
            self.toggle_panel(Panel::RightSidebar, window, cx);
        }
        if self.workbench.read(cx).shows(Panel::RightSidebar, window) {
            right_sidebar.update(cx, |sidebar, cx| sidebar.show(kind, window, cx));
        }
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

// Runs in every frame, as nothing here is cached, and after it: only then is it known what's
// on screen.
fn sync_pages(hidden: bool) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, cx| {
            window.defer(cx, move |window, cx| html_page::sync(hidden, window, cx));
        },
    )
    .absolute()
    .size_0()
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pose = self.step_transition(window, cx);
        let staged = (pose.as_ref().filter(|pose| !pose.is_faded()))
            .map(|pose| [pose.groups[1], pose.groups[2], pose.groups[3]]);
        // Uncached whenever that changes, so the workbench is never a frame behind the stage.
        let cached = staged.is_none() && self.workbench.read(cx).staged.is_none();
        self.workbench
            .update(cx, |workbench, _| workbench.staged = staged);
        let edges = pose.as_ref().map_or(1., |pose| pose.groups[0].opacity);
        let faded = pose.as_ref().filter(|pose| pose.is_faded());
        let panels = faded.map_or(1., |pose| pose.groups[2].opacity);
        let busy = pose.is_some();
        let open = self.welcome.open;
        let shown = self.welcome.presence.step(open, window, cx);
        if shown == 0. && !open {
            self.welcome.view = None;
        }
        let welcome = self.welcome.view.as_ref().map(|(view, _)| view.clone());
        // Blank until it's known which of the two to show, so neither flashes by.
        let waiting = self.welcome.undecided
            && !matches!(
                Client::local(cx).status().read(cx),
                ConnectionStatus::Disconnected { .. }
            );
        let covered = waiting || (welcome.is_some() && shown == 1.);
        let colors = &cx.theme().colors;
        let workbench = self.workbench.read(cx);
        let stage = (self.transition.as_ref().zip(pose))
            .map(|(transition, pose)| transition.draw(pose, workbench.columns(window)));

        div()
            // Without it no shortcut finds the app while it restarts.
            .when(!busy, |this| this.key_context(CONTEXT))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::add_project))
            .on_action(cx.listener(|this, _: &AddFirstProject, window, cx| {
                this.add_project(&AddProject, window, cx)
            }))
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
            .on_action(cx.listener(Self::new_terminal))
            .on_action(cx.listener(Self::toggle_changes))
            .on_action(cx.listener(Self::toggle_history))
            .on_action(cx.listener(Self::toggle_right_sidebar_maximized))
            .on_action(cx.listener(Self::toggle_settings))
            .on_action(cx.listener(Self::show_device_settings))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::make_theme))
            .on_action(cx.listener(|this, _: &SetUpDictation, window, cx| {
                settings_ui::show_voice(cx);
                this.open_settings(&settings_ui::OpenSettings, window, cx);
            }))
            .on_action(cx.listener(Self::show_welcome))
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
            .children(stage)
            .when(waiting, |this| this.child(TitleBar::new()))
            .when(!covered, |this| {
                this.child(top_bar(
                    workbench.shows(Panel::LeftSidebar, window),
                    workbench.shows(Panel::RightSidebar, window),
                    workbench.right_sidebar_maximized(),
                    workbench.shows(Panel::FileTree, window),
                    edges,
                    window,
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(
                            div()
                                .h_full()
                                .flex_none()
                                .opacity(edges)
                                .child(rail(workbench.category(), cx)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .pr(GUTTER)
                                .pb(GUTTER)
                                .opacity(panels)
                                .child(match cached {
                                    true => (self.workbench.clone())
                                        .cached(StyleRefinement::default().size_full())
                                        .into_any_element(),
                                    false => self.workbench.clone().into_any_element(),
                                }),
                        ),
                )
            })
            .children(welcome.map(|view| {
                div()
                    .absolute()
                    .inset_0()
                    .opacity(shown * panels)
                    .child(inert(view, !open))
            }))
            // Nothing can be pressed on the way; the window's own buttons stay.
            .when(busy, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(TITLE_BAR_HEIGHT)
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .occlude(),
                )
            })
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
            .children(self.folder_browser.as_ref().map(|(browser, _)| {
                let this = cx.entity().downgrade();
                folder_browser_modal(
                    "add-project",
                    browser.clone(),
                    move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.folder_browser = None;
                            cx.notify();
                        })
                        .ok();
                    },
                    cx,
                )
            }))
            // After the settings, so it's drawn over them.
            .children(approval_dialog(cx))
            .when(!busy, |this| this.child(ui::toast_layer(cx)))
            .children(platform::resize_handles(window))
            .child(sync_pages(busy || open || shown > 0. || waiting))
    }
}

// Themes an agent made, or that were put into the folder.
fn announce_themes(cx: &mut App) {
    let arrived = Themes::take_arrived(cx);
    let toast = match arrived.as_slice() {
        [] => return,
        [id] => {
            let Some(theme) = theme::custom(cx).iter().find(|theme| theme.id == *id) else {
                return;
            };
            let id = id.clone();
            Toast::new(ToastKind::Success, format!("“{}” is ready", theme.name()))
                .action("Use it", move |_, cx| theme::select(&id, cx))
        }
        many => Toast::new(ToastKind::Success, format!("{} themes added", many.len())),
    };
    toast.show(cx);
}
