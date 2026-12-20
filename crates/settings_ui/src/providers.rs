use std::{path::Path, rc::Rc};

use client::{Client, ClientError};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, PathPromptOptions, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Subscription, TaskExt, Window, div, prelude::FluentBuilder, px,
};
use model_picker::harness_mark;
use protocol::{HarnessActivity, HarnessId, HarnessInfo};
use settings::{AutoCompact, IdleCompact, Settings};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, Icon, IconName, IconSize, InputSize, Select,
    SelectOption, Spinner, Text, TextInput, TextInputEvent, TextSize, Tooltip, TooltipExt,
};

use crate::categories::{
    CONTROL_WIDTH, Item, ResetDot, display_path, empty_state, row_with_reset, setting_row,
};

pub(crate) fn refresh(harness: Option<HarnessId>, cx: &App) {
    Client::local(cx)
        .refresh_harnesses(harness, cx)
        .detach_and_log_err(cx);
}

pub(crate) fn items(cx: &App) -> Vec<Item> {
    let host = Client::local(cx).host_store().read(cx);
    if host.harnesses().is_empty() {
        return vec![Item::build("No providers", Vec::new(), |cx| {
            empty_state(
                IconName::Plug,
                "No providers",
                "Kune hasn't heard from its host yet",
                cx,
            )
        })];
    }
    (host.harnesses().iter().enumerate())
        .flat_map(|(i, harness)| harness_items(harness, i == 0))
        .collect()
}

// The tab to show: the one picked while the host still has it, else the first.
pub(crate) fn selected(picked: Option<&HarnessId>, cx: &App) -> Option<HarnessId> {
    let host = Client::local(cx).host_store().read(cx);
    let harnesses = host.harnesses();
    (harnesses.iter())
        .find(|harness| Some(&harness.id) == picked)
        .or(harnesses.first())
        .map(|harness| harness.id.clone())
}

pub(crate) fn tab_items(id: &HarnessId, cx: &App) -> Vec<Item> {
    match harness(id, cx) {
        Some(harness) => harness_items(&harness, true),
        None => Vec::new(),
    }
}

pub(crate) fn tab_bar(
    selected: &HarnessId,
    on_select: impl Fn(&HarnessId, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme().colors.clone();
    let on_select = Rc::new(on_select);
    let host = Client::local(cx).host_store().read(cx);
    let tabs = host.harnesses().iter().map(|info| {
        let is_selected = info.id == *selected;
        let color = if is_selected {
            Color::Default
        } else {
            Color::Muted
        };
        let hover = colors.hover;
        let tooltip = match (status(info), &info.version) {
            (Some((label, _)), Some(version)) => format!("{label} · {version}"),
            (Some((label, _)), None) => label.to_owned(),
            (None, _) => "Checking…".to_owned(),
        };
        let marker = if busy(info) || info.status.activity == Some(HarnessActivity::Checking) {
            Some(
                Spinner::new()
                    .size(IconSize::XSmall)
                    .color(Color::Muted)
                    .into_any_element(),
            )
        } else {
            status(info)
                .filter(|(_, color)| *color != Color::Muted)
                .map(|(_, color)| {
                    (div().size(px(6.)).rounded_full().bg(color.hsla(cx))).into_any_element()
                })
        };
        let id = info.id.clone();
        let on_select = on_select.clone();
        div()
            .id(element_id("tab", &info.id))
            .h(px(30.))
            .flex_none()
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .map(|tab| {
                if is_selected {
                    tab.bg(hover)
                } else {
                    tab.hover(move |style| style.bg(hover.opacity(0.6)))
                }
            })
            .child(harness_mark(&info.id))
            .child(
                Text::new(info.name.clone())
                    .weight(FontWeight::MEDIUM)
                    .color(color),
            )
            .children(marker)
            .with_tooltip(Tooltip::new(tooltip))
            .on_click(move |_, window, cx| on_select(&id, window, cx))
    });
    div()
        .flex()
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(2.))
                .p(px(3.))
                .rounded(px(9.))
                .bg(colors.surface)
                .border_1()
                .border_color(colors.border)
                .children(tabs),
        )
        .into_any_element()
}

