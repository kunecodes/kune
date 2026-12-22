use std::time::Duration;

use account::{Account, AccountState};
use client::{Client, ClientError, HostStoreEvent, ProjectRef};
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, ClipboardItem, Context, DismissEvent,
    Div, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, TaskExt,
    Window, div, prelude::FluentBuilder, px,
};
use model_picker::harness_mark;
use platform::TitleBar;
use protocol::{HarnessActivity, HarnessId, HarnessInfo, HostPath, ProjectId, Timestamp};
use settings::Settings;
use settings_ui::{FolderBrowser, SignInPanel, display_path, folder_browser_modal};
use theme::{ActiveTheme, Theme};
use ui::{
    Button, ButtonSize, ButtonVariant, Checkbox, Color, Divider, Icon, IconName, IconSize,
    MarkProgress, Scrollbar, Spinner, Text, TextSize, relative_time,
};

const MAX_WIDTH: Pixels = px(960.);
const MARK_SIZE: Pixels = px(128.);
const CARD_PADDING: Pixels = px(16.);

pub(crate) enum WelcomeEvent {
    // With the project to start in, unless it was skipped.
    Done(Option<ProjectRef>),
}

// The first run: gets an agent ready and adds the first projects. Nothing it's told to add is
// added before `start`.
pub(crate) struct Welcome {
    // The ones chosen by hand, then the recent ones.
    folders: Vec<Folder>,
    looking: bool,
    picked: Vec<HostPath>,
    // Whose install command shows.
    installing: Option<HarnessId>,
    copied: bool,
    starting: bool,
    // Added, and opened once the host's store has it.
    opening: Option<ProjectId>,
    error: Option<SharedString>,
    themes: Vec<(&'static str, Theme)>,
    scroll: ScrollHandle,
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
        ];
        Self {
            folders: Vec::new(),
            looking: true,
            picked: Vec::new(),
            installing: None,
            copied: false,
            starting: false,
            opening: None,
            error: None,
            themes: theme::builtin_names()
                .filter_map(|stem| Some((stem, Theme::builtin(stem)?)))
                .collect(),
            scroll: ScrollHandle::new(),
            browser: None,
            _subscriptions,
        }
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
            cx.emit(WelcomeEvent::Done(project));
            return;
        }
        self.starting = true;
        self.error = None;
        cx.notify();
        let picked = self.picked.clone();
        cx.spawn(async move |this, cx| {
            let mut first = None;
            let mut error = None;
            for path in picked {
                let adding = cx.update(|cx| client.create_project(path.clone(), None, cx));
                match adding.await {
                    Ok(project) => {
                        first.get_or_insert(project.id);
                        let added = this.update(cx, |this, _| {
                            this.picked.retain(|picked| *picked != path);
                            this.folders.retain(|folder| folder.path != path);
                        });
                        if added.is_err() {
                            return;
                        }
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
            cx.emit(WelcomeEvent::Done(Some(client.project_ref(id))));
        }
    }

    // The mark's left half stands for the agent, the right one for the project.
    fn intro(&self, cx: &mut Context<Self>) -> Div {
        let store = Client::local(cx).host_store();
        let store = store.read(cx);
        let agent = agents(store.harnesses())
            .map(|info| progress(readiness(info)))
            .fold(0., f32::max);
        let has_project = !self.picked.is_empty() || !store.projects().is_empty();
        let project = if has_project { 1. } else { 0. };
        let hint = match (agent >= 1., has_project) {
            (_, false) => Some("Pick a project to start."),
            (false, true) => Some("No agent yet. You can add one later."),
            (true, true) => None,
        };
        let start = match self.picked.len() {
            0 | 1 => "Start".to_owned(),
            count => format!("Start with {count} projects"),
        };
        div()
            .flex()
            .flex_col()
            .child(MarkProgress::new("welcome-mark", [agent, project]).size(MARK_SIZE))
            .child(
                div()
                    .mt(px(12.))
                    .text_size(px(28.))
                    .line_height(px(34.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Welcome to Kune"),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(14.))
                    .line_height(px(21.))
                    .text_color(cx.theme().colors.muted)
                    .child("All your coding agents, side by side."),
            )
            .child(
                div()
                    .mt(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Button::new("welcome-start")
                            .label(start)
                            .variant(ButtonVariant::Accent)
                            .size(ButtonSize::Large)
                            .disabled(!has_project)
                            .loading(self.starting)
                            .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                    )
                    .child(
                        Button::new("welcome-skip")
                            .label("Skip")
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Large)
                            .disabled(self.starting)
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(WelcomeEvent::Done(None));
                            })),
                    ),
            )
            // Keeps its line, so the column doesn't move as it goes.
            .child(
                div()
                    .mt(px(12.))
                    .min_h(px(32.))
                    .child(match (self.error.clone(), hint) {
                        (Some(error), _) => {
                            Text::new(error).size(TextSize::Small).color(Color::Danger)
                        }
                        (None, hint) => Text::new(hint.unwrap_or_default())
                            .size(TextSize::Small)
                            .color(Color::Muted),
                    }),
            )
    }

    fn agents_section(&self, cx: &mut Context<Self>) -> Div {
        let store = Client::local(cx).host_store();
        let agents: Vec<HarnessInfo> = agents(store.read(cx).harnesses()).cloned().collect();
        let mut rows = Vec::new();
        for info in agents {
            if !rows.is_empty() {
                rows.push(Divider::horizontal().into_any_element());
            }
            rows.push(self.agent_row(info, cx));
        }
        section("Agents", "One is enough", rows, cx)
    }

    fn agent_row(&self, info: HarnessInfo, cx: &mut Context<Self>) -> AnyElement {
        let readiness = readiness(&info);
        let id = |what: &str| SharedString::from(format!("welcome-{what}-{}", info.id));
        let (summary, summary_color) = summary(&info, readiness);
        let installing = readiness == Readiness::Missing
            && self.installing.as_ref() == Some(&info.id)
            && install(&info.id).is_some();
        let harness = info.id.clone();
        let control = match readiness {
            Readiness::Ready => Icon::new(IconName::CheckCircle)
                .color(Color::Success)
                .into_any_element(),
            Readiness::Checking => Spinner::new().color(Color::Muted).into_any_element(),
            Readiness::Missing if install(&info.id).is_none() => div().into_any_element(),
            Readiness::Missing => Button::new(id("install"))
                .label("Install")
                .selected(installing)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let open = this.installing.as_ref() == Some(&harness);
                    this.installing = (!open).then(|| harness.clone());
                    this.copied = false;
                    cx.notify();
                }))
                .into_any_element(),
            Readiness::SignedOut => Button::new(id("sign-in"))
                .label("Sign in")
                .variant(ButtonVariant::Accent)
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
            .min_h(px(60.))
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(harness_mark(&info.id).icon_size(IconSize::Large))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(Text::new(info.name.clone()).weight(FontWeight::MEDIUM))
                    .child(
                        Text::new(summary)
                            .size(TextSize::Small)
                            .color(summary_color),
                    ),
            )
            .child(div().flex_none().child(control));
        div()
            .px(CARD_PADDING)
            .child(row)
            .when(installing, |this| {
                this.children(self.install_panel(&info.id, cx))
            })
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

    fn install_panel(&self, harness: &HarnessId, cx: &mut Context<Self>) -> Option<Div> {
        let (command, guide) = install(harness)?;
        let colors = &cx.theme().colors;
        let panel = div()
            .mb(px(14.))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .rounded(px(8.))
            .bg(colors.bg)
            .border_1()
            .border_color(colors.border)
            .child(
                Text::new(if cfg!(windows) {
                    "Run this in PowerShell, then come back here."
                } else {
                    "Run this in a terminal, then come back here."
                })
                .size(TextSize::Small)
                .color(Color::Muted),
            )
            .child(Text::new(command).size(TextSize::Small).monospace(true));
        Some(
            panel.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        Button::new("welcome-copy-command")
                            .label(if self.copied {
                                "Copied"
                            } else {
                                "Copy command"
                            })
                            .icon(if self.copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            })
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.into()));
                                this.copied = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("welcome-install-guide")
                            .label("Open guide")
                            .icon(IconName::OpenNewTab)
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(move |_, _, cx| cx.open_url(guide)),
                    ),
            ),
        )
    }

    fn projects_section(&self, cx: &mut Context<Self>) -> Div {
        let mut rows = Vec::new();
        for (ix, folder) in self.folders.iter().enumerate() {
            rows.push(self.folder_row(ix, folder, cx));
            rows.push(Divider::horizontal().into_any_element());
        }
        if self.looking {
            rows.push(
                div()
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
            rows.push(Divider::horizontal().into_any_element());
        }
        let hover = cx.theme().colors.hover.opacity(0.5);
        rows.push(
            div()
                .id("welcome-choose-folder")
                .h(px(48.))
                .px(CARD_PADDING)
                .flex()
                .items_center()
                .gap(px(12.))
                .when(self.folders.is_empty() && !self.looking, |row| {
                    row.rounded_t(px(9.))
                })
                .rounded_b(px(9.))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(|this, _, window, cx| this.choose_folder(window, cx)))
                .child(Icon::new(IconName::AddFolder).color(Color::Muted))
                .child(Text::new("Choose a folder…"))
                .into_any_element(),
        );
        let recent = self.folders.iter().any(|folder| folder.used_at.is_some());
        let detail = match recent {
            true => "Where you've used your agents before",
            false => "The folders your code is in",
        };
        section("Projects", detail, rows, cx)
    }

    fn folder_row(&self, ix: usize, folder: &Folder, cx: &mut Context<Self>) -> AnyElement {
        let hover = cx.theme().colors.hover.opacity(0.5);
        let path = folder.path.as_path();
        let name = path.file_name().map_or_else(
            || folder.path.to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let used = folder.used_at.map(|at| {
            Text::new(relative_time(at.0, Timestamp::now().0))
                .size(TextSize::XSmall)
                .color(Color::Muted)
        });
        let picked = folder.path.clone();
        div()
            .id(("welcome-folder", ix))
            .h(px(52.))
            .px(CARD_PADDING)
            .flex()
            .items_center()
            .gap(px(12.))
            .when(ix == 0, |row| row.rounded_t(px(9.)))
            .when(!self.starting, |row| {
                row.cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&picked, cx)))
            })
            // The row takes its clicks.
            .child(
                Checkbox::new(("welcome-folder-check", ix))
                    .checked(self.picked.contains(&folder.path)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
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
                            .color(Color::Muted)
                    }))
                    .children(used),
            )
            .into_any_element()
    }

    fn theme_section(&self, cx: &mut Context<Self>) -> Div {
        let current = cx.settings().theme.clone();
        let colors = cx.theme().colors.clone();
        let cards = self.themes.iter().map(|(stem, theme)| {
            let stem = *stem;
            let selected = current == stem;
            let (border, hover) = match selected {
                true => (colors.text, colors.text),
                false => (colors.border, colors.muted.opacity(0.6)),
            };
            div()
                .id(("welcome-theme", stem_id(stem)))
                .flex_1()
                .p(px(4.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(10.))
                .border_1()
                .border_color(border)
                .hover(move |style| style.border_color(hover))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    cx.update_settings(|settings| settings.theme = stem.to_owned())
                })
                .child(theme_preview(theme))
                .child(
                    div()
                        .px(px(6.))
                        .pb(px(4.))
                        .child(Text::new(theme.name.clone()).size(TextSize::Small)),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(heading("Theme", ""))
            .child(div().flex().gap(px(12.)).children(cards))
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

fn stem_id(stem: &'static str) -> usize {
    (theme::builtin_names())
        .position(|name| name == stem)
        .unwrap_or_default()
}

fn heading(title: &'static str, detail: &'static str) -> Div {
    div()
        .px(px(2.))
        .flex()
        .items_center()
        .justify_between()
        .child(
            Text::new(title)
                .size(TextSize::Small)
                .weight(FontWeight::SEMIBOLD),
        )
        .child(Text::new(detail).size(TextSize::Small).color(Color::Muted))
}

fn section(title: &'static str, detail: &'static str, rows: Vec<AnyElement>, cx: &App) -> Div {
    let colors = &cx.theme().colors;
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(heading(title, detail))
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(px(10.))
                .bg(colors.surface)
                .border_1()
                .border_color(colors.border)
                .children(rows),
        )
}

// The window in small, in the theme's own colors.
fn theme_preview(theme: &Theme) -> Div {
    let colors = &theme.colors;
    let line = |width: f32, color| div().h(px(4.)).w(px(width)).rounded_full().bg(color);
    let faint = colors.muted.opacity(0.4);
    div()
        .h(px(64.))
        .flex()
        .gap(px(4.))
        .p(px(4.))
        .rounded(px(6.))
        .bg(colors.surface)
        .child(
            div()
                .w(px(44.))
                .p(px(5.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(line(28., colors.muted))
                .child(line(34., faint))
                .child(line(22., faint)),
        )
        .child(
            div()
                .flex_1()
                .p(px(7.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(colors.bg)
                .border_1()
                .border_color(colors.border)
                .child(line(64., colors.text))
                .child(line(88., faint))
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(div().h(px(8.)).w(px(18.)).rounded_full().bg(colors.accent)),
                ),
        )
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

// Fades in, one after the other by `order`.
fn reveal(content: Div, id: &'static str, order: u32, cx: &App) -> AnyElement {
    const FADE: f32 = 320.;
    const STEP: f32 = 70.;
    if cx.reduce_motion() {
        return content.into_any_element();
    }
    let wait = STEP * order as f32;
    let total = wait + FADE;
    let animation = Animation::new(Duration::from_millis(total as u64));
    content
        .with_animation(id, animation, move |content, delta| {
            let t = ((delta * total - wait) / FADE).clamp(0., 1.);
            let shown = 1. - (1. - t).powi(3);
            content.relative().top(px(8.) * (1. - shown)).opacity(shown)
        })
        .into_any_element()
}

impl Render for Welcome {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let intro = reveal(self.intro(cx), "welcome-intro", 0, cx);
        let account = reveal(account_line(cx), "welcome-account-line", 4, cx);
        let steps = [
            reveal(self.agents_section(cx), "welcome-agents", 1, cx),
            reveal(self.projects_section(cx), "welcome-projects", 2, cx),
            reveal(self.theme_section(cx), "welcome-themes", 3, cx),
        ];
        div()
            .id("welcome")
            .occlude()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().colors.bg)
            .child(TitleBar::new())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(MAX_WIDTH)
                    .mx_auto()
                    .px(px(32.))
                    .flex()
                    .gap(px(48.))
                    .child(
                        div()
                            .w(px(280.))
                            .flex_none()
                            .h_full()
                            .pb(px(24.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .child(intro),
                            )
                            .child(account),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                div()
                                    .id("welcome-steps")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .child(
                                        div()
                                            .min_h_full()
                                            .px(px(14.))
                                            .py(px(24.))
                                            .flex()
                                            .flex_col()
                                            .justify_center()
                                            .gap(px(28.))
                                            .children(steps),
                                    ),
                            )
                            .child(Scrollbar::vertical(&self.scroll)),
                    ),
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
}
