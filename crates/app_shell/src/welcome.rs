mod mark;

use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};

use account::{Account, AccountState};
use client::{Client, ClientError, HostStoreEvent, ProjectRef};
use gpui::{
    AnimationExt, AnyElement, App, AppContext, ClipboardItem, Context, DismissEvent, Div, Entity,
    EventEmitter, ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    SpringAnimation, SpringConfig, StatefulInteractiveElement, Styled, Subscription, TaskExt,
    Window, canvas, div, prelude::FluentBuilder, px,
};
use model_picker::harness_mark;
use platform::{TITLE_BAR_HEIGHT, TitleBar};
use protocol::{HarnessActivity, HarnessId, HarnessInfo, HostPath, ProjectId, Timestamp};
use settings::Settings;
use settings_ui::{FolderBrowser, SignInPanel, display_path, folder_browser_modal};
use theme::{ActiveTheme, Theme};
use ui::{
    Button, ButtonSize, ButtonVariant, Color, Icon, IconName, IconSize, Presence, Scrollbar,
    Spinner, Text, TextSize, inert, relative_time,
};

use mark::{CLEARANCE, Mark, Target};

const WIDTH: Pixels = px(460.);
const CARD_PADDING: Pixels = px(16.);
const FOOTER: Pixels = px(60.);
// How far a step comes in from the side.
const SLIDE: f32 = 20.;
const DROP_GROUP: &str = "welcome-drop";

pub(crate) enum WelcomeEvent {
    // With the project to start in, unless it was skipped.
    Done(Option<ProjectRef>),
    // The mark stands still in the middle of the window, for the app to unfold from.
    Rested,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug)]
enum Phase {
    // The mark draws itself, then says hello. It goes on by itself, or at any key or click.
    Blank,
    Drawing,
    Hello,
    Agents,
    Projects,
    Leaving,
}

// Each phase before the first step, and how long the one before it lasts.
const HELLO: [(Duration, Phase); 3] = [
    (Duration::from_millis(160), Phase::Drawing),
    (Duration::from_millis(520), Phase::Hello),
    (Duration::from_millis(1700), Phase::Agents),
];

// How much shows of what belongs to a phase, while they take turns.
struct Shown {
    hello: Presence,
    agents: Presence,
    projects: Presence,
    footer: Presence,
}

impl Default for Shown {
    fn default() -> Self {
        let fade = || Presence::with_timing(ENTER, EXIT, ease_out);
        Self {
            hello: fade(),
            agents: fade(),
            projects: fade(),
            footer: fade(),
        }
    }
}

const ENTER: Duration = Duration::from_millis(380);
const EXIT: Duration = Duration::from_millis(140);

fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

// An agent's install command, under its row.
struct Drawer {
    harness: HarnessId,
    open: bool,
    presence: Presence,
    height: Rc<Cell<Pixels>>,
}