fn harness_items(harness: &HarnessInfo, first: bool) -> Vec<Item> {
    let id = harness.id.clone();
    let mut header = item_for(
        harness.name.clone(),
        &["provider", "agent", "cli", "status"],
        &id,
        move |id, cx| header_row(id, first, cx),
    );
    header.standalone = true;
    let mut items = vec![header];
    items.push(item_for(
        "Account",
        &[
            "sign in",
            "log in",
            "login",
            "sign out",
            "email",
            "plan",
            "subscription",
        ],
        &id,
        account_row,
    ));
    items.push(item_for(
        "Version",
        &["update", "upgrade", "latest", "release"],
        &id,
        version_row,
    ));
    // Only harnesses that run a CLI: found somewhere, or missing. The `FakeHarness` is neither.
    if harness.status.path.is_some() || !harness.available {
        items.push(item_for(
            binary_label(harness),
            &["path", "location", "executable", "install"],
            &id,
            binary_row,
        ));
    }
    if compact_points(&harness.id).is_some() {
        items.push(item_for(
            "Auto-compact",
            &["compaction", "context", "window", "tokens", "summarize"],
            &id,
            auto_compact_row,
        ));
    }
    // Only Claude Code says how long its cache lasts.
    if harness.id == HarnessId::CLAUDE_CODE {
        items.push(item_for(
            "Compact idle threads",
            &["compaction", "cache", "return", "away", "tokens"],
            &id,
            |_, cx| idle_compact_row(cx),
        ));
    }
    items
}

fn item_for(
    label: impl Into<SharedString>,
    keywords: &[&'static str],
    id: &HarnessId,
    row: impl Fn(&HarnessId, &App) -> AnyElement + 'static,
) -> Item {
    let id = id.clone();
    let keywords = keywords.iter().map(|&word| word.into()).collect();
    Item::build(label, keywords, move |cx| row(&id, cx))
}

fn harness(id: &HarnessId, cx: &App) -> Option<HarnessInfo> {
    Client::local(cx).host_store().read(cx).harness(id).cloned()
}

fn element_id(what: &str, id: &HarnessId) -> SharedString {
    format!("settings-{what}-{id}").into()
}

fn busy(info: &HarnessInfo) -> bool {
    info.status
        .activity
        .as_ref()
        .is_some_and(|activity| *activity != HarnessActivity::Checking)
}

fn header_row(id: &HarnessId, first: bool, cx: &App) -> AnyElement {
    let Some(info) = harness(id, cx) else {
        return div().into_any_element();
    };
    let checking = info.status.activity == Some(HarnessActivity::Checking);
    let refresh_id = id.clone();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .when(!first, |this| this.pt(px(12.)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(harness_mark(&info.id).icon_size(IconSize::Large))
                .child(
                    Text::new(info.name.clone())
                        .size(TextSize::Large)
                        .weight(FontWeight::SEMIBOLD),
                )
                .children(status_pill(&info, cx))
                .child(div().flex_1())
                .child(
                    Button::new(element_id("refresh", id))
                        .icon(IconName::Refresh)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .loading(checking)
                        .disabled(busy(&info))
                        .with_tooltip(Tooltip::new("Check again"))
                        .on_click(move |_, _, cx| refresh(Some(refresh_id.clone()), cx)),
                ),
        )
        .when_some(info.status.error.clone(), |this, error| {
            this.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        div().pt(px(2.)).child(
                            Icon::new(IconName::Danger)
                                .icon_size(IconSize::XSmall)
                                .color(Color::Danger),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Text::new(error).size(TextSize::Small).color(Color::Danger)),
                    ),
            )
        })
        .into_any_element()
}

fn status(info: &HarnessInfo) -> Option<(&'static str, Color)> {
    match info.status.activity {
        Some(HarnessActivity::SigningIn { .. }) => return Some(("Signing in…", Color::Info)),
        Some(HarnessActivity::SigningOut) => return Some(("Signing out…", Color::Info)),
        Some(HarnessActivity::Updating) => return Some(("Updating…", Color::Info)),
        _ => {}
    }
    if !info.available {
        return Some(("Not installed", Color::Muted));
    }
    if !info.status.checked {
        return None;
    }
    if (info.status.account.as_ref()).is_some_and(|account| !account.signed_in) {
        return Some(("Not signed in", Color::Warning));
    }
    if info.status.error.is_some() {
        return Some(("Needs attention", Color::Warning));
    }
    if info.update_available().is_some() {
        return Some(("Update available", Color::Info));
    }
    Some(("Ready", Color::Success))
}

fn status_pill(info: &HarnessInfo, cx: &App) -> Option<AnyElement> {
    let (label, color) = status(info)?;
    let hsla = color.hsla(cx);
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(20.))
            .px(px(8.))
            .rounded_full()
            .bg(hsla.opacity(0.12))
            .child(div().size(px(6.)).rounded_full().bg(hsla))
            .child(Text::new(label).size(TextSize::XSmall).color(color))
            .into_any_element(),
    )
}

fn account_row(id: &HarnessId, cx: &App) -> AnyElement {
    let Some(info) = harness(id, cx) else {
        return div().into_any_element();
    };
    let row = row_with_reset(
        "Account".into(),
        account_description(&info),
        None,
        account_button(&info),
    );
    match info.status.activity {
        Some(HarnessActivity::SigningIn { url, takes_code }) => div()
            .flex()
            .flex_col()
            .child(row)
            .child(SignInPanel {
                harness: info.id,
                url,
                takes_code,
            })
            .into_any_element(),
        _ => row,
    }
}

fn account_description(info: &HarnessInfo) -> (SharedString, Color) {
    if !info.available {
        return (
            format!("Install {} to sign in", info.name).into(),
            Color::Muted,
        );
    }
    match &info.status.account {
        Some(account) if account.signed_in => {
            let parts: Vec<&str> = [&account.email, &account.plan, &account.organization]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect();
            let text = match (parts.is_empty(), &account.method) {
                (false, _) => parts.join(" · "),
                (true, Some(method)) => format!("Signed in with {method}"),
                (true, None) => "Signed in".into(),
            };
            (text.into(), Color::Muted)
        }
        Some(_) => ("Not signed in".into(), Color::Warning),
        None if !info.status.checked => ("Checking…".into(), Color::Muted),
        None => ("Couldn't tell who's signed in".into(), Color::Muted),
    }
}

fn account_button(info: &HarnessInfo) -> AnyElement {
    let id = info.id.clone();
    let signed_in = (info.status.account.as_ref()).is_some_and(|account| account.signed_in);
    match info.status.activity {
        Some(HarnessActivity::SigningIn { .. }) => Button::new(element_id("sign-in-cancel", &id))
            .label("Cancel")
            .variant(ButtonVariant::Ghost)
            .on_click(move |_, _, cx| {
                (Client::local(cx).cancel_sign_in(id.clone(), cx)).detach_and_log_err(cx)
            })
            .into_any_element(),
        _ if signed_in => Button::new(element_id("sign-out", &id))
            .label("Sign out")
            .loading(info.status.activity == Some(HarnessActivity::SigningOut))
            .disabled(busy(info))
            .on_click(move |_, _, cx| {
                (Client::local(cx).sign_out(id.clone(), cx)).detach_and_log_err(cx)
            })
            .into_any_element(),
        _ => Button::new(element_id("sign-in", &id))
            .label("Sign in")
            .variant(ButtonVariant::Accent)
            .disabled(!info.available || busy(info))
            .on_click(move |_, _, cx| {
                (Client::local(cx).sign_in(id.clone(), cx)).detach_and_log_err(cx)
            })
            .into_any_element(),
    }
}

fn version_row(id: &HarnessId, cx: &App) -> AnyElement {
    let Some(info) = harness(id, cx) else {
        return div().into_any_element();
    };
    let updating = info.status.activity == Some(HarnessActivity::Updating);
    let latest = info.update_available().map(str::to_owned);
    let description: SharedString = match (&info.version, &latest) {
        _ if !info.available => "Not installed".into(),
        (_, Some(latest)) if updating => format!("Updating to {latest}…").into(),
        _ if updating => "Updating…".into(),
        (None, _) => "Checking…".into(),
        (Some(version), Some(latest)) => format!("{version} · {latest} is out").into(),
        (Some(version), None) if info.status.latest_version.is_some() => {
            format!("{version} · Up to date").into()
        }
        (Some(version), None) => version.clone().into(),
    };
    let control = match latest.is_some() || updating {
        true => {
            let id = id.clone();
            Button::new(element_id("update", &id))
                .label("Update")
                .loading(updating)
                .disabled(busy(&info))
                .on_click(move |_, _, cx| {
                    (Client::local(cx).update_harness(id.clone(), cx)).detach_and_log_err(cx)
                })
                .into_any_element()
        }
        false => div().into_any_element(),
    };
    row_with_reset("Version".into(), (description, Color::Muted), None, control)
}

fn binary_label(info: &HarnessInfo) -> SharedString {
    format!("{} binary", info.name).into()
}