// The first run: gets an agent ready and adds the first projects. Nothing it's told to add is
// added before `start`.
pub(crate) struct Welcome {
    focus_handle: FocusHandle,
    phase: Phase,
    shown: Shown,
    mark: Mark,
    rested: bool,
    // The ones chosen by hand, then the recent ones.
    folders: Vec<Folder>,
    looking: bool,
    picked: Vec<HostPath>,
    // The row the arrow keys are on; the one after the folders is for choosing another.
    cursor: Option<usize>,
    drawer: Option<Drawer>,
    copied: bool,
    starting: bool,
    // Added, and opened once the host's store has it.
    opening: Option<ProjectId>,
    error: Option<SharedString>,
    themes: Vec<(&'static str, Theme)>,
    agents_scroll: ScrollHandle,
    projects_scroll: ScrollHandle,
    browser: Option<(Entity<FolderBrowser>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

struct Folder {
    path: HostPath,
    used_at: Option<Timestamp>,
    harnesses: Vec<HarnessId>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Readiness {
    Missing,
    Checking,
    SignedOut,
    SigningIn,
    Failed,
    Ready,
}

impl EventEmitter<WelcomeEvent> for Welcome {}

impl Welcome {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let client = Client::local(cx);
        client.refresh_harnesses(None, cx).detach_and_log_err(cx);
        let recent = client.recent_folders(cx);
        cx.spawn(async move |this, cx| {
            let recent = recent.await.unwrap_or_else(|error| {
                tracing::warn!("couldn't look for recent folders: {error}");
                Vec::new()
            });
            this.update(cx, |this, cx| {
                this.looking = false;
                this.cursor = None;
                for folder in recent {
                    if !this.folders.iter().any(|known| known.path == folder.path) {
                        this.folders.push(Folder {
                            path: folder.path,
                            used_at: Some(folder.used_at),
                            harnesses: folder.harnesses,
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        let phase = match cx.reduce_motion() {
            true => Phase::Agents,
            false => Phase::Blank,
        };
        if phase == Phase::Blank {
            cx.spawn(async move |this, cx| {
                let mut before = Phase::Blank;
                for (wait, phase) in HELLO {
                    cx.background_executor().timer(wait).await;
                    let went_on = this.update(cx, |this, cx| {
                        let goes_on = this.phase == before;
                        if goes_on {
                            this.go(phase, cx);
                        }
                        goes_on
                    });
                    if !went_on.unwrap_or(false) {
                        return;
                    }
                    before = phase;
                }
            })
            .detach();
        }
        let _subscriptions = vec![
            cx.subscribe(&client.host_store(), |this, _, _: &HostStoreEvent, cx| {
                this.open_added(cx);
                cx.notify();
            }),
            cx.observe(&Account::global(cx), |_, _, cx| cx.notify()),
            // Back from a terminal, where an agent may have been installed or signed in.
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    check_unready(cx);
                }
            }),
            // A field can go while it has the focus, as the one for a sign-in's code does.
            cx.on_focus_lost(window, |this, window, cx| {
                if this.phase != Phase::Leaving {
                    window.focus(&this.focus_handle, cx);
                }
            }),
        ];
        Self {
            focus_handle: cx.focus_handle(),
            phase,
            shown: Shown::default(),
            mark: Mark::default(),
            rested: false,
            folders: Vec::new(),
            looking: true,
            picked: Vec::new(),
            cursor: None,
            drawer: None,
            copied: false,
            starting: false,
            opening: None,
            error: None,
            themes: theme::builtin_names()
                .filter_map(|stem| Some((stem, Theme::builtin(stem)?)))
                .collect(),
            agents_scroll: ScrollHandle::new(),
            projects_scroll: ScrollHandle::new(),
            browser: None,
            _subscriptions,
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    fn go(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.phase = phase;
        self.cursor = None;
        self.error = None;
        cx.notify();
    }

    fn leave(&mut self, project: Option<ProjectRef>, cx: &mut Context<Self>) {
        self.go(Phase::Leaving, cx);
        cx.emit(WelcomeEvent::Done(project));
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A held enter would run through all of it.
        if event.is_held
            || event.keystroke.modifiers.modified()
            || !self.focus_handle.is_focused(window)
        {
            return;
        }
        match (self.phase, event.keystroke.key.as_str()) {
            (Phase::Leaving, _) => return,
            (phase, _) if phase < Phase::Agents => self.go(Phase::Agents, cx),
            // Nothing of a step shows yet, so there's nothing to answer.
            _ if !self.mark.made_room(window.viewport_size().height) => {}
            (Phase::Agents, "enter") => self.go(Phase::Projects, cx),
            (Phase::Projects, "enter") => self.start(cx),
            (Phase::Projects, "escape") if !self.starting => self.go(Phase::Agents, cx),
            (Phase::Projects, "down") => self.move_cursor(1, cx),
            (Phase::Projects, "up") => self.move_cursor(-1, cx),
            (Phase::Projects, "space") if !self.starting => match self.cursor {
                Some(ix) if ix < self.folders.len() => {
                    let path = self.folders[ix].path.clone();
                    self.toggle(&path, cx);
                }
                Some(_) => self.choose_folder(window, cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    fn move_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        let ix = next_row(self.cursor, by, self.folders.len() + 1);
        self.cursor = Some(ix);
        // The one that says it's looking is above the last.
        let below = self.looking && ix == self.folders.len();
        self.projects_scroll.scroll_to_item(ix + below as usize);
        cx.notify();
    }

    fn drop_folders(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let paths = paths.paths().to_vec();
        let folders = cx.background_spawn(async move {
            let folders = paths.into_iter().filter(|path| path.is_dir());
            folders.collect::<Vec<PathBuf>>()
        });
        cx.spawn(async move |this, cx| {
            let folders = folders.await;
            this.update(cx, |this, cx| {
                for folder in folders {
                    this.pick(HostPath::from(folder.as_path()));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle(&mut self, path: &HostPath, cx: &mut Context<Self>) {
        match self.picked.iter().position(|picked| picked == path) {
            Some(ix) => _ = self.picked.remove(ix),
            None => self.picked.push(path.clone()),
        }
        self.error = None;
        cx.notify();
    }

    pub(crate) fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browser.is_some() {
            return;
        }
        let this = cx.entity().downgrade();
        let on_chosen = move |path, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.pick(path);
                cx.notify();
            })
            .ok();
        };
        let browser = cx.new(|cx| FolderBrowser::choose(true, on_chosen, window, cx));
        let closed = cx.subscribe(&browser, |this, _, _: &DismissEvent, cx| {
            this.browser = None;
            cx.notify();
        });
        self.browser = Some((browser, closed));
        cx.notify();
    }

    fn pick(&mut self, path: HostPath) {
        if !self.folders.iter().any(|folder| folder.path == path) {
            self.folders.insert(
                0,
                Folder {
                    path: path.clone(),
                    used_at: None,
                    harnesses: Vec::new(),
                },
            );
        }
        if !self.picked.contains(&path) {
            self.picked.push(path);
        }
        self.cursor = None;
        self.error = None;
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        // Before the projects: the first one opens a draft with the default agent.
        use_a_ready_agent(cx);
        let client = Client::local(cx);
        if self.picked.is_empty() {
            let project = client.host_store().read(cx).projects().first();
            let project = project.map(|project| client.project_ref(project.id));
            self.leave(project, cx);
            return;
        }
        self.starting = true;
        self.error = None;
        cx.notify();
        let picked = self.picked.clone();
        cx.spawn(async move |this, cx| {
            let mut first = None;
            let mut added = Vec::new();
            let mut error = None;
            for path in picked {
                let adding = cx.update(|cx| client.create_project(path.clone(), None, cx));
                match adding.await {
                    Ok(project) => {
                        first.get_or_insert(project.id);
                        added.push(path);
                    }
                    Err(failed) => {
                        error.get_or_insert(match failed {
                            ClientError::Command(error) => error.message,
                            other => other.to_string(),
                        });
                    }
                }
            }
            this.update(cx, |this, cx| {
                match error {
                    Some(error) => {
                        this.starting = false;
                        this.picked.retain(|picked| !added.contains(picked));
                        this.folders.retain(|folder| !added.contains(&folder.path));
                        this.error = Some(format!("Couldn't add a project: {error}").into());
                    }
                    None => {
                        this.opening = first;
                        this.open_added(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_added(&mut self, cx: &mut Context<Self>) {
        let client = Client::local(cx);
        let added = |id: &ProjectId| client.host_store().read(cx).project(*id).is_some();
        if let Some(id) = self.opening.take_if(|id| added(id)) {
            self.leave(Some(client.project_ref(id)), cx);
        }
    }

    fn target(&self, cx: &App) -> Target {
        let store = Client::local(cx).host_store();
        let store = store.read(cx);
        let agent = agents(store.harnesses())
            .map(|info| progress(readiness(info)))
            .fold(0., f32::max);
        let has_project = !self.picked.is_empty() || !store.projects().is_empty();
        let project = if has_project { 1. } else { 0. };
        let (lift, halves) = match self.phase {
            Phase::Blank => (0., [0., 0.]),
            Phase::Drawing | Phase::Hello | Phase::Leaving => (0., [1., 1.]),
            Phase::Agents | Phase::Projects => (1., [agent, project]),
        };
        Target {
            lift,
            halves,
            quick: self.phase == Phase::Leaving,
        }
    }

    fn agents_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let store = Client::local(cx).host_store();
        let agents: Vec<HarnessInfo> = agents(store.read(cx).harnesses()).cloned().collect();
        let (title, detail) = headline(&agents);
        let any_ready = agents
            .iter()
            .any(|info| readiness(info) == Readiness::Ready);
        let rows = (agents.into_iter().enumerate())
            .map(|(ix, info)| self.agent_row(ix, info, window, cx))
            .collect();
        let actions = actions(
            Button::new("welcome-skip")
                .label("Skip setup")
                .on_click(cx.listener(|this, _, _, cx| this.leave(None, cx))),
            main_button("welcome-continue", any_ready, cx)
                .label(match any_ready {
                    true => "Continue",
                    false => "Continue without an agent",
                })
                .on_click(cx.listener(|this, _, _, cx| this.go(Phase::Projects, cx))),
        );
        step(window)
            .child(headings(title, detail.into(), Color::Muted, cx))
            .child(bench("welcome-agents", &self.agents_scroll, rows, cx))
            .child(actions)
    }

    fn agent_row(
        &mut self,
        ix: usize,
        info: HarnessInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let readiness = readiness(&info);
        let id = |what: &str| SharedString::from(format!("welcome-{what}-{}", info.id));
        let (summary, summary_color) = summary(&info, readiness);
        let missing = readiness == Readiness::Missing;
        let harness = info.id.clone();
        let control = match readiness {
            Readiness::Ready => Icon::new(IconName::CheckCircle)
                .size(px(18.))
                .color(Color::Success)
                .into_any_element(),
            Readiness::Checking => Spinner::new().color(Color::Muted).into_any_element(),
            Readiness::Missing if install(&info.id).is_none() => div().into_any_element(),
            Readiness::Missing => Button::new(id("install"))
                .label("Install")
                .selected((self.drawer.as_ref()).is_some_and(|it| it.open && it.harness == info.id))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_drawer(&harness, cx)))
                .into_any_element(),
            Readiness::SignedOut => Button::new(id("sign-in"))
                .label("Sign in")
                .on_click(move |_, _, cx| {
                    (Client::local(cx).sign_in(harness.clone(), cx)).detach_and_log_err(cx)
                })
                .into_any_element(),
            Readiness::SigningIn => Button::new(id("cancel"))
                .label("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_click(move |_, _, cx| {
                    (Client::local(cx).cancel_sign_in(harness.clone(), cx)).detach_and_log_err(cx)
                })
                .into_any_element(),
            Readiness::Failed => Button::new(id("check"))
                .label("Check again")
                .on_click(move |_, _, cx| {
                    let harness = Some(harness.clone());
                    (Client::local(cx).refresh_harnesses(harness, cx)).detach_and_log_err(cx)
                })
                .into_any_element(),
        };
        let row = div()
            .min_h(px(64.))
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex_none()
                    .when(missing, |this| this.opacity(0.45))
                    .child(harness_mark(&info.id).size(px(22.))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        Text::new(info.name.clone())
                            .size(TextSize::Large)
                            .weight(FontWeight::MEDIUM),
                    )
                    .child(
                        Text::new(summary)
                            .size(TextSize::Small)
                            .color(summary_color),
                    ),
            )
            .child(div().flex_none().child(control));
        bench_row(ix, cx)
            .px(CARD_PADDING)
            .child(row)
            .children(self.drawer(&info.id, missing, window, cx))
            .map(|this| match info.status.activity {
                Some(HarnessActivity::SigningIn { url, takes_code }) => this.child(SignInPanel {
                    harness: info.id,
                    url,
                    takes_code,
                }),
                _ => this,
            })
            .into_any_element()
    }

    fn toggle_drawer(&mut self, harness: &HarnessId, cx: &mut Context<Self>) {
        self.copied = false;
        match &mut self.drawer {
            Some(drawer) if drawer.harness == *harness => drawer.open = !drawer.open,
            drawer => {
                *drawer = Some(Drawer {
                    harness: harness.clone(),
                    open: true,
                    presence: Presence::with_timing(
                        Duration::from_millis(240),
                        Duration::from_millis(180),
                        ease_out,
                    ),
                    height: Rc::default(),
                });
            }
        }
        cx.notify();
    }

    // The command is laid out whole and measured, and as much of it shows as has opened.
    fn drawer(
        &mut self,
        harness: &HarnessId,
        missing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let drawer = (self.drawer.as_mut()).filter(|drawer| drawer.harness == *harness)?;
        let shown = (drawer.presence).step(drawer.open && missing, window, cx);
        if shown == 0. && !drawer.open {
            return None;
        }
        let height = drawer.height.clone();
        let content = self.install_command(harness, cx)?;
        Some(
            div()
                .relative()
                .w_full()
                .h(height.get() * shown)
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .opacity(shown)
                        .child(content)
                        .child(
                            canvas(
                                move |bounds, window, _| {
                                    if height.replace(bounds.size.height) != bounds.size.height {
                                        window.request_animation_frame();
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        ),
                ),
        )
    }

    fn install_command(&self, harness: &HarnessId, cx: &mut Context<Self>) -> Option<Div> {
        let (command, guide) = install(harness)?;
        let copy = Button::new("welcome-copy-command")
            .label(if self.copied { "Copied" } else { "Copy" })
            .size(ButtonSize::Small)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(command.into()));
                this.copied = true;
                cx.notify();
            }));
        let guide = Button::new("welcome-install-guide")
            .label("Guide")
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Small)
            .on_click(move |_, _, cx| cx.open_url(guide));
        let hint = match cfg!(windows) {
            true => "Run this in PowerShell, then come back here",
            false => "Run this in a terminal, then come back here",
        };
        Some(
            div()
                .pb(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(Text::new(hint).size(TextSize::Small).color(Color::Muted))
                .child(
                    div()
                        .p(px(6.))
                        .pl(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .rounded(px(8.))
                        .bg(cx.theme().colors.raised)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .mr(px(4.))
                                .child(Text::new(command).size(TextSize::Small).monospace(true)),
                        )
                        .child(guide)
                        .child(copy.bg(cx.theme().colors.hover)),
                ),
        )
    }

    fn projects_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut rows: Vec<AnyElement> = (self.folders.iter().enumerate())
            .map(|(ix, folder)| self.folder_row(ix, folder, cx))
            .collect();
        let colors = cx.theme().colors.clone();
        let bare = rows.is_empty();
        let ix = rows.len();
        let on_cursor = self.cursor == Some(ix);
        if self.looking {
            rows.push(
                bench_row(ix, cx)
                    .h(px(48.))
                    .px(CARD_PADDING)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(Spinner::new().color(Color::Muted))
                    .child(
                        Text::new("Looking for folders you've worked in…")
                            .size(TextSize::Small)
                            .color(Color::Muted),
                    )
                    .into_any_element(),
            );
        }
        let bare = bare && !self.looking;
        rows.push(
            bench_row(rows.len(), cx)
                .id("welcome-choose-folder")
                .flex()
                .items_center()
                .map(|row| match bare {
                    true => (row.h(px(112.)).flex_col().justify_center())
                        .gap(px(10.))
                        .rounded_t(px(9.)),
                    false => row.h(px(46.)).px(CARD_PADDING).gap(px(12.)),
                })
                .rounded_b(px(9.))
                .when(on_cursor, |row| row.bg(colors.hover))
                .when(!self.starting, |row| {
                    row.cursor_pointer()
                        .hover(|style| style.bg(colors.hover.opacity(0.5)))
                        .on_click(cx.listener(|this, _, window, cx| this.choose_folder(window, cx)))
                })
                .child(
                    Icon::new(IconName::AddFolder)
                        .size(px(if bare { 22. } else { 18. }))
                        .color(Color::Muted),
                )
                .child(
                    Text::new(match bare {
                        true => "Choose a folder, or drop one here",
                        false => "Choose a folder…",
                    })
                    .color(Color::Muted),
                )
                .into_any_element(),
        );
        let recent = self.folders.iter().any(|folder| folder.used_at.is_some());
        let (detail, color) = match (&self.error, recent) {
            (Some(error), _) => (error.clone(), Color::Danger),
            (None, true) => ("Folders you've used your agents in".into(), Color::Muted),
            (None, false) => ("The folders your code is in".into(), Color::Muted),
        };
        let has_projects = !(Client::local(cx).host_store().read(cx).projects()).is_empty();
        let main = has_projects || !self.picked.is_empty();
        let actions = actions(
            Button::new("welcome-back")
                .label("Back")
                .disabled(self.starting)
                .on_click(cx.listener(|this, _, _, cx| this.go(Phase::Agents, cx))),
            main_button("welcome-start", main, cx)
                .label(start_label(&self.picked, has_projects))
                .loading(self.starting)
                .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
        );
        step(window)
            .child(headings("Pick your projects".into(), detail, color, cx))
            .child(
                bench("welcome-projects", &self.projects_scroll, rows, cx)
                    .group_drag_over::<ExternalPaths>(DROP_GROUP, |style| {
                        style.border_color(colors.text)
                    }),
            )
            .child(actions)
    }

    fn folder_row(&self, ix: usize, folder: &Folder, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let path = folder.path.as_path();
        let name = folder_name(&folder.path);
        let picked = self.picked.contains(&folder.path);
        let used = folder.used_at.map(|at| {
            Text::new(relative_time(at.0, Timestamp::now().0))
                .size(TextSize::XSmall)
                .color(Color::Muted)
        });
        let toggled = folder.path.clone();
        bench_row(ix, cx)
            // By its path: a folder chosen later goes above the others.
            .id(SharedString::from(format!(
                "welcome-folder-{}",
                folder.path
            )))
            .h(px(50.))
            .px(CARD_PADDING)
            .flex()
            .items_center()
            .gap(px(12.))
            .when(ix == 0, |row| row.rounded_t(px(9.)))
            .when(self.cursor == Some(ix), |row| row.bg(colors.hover))
            .when(!self.starting, |row| {
                row.cursor_pointer()
                    .hover(|style| style.bg(colors.hover.opacity(0.5)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cursor = None;
                        this.toggle(&toggled, cx);
                    }))
            })
            .child(tile(&name, picked, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(Text::new(name).weight(FontWeight::MEDIUM).truncate(true))
                    .child(
                        Text::new(display_path(path))
                            .size(TextSize::XSmall)
                            .color(Color::Muted)
                            .truncate(true),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children((folder.harnesses.iter()).map(|harness| {
                        harness_mark(harness)
                            .icon_size(IconSize::XSmall)
                            .text_color(colors.muted)
                    }))
                    .children(used),
            )
            .into_any_element()
    }

    fn footer(&self, cx: &App) -> Div {
        let current = cx.settings().theme.clone();
        let colors = &cx.theme().colors;
        let themes = self.themes.iter().map(|(stem, theme)| {
            let stem = *stem;
            let selected = current == stem;
            let name = theme.name.strip_prefix("Kune ").unwrap_or(&theme.name);
            let half = |color| div().h_full().bg(color);
            div()
                .id(SharedString::from(format!("welcome-theme-{stem}")))
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|style| style.bg(colors.hover))
                .on_click(move |_, _, cx| {
                    cx.update_settings(|settings| settings.theme = stem.to_owned())
                })
                .child(
                    div()
                        .w(px(22.))
                        .h(px(16.))
                        .p(px(1.))
                        .flex()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(match selected {
                            true => colors.text,
                            false => colors.muted.opacity(0.5),
                        })
                        .child(half(theme.colors.border).w(px(6.)).rounded_l(px(2.)))
                        .child(half(theme.colors.bg).flex_1().rounded_r(px(2.))),
                )
                .child(
                    Text::new(name.to_owned())
                        .size(TextSize::Small)
                        .color(match selected {
                            true => Color::Default,
                            false => Color::Muted,
                        }),
                )
        });
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(FOOTER)
            .px(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .child(div().flex().gap(px(2.)).children(themes))
            .child(account_line(cx))
    }
}

fn folder_name(path: &HostPath) -> String {
    path.as_path().file_name().map_or_else(
        || path.to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn next_row(cursor: Option<usize>, by: isize, rows: usize) -> usize {
    match cursor {
        Some(ix) => (ix as isize + by).rem_euclid(rows as isize) as usize,
        None if by < 0 => rows - 1,
        None => 0,
    }
}

fn start_label(picked: &[HostPath], has_projects: bool) -> String {
    match picked {
        [] if has_projects => "Open Kune".into(),
        [] => "Start without a project".into(),
        [path] => format!("Open {}", folder_name(path)),
        paths => format!("Open {} projects", paths.len()),
    }
}

fn headline(agents: &[HarnessInfo]) -> (SharedString, &'static str) {
    let ready: Vec<&HarnessInfo> = (agents.iter())
        .filter(|info| readiness(info) == Readiness::Ready)
        .collect();
    let checking = (agents.iter()).any(|info| readiness(info) == Readiness::Checking);
    match ready[..] {
        [] if checking => (
            "Checking your agents".into(),
            "Kune runs the ones on your computer",
        ),
        [] => (
            "Set up an agent".into(),
            "Kune runs the ones on your computer, and one is enough",
        ),
        [info] => (
            format!("{} is ready", info.name).into(),
            "Add another now, or any time in settings",
        ),
        _ => (
            "Your agents are ready".into(),
            "Run them side by side, on the same project",
        ),
    }
}

// The project's letter, which turns into a check.
fn tile(name: &str, picked: bool, cx: &App) -> impl IntoElement {
    let colors = cx.theme().colors.clone();
    let letter = project_icon::letter(name);
    let spring = SpringAnimation::new(SpringConfig::new(900., 60., 1.)).to(picked);
    div()
        .flex_none()
        .relative()
        .size(px(20.))
        .rounded(px(5.))
        .text_size(px(11.))
        .text_color(colors.muted)
        .font_weight(FontWeight::SEMIBOLD)
        .with_spring("tile", spring, move |tile, phase| {
            let shown = phase.0.clamp(0., 1.);
            let layer = || div().absolute().inset_0();
            tile.bg(phase.interpolate_clamped(colors.border, colors.accent))
                .child(layer().opacity(1. - shown).children(letter))
                .child(
                    layer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(shown)
                        .child(
                            Icon::new(IconName::Check)
                                .size(px(16.))
                                .text_color(colors.accent_fg),
                        ),
                )
        })
}

// A step's column, below the title bar and the mark.
fn step(window: &Window) -> Div {
    let top = mark::raised(window.viewport_size().height) + CLEARANCE;
    div()
        .size_full()
        .pt(px(top) - TITLE_BAR_HEIGHT)
        .pb(FOOTER)
        .flex()
        .flex_col()
        .items_center()
}

fn headings(title: SharedString, detail: SharedString, color: Color, cx: &App) -> Div {
    div()
        .flex_none()
        .max_w(WIDTH)
        .flex()
        .flex_col()
        .items_center()
        .text_center()
        .child(
            div()
                .text_size(px(22.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .mt(px(6.))
                .text_size(px(14.))
                .line_height(px(21.))
                .text_color(color.hsla(cx))
                .child(detail),
        )
}

// The panel a step's rows are in. It scrolls when the window is short.
fn bench(id: &'static str, scroll: &ScrollHandle, rows: Vec<AnyElement>, cx: &App) -> Div {
    let colors = &cx.theme().colors;
    div()
        .relative()
        .mt(px(26.))
        .w(WIDTH)
        .min_h_0()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border)
        .child(
            div()
                .id(id)
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .children(rows),
        )
        .child(Scrollbar::vertical(scroll))
}

fn bench_row(ix: usize, cx: &App) -> Div {
    div().flex_none().w_full().when(ix > 0, |row| {
        row.border_t_1().border_color(cx.theme().colors.border)
    })
}

fn actions(quiet: Button, main: Button) -> Div {
    div()
        .flex_none()
        .mt(px(16.))
        .w(WIDTH)
        .flex()
        .items_center()
        .justify_between()
        // Its label lines up with the panel above.
        .child(
            quiet
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Large)
                .ml(px(-12.)),
        )
        .child(main)
}

// Quieter while it would leave something out.
fn main_button(id: &'static str, main: bool, cx: &App) -> Button {
    let button = Button::new(id).size(ButtonSize::Large).keybinding("enter");
    match main {
        true => button.variant(ButtonVariant::Accent),
        false => button.bg(cx.theme().colors.hover),
    }
}

// Agents that run a CLI, which leaves out the fake one of debug builds.
fn agents(harnesses: &[HarnessInfo]) -> impl Iterator<Item = &HarnessInfo> {
    harnesses
        .iter()
        .filter(|info| info.status.path.is_some() || !info.available)
}

fn readiness(info: &HarnessInfo) -> Readiness {
    if matches!(
        info.status.activity,
        Some(HarnessActivity::SigningIn { .. })
    ) {
        return Readiness::SigningIn;
    }
    if !info.available {
        return Readiness::Missing;
    }
    if !info.status.checked {
        return Readiness::Checking;
    }
    match &info.status.account {
        Some(account) if !account.signed_in => Readiness::SignedOut,
        None if info.status.error.is_some() => Readiness::Failed,
        _ => Readiness::Ready,
    }
}

fn progress(readiness: Readiness) -> f32 {
    match readiness {
        Readiness::Missing => 0.,
        Readiness::Ready => 1.,
        _ => 0.5,
    }
}

fn summary(info: &HarnessInfo, readiness: Readiness) -> (SharedString, Color) {
    if let Some(error) = &info.status.error
        && readiness != Readiness::Ready
    {
        return (error.clone().into(), Color::Danger);
    }
    let text = match readiness {
        Readiness::Missing => "Not installed".into(),
        Readiness::Checking => "Checking who's signed in…".into(),
        Readiness::SignedOut => "Installed, but not signed in".into(),
        Readiness::SigningIn => "Signing in…".into(),
        Readiness::Failed => "Couldn't check it".into(),
        Readiness::Ready => {
            let account = info.status.account.as_ref();
            let known: Vec<&str> = account
                .into_iter()
                .flat_map(|account| [&account.email, &account.plan])
                .flatten()
                .map(String::as_str)
                .collect();
            match known.is_empty() {
                true => "Ready".into(),
                false => known.join(" · ").into(),
            }
        }
    };
    (text, Color::Muted)
}

// The command the agent's own guide gives for this system, and that guide.
fn install(harness: &HarnessId) -> Option<(&'static str, &'static str)> {
    if *harness == HarnessId::CLAUDE_CODE {
        let command = match cfg!(windows) {
            true => "irm https://claude.ai/install.ps1 | iex",
            false => "curl -fsSL https://claude.ai/install.sh | bash",
        };
        Some((command, "https://code.claude.com/docs/en/setup"))
    } else if *harness == HarnessId::CODEX {
        let command = match cfg!(windows) {
            true => {
                "powershell -ExecutionPolicy ByPass -c \"irm https://chatgpt.com/codex/install.ps1 | iex\""
            }
            false => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        };
        Some((command, "https://developers.openai.com/codex/cli"))
    } else {
        None
    }
}

fn check_unready(cx: &App) {
    let client = Client::local(cx);
    let store = client.host_store();
    for info in agents(store.read(cx).harnesses()) {
        if readiness(info) != Readiness::Ready && info.status.activity.is_none() {
            (client.refresh_harnesses(Some(info.id.clone()), cx)).detach_and_log_err(cx);
        }
    }
}

// Someone with only Codex signed in shouldn't get Claude Code for their first thread.
fn use_a_ready_agent(cx: &mut App) {
    let store = Client::local(cx).host_store();
    let ready: Vec<String> = agents(store.read(cx).harnesses())
        .filter(|info| readiness(info) == Readiness::Ready)
        .filter(|info| cx.settings().harness_enabled(info.id.as_str()))
        .map(|info| info.id.to_string())
        .collect();
    if !ready.contains(&cx.settings().default_harness)
        && let Some(first) = ready.into_iter().next()
    {
        cx.update_settings(|settings| settings.default_harness = first);
    }
}

fn account_line(cx: &App) -> Div {
    let account = Account::global(cx).read(cx);
    let row = div().flex().flex_wrap().items_center().gap(px(4.));
    let text = |text: String| Text::new(text).size(TextSize::Small).color(Color::Muted);
    match account.state() {
        AccountState::SignedOut => row.child(text("Use Kune on another device?".into())).child(
            Button::new("welcome-account")
                .label("Sign in")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(|_, _, cx| {
                    Account::global(cx).update(cx, |account, cx| account.sign_in(cx))
                }),
        ),
        AccountState::SigningIn => row.child(text("Continue in your browser".into())).child(
            Button::new("welcome-account-cancel")
                .label("Cancel")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(|_, _, cx| {
                    Account::global(cx).update(cx, |account, cx| account.cancel_sign_in(cx))
                }),
        ),
        AccountState::SignedIn(profile) => {
            row.child(text(format!("Signed in as {}", profile.display_name())))
        }
    }
}

impl Render for Welcome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phase = self.phase;
        let target = self.target(cx);
        let arrived = self.mark.step(target, window, cx);
        if arrived && phase == Phase::Leaving && !self.rested {
            self.rested = true;
            let this = cx.entity().downgrade();
            window.defer(cx, move |_, cx| {
                this.update(cx, |_, cx| cx.emit(WelcomeEvent::Rested)).ok();
            });
        }
        let made_room = self.mark.made_room(window.viewport_size().height);
        let on = |step: Phase| phase == step && made_room;
        let in_steps = on(Phase::Agents) || on(Phase::Projects);
        let hello = (self.shown.hello).step(phase == Phase::Hello, window, cx);
        let agents = (self.shown.agents).step(on(Phase::Agents), window, cx);
        let projects = (self.shown.projects).step(on(Phase::Projects), window, cx);
        let footer = self.shown.footer.step(in_steps, window, cx);

        let turn = |content: Div, shown: f32, from: f32, on: bool| {
            let slide = match on {
                true => px(from * (1. - shown)),
                false => px(0.),
            };
            div()
                .absolute()
                .top_0()
                .left(slide)
                .size_full()
                .opacity(shown)
                .child(inert(content, !on))
        };
        let agents = (agents > 0.).then(|| {
            let content = self.agents_step(window, cx);
            turn(content, agents, -SLIDE, on(Phase::Agents))
        });
        let projects = (projects > 0.).then(|| {
            let content = self.projects_step(window, cx);
            turn(content, projects, SLIDE, on(Phase::Projects))
        });
        let footer = (footer > 0.).then(|| inert(self.footer(cx).opacity(footer), !in_steps));
        let hello = (hello > 0.).then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(window.viewport_size().height / 2. + px(68.))
                .flex()
                .justify_center()
                .opacity(hello)
                .text_size(px(28.))
                .line_height(px(34.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Welcome to Kune")
        });

        div()
            .id("welcome")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::key_down))
            .when(phase < Phase::Agents, |this| {
                this.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.go(Phase::Agents, cx)),
                )
            })
            .occlude()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // The shell's, so the app unfolds over the same color.
            .bg(cx.theme().colors.surface)
            .child(self.mark.draw(cx.theme().colors.text))
            .children(hello)
            .child(TitleBar::new())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .group(DROP_GROUP)
                    .when(phase == Phase::Projects && !self.starting, |this| {
                        this.on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                            this.drop_folders(paths, cx)
                        }))
                    })
                    .children(agents)
                    .children(projects)
                    .children(footer),
            )
            .children(self.browser.as_ref().map(|(browser, _)| {
                let this = cx.entity().downgrade();
                folder_browser_modal(
                    "welcome-folders",
                    browser.clone(),
                    move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.browser = None;
                            cx.notify();
                        })
                        .ok();
                    },
                    cx,
                )
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use protocol::{HarnessAccount, HarnessStatus};

    use super::*;

    fn info(available: bool, status: HarnessStatus) -> HarnessInfo {
        HarnessInfo {
            id: HarnessId::CODEX,
            name: "Codex".into(),
            available,
            version: None,
            models: Vec::new(),
            default_model: None,
            access: Vec::new(),
            status,
            skills: false,
        }
    }

    fn account(signed_in: bool) -> Option<HarnessAccount> {
        Some(HarnessAccount {
            signed_in,
            email: signed_in.then(|| "me@example.com".into()),
            ..HarnessAccount::default()
        })
    }

    #[test]
    fn an_agent_is_ready_once_its_signed_in() {
        let checked = |account, error: Option<&str>| HarnessStatus {
            checked: true,
            account,
            error: error.map(str::to_owned),
            ..HarnessStatus::default()
        };
        let cases = [
            (false, checked(None, None), Readiness::Missing),
            (true, HarnessStatus::default(), Readiness::Checking),
            (true, checked(account(false), None), Readiness::SignedOut),
            (true, checked(None, Some("no answer")), Readiness::Failed),
            (true, checked(None, None), Readiness::Ready),
            (true, checked(account(true), None), Readiness::Ready),
        ];
        for (available, status, expected) in cases {
            assert_eq!(readiness(&info(available, status)), expected);
        }
    }

    // A check that runs again when the window comes back mustn't make a known row flicker.
    #[test]
    fn checking_again_keeps_what_was_known() {
        let status = HarnessStatus {
            checked: true,
            account: account(false),
            activity: Some(HarnessActivity::Checking),
            ..HarnessStatus::default()
        };
        assert_eq!(readiness(&info(true, status)), Readiness::SignedOut);
    }

    #[test]
    fn a_failed_sign_in_says_why() {
        let status = HarnessStatus {
            checked: true,
            account: account(false),
            error: Some("The sign-in timed out.".into()),
            ..HarnessStatus::default()
        };
        let info = info(true, status);
        let (text, color) = summary(&info, readiness(&info));
        assert_eq!(text, "The sign-in timed out.");
        assert_eq!(color, Color::Danger);
    }

    #[test]
    fn the_headline_names_the_one_that_is_ready() {
        let ready = info(
            true,
            HarnessStatus {
                checked: true,
                account: account(true),
                ..HarnessStatus::default()
            },
        );
        let missing = info(false, HarnessStatus::default());
        let checking = info(true, HarnessStatus::default());
        for (agents, expected) in [
            (vec![missing.clone()], "Set up an agent"),
            (
                vec![missing.clone(), checking.clone()],
                "Checking your agents",
            ),
            (vec![checking, ready.clone()], "Codex is ready"),
            (vec![ready.clone(), ready], "Your agents are ready"),
        ] {
            assert_eq!(headline(&agents).0, expected);
        }
    }

    #[test]
    fn the_button_says_what_opens() {
        let paths = ["/code/one", "/code/two"].map(|path| HostPath::from(Path::new(path)));
        assert_eq!(start_label(&[], false), "Start without a project");
        assert_eq!(start_label(&[], true), "Open Kune");
        assert_eq!(start_label(&paths[..1], false), "Open one");
        assert_eq!(start_label(&paths, true), "Open 2 projects");
    }

    #[test]
    fn the_arrow_keys_go_around() {
        assert_eq!(next_row(None, 1, 3), 0);
        assert_eq!(next_row(None, -1, 3), 2);
        assert_eq!(next_row(Some(2), 1, 3), 0);
        assert_eq!(next_row(Some(0), -1, 3), 2);
    }
}