// A device setting: the host on this device runs it.
fn binary_row(id: &HarnessId, cx: &App) -> AnyElement {
    let Some(info) = harness(id, cx) else {
        return div().into_any_element();
    };
    let custom = cx
        .device_settings()
        .harness_path(id.as_str())
        .map(Path::to_path_buf);
    let description = match (&info.status.path, &custom) {
        (Some(path), _) => (display_path(path.as_path()), Color::Muted),
        (None, Some(custom)) => (
            format!("{} wasn't found", display_path(custom)).into(),
            Color::Warning,
        ),
        (None, None) => ("Not found on PATH".into(), Color::Warning),
    };
    let key = id.as_str().to_owned();
    let reset = ResetDot {
        id: format!("{id}-binary").into(),
        modified: custom.is_some(),
        on_reset: Rc::new(move |cx| {
            cx.update_device_settings(|settings| {
                settings.harness_paths.remove(&key);
            })
        }),
    };
    let id = id.clone();
    row_with_reset(
        binary_label(&info),
        description,
        Some(reset.into_any_element()),
        Button::new(SharedString::from(format!("settings-{id}-binary")))
            .label("Choose…")
            .on_click(move |_, _, cx| choose_binary(id.clone(), cx)),
    )
}

// In thousands of tokens, up to about what the harness's largest models hold.
fn compact_points(id: &HarnessId) -> Option<&'static [u32]> {
    if *id == HarnessId::CLAUDE_CODE {
        Some(&[100, 150, 200, 300, 400, 500, 750])
    } else if *id == HarnessId::CODEX {
        Some(&[100, 150, 200, 300, 400])
    } else {
        None
    }
}

fn auto_compact_row(id: &HarnessId, cx: &App) -> AnyElement {
    let points = compact_points(id).unwrap_or_default();
    let can_turn_off = *id == HarnessId::CLAUDE_CODE;
    let current = (cx.settings().auto_compact.get(id.as_str()).copied())
        .filter(|current| can_turn_off || *current != AutoCompact::Never);

    let mut tokens: Vec<u32> = points.iter().map(|point| point * 1000).collect();
    // One written into settings.json by hand.
    if let Some(AutoCompact::At(custom)) = current
        && let Err(at) = tokens.binary_search(&custom)
    {
        tokens.insert(at, custom);
    }
    let mut options = vec![SelectOption::new(None, "Default")];
    options.extend((tokens.into_iter()).map(|tokens| {
        SelectOption::new(
            Some(AutoCompact::At(tokens)),
            format!("At {} tokens", token_label(tokens)),
        )
    }));
    if can_turn_off {
        options.push(SelectOption::new(Some(AutoCompact::Never), "Never"));
    }

    let description: SharedString = match current {
        None => "Sums up the conversation when the context is almost full".into(),
        Some(AutoCompact::At(tokens)) => format!(
            "Sums up the conversation at {} tokens, or sooner if the model holds less",
            token_label(tokens)
        )
        .into(),
        Some(AutoCompact::Never) => {
            "Once the context is full, a thread is stuck until you send /compact".into()
        }
    };
    let key = id.as_str().to_owned();
    let reset = ResetDot {
        id: format!("{id}-auto-compact").into(),
        modified: current.is_some(),
        on_reset: Rc::new({
            let key = key.clone();
            move |cx| set_auto_compact(&key, None, cx)
        }),
    };
    row_with_reset(
        "Auto-compact".into(),
        (description, Color::Muted),
        Some(reset.into_any_element()),
        div().w(CONTROL_WIDTH).child(
            Select::new(element_id("auto-compact", id), options)
                .value(Some(current))
                .full_width(true)
                .on_change(move |picked: &Option<AutoCompact>, _, cx| {
                    set_auto_compact(&key, *picked, cx)
                }),
        ),
    )
}

fn idle_compact_row(cx: &App) -> AnyElement {
    let options = vec![
        SelectOption::new(IdleCompact::OnReturn, "Ask when you return"),
        SelectOption::new(IdleCompact::BeforeCacheExpires, "Before cache expires"),
        SelectOption::new(IdleCompact::Never, "Never"),
    ];
    let current = cx.settings().idle_compact;
    let description = match current {
        IdleCompact::OnReturn => {
            "Offers it on threads over 200k tokens that Claude no longer has cached"
        }
        IdleCompact::BeforeCacheExpires => {
            "Compacts threads over 200k tokens by itself just before then, which uses tokens \
             while you're away"
        }
        IdleCompact::Never => "Threads keep their whole context however long they sit",
    };
    setting_row(
        "Compact idle threads",
        description,
        current != IdleCompact::default(),
        |cx| cx.update_settings(|settings| settings.idle_compact = IdleCompact::default()),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-idle-compact", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|picked: &IdleCompact, _, cx| {
                    let picked = *picked;
                    cx.update_settings(|settings| settings.idle_compact = picked);
                }),
        ),
    )
}

fn set_auto_compact(harness: &str, auto_compact: Option<AutoCompact>, cx: &mut App) {
    cx.update_settings(|settings| match auto_compact {
        Some(auto_compact) => {
            (settings.auto_compact).insert(harness.to_owned(), auto_compact);
        }
        None => {
            settings.auto_compact.remove(harness);
        }
    });
}

fn token_label(tokens: u32) -> String {
    match tokens % 1000 {
        0 => format!("{}k", tokens / 1000),
        _ => tokens.to_string(),
    }
}

fn choose_binary(id: HarnessId, cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    cx.spawn(async move |cx| {
        let path = match paths.await {
            Ok(Ok(Some(paths))) => paths.into_iter().next(),
            Ok(Err(error)) => {
                tracing::error!("file picker failed: {error:#}");
                None
            }
            _ => None,
        };
        if let Some(path) = path {
            cx.update(|cx| {
                cx.update_device_settings(|settings| {
                    settings.harness_paths.insert(id.as_str().to_owned(), path);
                })
            });
        }
    })
    .detach();
}

#[derive(IntoElement)]
struct SignInPanel {
    harness: HarnessId,
    url: Option<String>,
    takes_code: bool,
}

impl RenderOnce for SignInPanel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let panel = div()
            .mb(px(14.))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .rounded(px(8.))
            .bg(colors.bg)
            .border_1()
            .border_color(colors.border);
        let Some(url) = self.url else {
            return panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Spinner::new().size(IconSize::Small).color(Color::Muted))
                    .child(
                        Text::new("Opening the sign-in page…")
                            .size(TextSize::Small)
                            .color(Color::Muted),
                    ),
            );
        };

        // Kept while the panel shows, so a new sign-in starts with an empty field.
        let form = window.use_keyed_state(element_id("sign-in-form", &self.harness), cx, {
            let harness = self.harness.clone();
            move |window, cx| CodeForm::new(harness, window, cx)
        });
        let (input, error, submitting) = {
            let form = form.read(cx);
            (form.input.clone(), form.error.clone(), form.submitting)
        };
        let message = match self.takes_code {
            true => {
                "Finish signing in in your browser. If it didn't open, open the page and paste \
                 the code it shows here."
            }
            false => "Finish signing in in your browser.",
        };
        let open = Button::new(element_id("sign-in-open", &self.harness))
            .label("Open page")
            .icon(IconName::OpenNewTab)
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Small)
            .on_click(move |_, _, cx| cx.open_url(&url));

        panel
            .child(Text::new(message).size(TextSize::Small).color(Color::Muted))
            .child(div().flex().items_center().gap(px(8.)).child(open).when(
                self.takes_code,
                |row| {
                    row.child(div().flex_1().min_w_0().child(input)).child(
                        Button::new(element_id("sign-in-submit", &self.harness))
                            .label("Submit")
                            .variant(ButtonVariant::Accent)
                            .size(ButtonSize::Small)
                            .loading(submitting)
                            .on_click(move |_, _, cx| form.update(cx, |form, cx| form.submit(cx))),
                    )
                },
            ))
            .when_some(error, |panel, error| {
                panel.child(Text::new(error).size(TextSize::Small).color(Color::Danger))
            })
    }
}

struct CodeForm {
    harness: HarnessId,
    input: Entity<TextInput>,
    error: Option<SharedString>,
    submitting: bool,
    _submitted: Subscription,
}

impl CodeForm {
    fn new(harness: HarnessId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Paste the code")
                .size(InputSize::Small)
        });
        let _submitted = cx.subscribe(&input, |form, _, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Submitted) {
                form.submit(cx);
            }
        });
        Self {
            harness,
            input,
            error: None,
            submitting: false,
            _submitted,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let code = self.input.read(cx).value().trim().to_owned();
        if code.is_empty() || self.submitting {
            return;
        }
        self.submitting = true;
        self.error = None;
        cx.notify();
        let task = Client::local(cx).submit_sign_in_code(self.harness.clone(), code, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |form, cx| {
                form.submitting = false;
                form.error = match result {
                    Ok(()) => None,
                    Err(ClientError::Command(error)) => Some(error.message.into()),
                    Err(error) => Some(error.to_string().into()),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
