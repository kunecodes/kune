use std::{
    cell::Cell, collections::HashSet, f32::consts::FRAC_PI_2, path::Path, rc::Rc, time::Duration,
};

use client::{Client, ClientError};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Subscription, TaskExt, Transformation, Window, canvas, div, ease_out_quint,
    prelude::FluentBuilder, px, radians,
};
use model_picker::harness_mark;
use protocol::{HarnessActivity, HarnessId, HarnessInfo, Timestamp};
use settings::{AutoCompact, IdleCompact, Settings};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, Divider, Icon, IconName, IconSize, InputSize,
    Presence, Select, SelectOption, Spinner, Switch, Text, TextInput, TextInputEvent, TextSize,
    Tooltip, TooltipExt, inert, relative_time_long,
};
use usage::UsageMeters;

use crate::{
    categories::{
        CONTROL_WIDTH, Item, ROW_MIN_HEIGHT, ResetDot, choose_file, display_path, empty_state,
        row_with_reset, setting_row,
    },
    view::{BLOCK_GAP, CARD_PADDING, section_heading},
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
    let mut items: Vec<Item> = (host.harnesses().iter().enumerate())
        .flat_map(|(i, harness)| harness_items(harness, i == 0))
        .collect();
    items.extend(with_limits(cx).map(|harness| {
        let keywords = &[
            "limit",
            "quota",
            "rate",
            "weekly",
            "reset",
            "remaining",
            "forecast",
        ];
        item_for("Usage", keywords, &harness.id, usage_row).section("Usage")
    }));
    items
}

// The Providers page: the agents, then how much of their limits is used.
pub(crate) fn page(
    expanded: &HashSet<HarnessId>,
    on_toggle: impl Fn(&HarnessId, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(BLOCK_GAP)
        .child(agents(expanded, on_toggle, cx))
        .child(usage(cx))
        .into_any_element()
}

fn with_limits(cx: &App) -> impl Iterator<Item = &HarnessInfo> {
    let settings = cx.settings();
    (Client::local(cx).host_store().read(cx).harnesses().iter())
        .filter(|info| info.status.usage.is_some() && settings.harness_enabled(info.id.as_str()))
}

fn usage(cx: &App) -> AnyElement {
    let mut rows = Vec::new();
    for info in with_limits(cx) {
        if !rows.is_empty() {
            rows.push(Divider::horizontal().into_any_element());
        }
        let row = div().px(CARD_PADDING).child(usage_row(&info.id, cx));
        rows.push(row.into_any_element());
    }
    if rows.is_empty() {
        rows.push(
            div()
                .p(CARD_PADDING)
                .child(
                    Text::new("Agents signed in with a plan that has limits show them here")
                        .size(TextSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element(),
        );
    }
    section(section_heading("Usage".into()), rows, cx)
}

fn usage_row(id: &HarnessId, cx: &App) -> AnyElement {
    let Some((info, usage)) =
        harness(id, cx).and_then(|info| info.status.usage.clone().map(|usage| (info, usage)))
    else {
        return div().into_any_element();
    };
    let checked = relative_time_long(usage.checked_at.0, Timestamp::now().0);
    div()
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(MARK_GAP)
                .child(harness_mark(&info.id).icon_size(IconSize::Large))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Text::new(info.name).weight(FontWeight::MEDIUM)),
                )
                .child(
                    Text::new(format!("Checked {checked}"))
                        .size(TextSize::XSmall)
                        .color(Color::Muted),
                ),
        )
        .child(UsageMeters::new(usage))
        .into_any_element()
}

// A card listing every agent, each opening onto its settings.
fn agents(
    expanded: &HashSet<HarnessId>,
    on_toggle: impl Fn(&HarnessId, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let host = Client::local(cx).host_store().read(cx);
    let harnesses = host.harnesses();
    let checking =
        (harnesses.iter()).any(|info| info.status.activity == Some(HarnessActivity::Checking));
    let heading = div()
        .h(px(24.))
        .px(px(2.))
        .flex()
        .items_center()
        .justify_between()
        .child(
            Text::new("Agents")
                .size(TextSize::Small)
                .weight(FontWeight::SEMIBOLD)
                .color(Color::Muted),
        )
        .child(
            Button::new("settings-refresh-agents")
                .label("Refresh status")
                .icon(IconName::Refresh)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .loading(checking)
                .disabled(checking || harnesses.iter().any(busy))
                .on_click(|_, _, cx| refresh(None, cx)),
        );

    let on_toggle = Rc::new(on_toggle);
    let last = harnesses.len().saturating_sub(1);
    let mut rows = Vec::new();
    for (i, info) in harnesses.iter().enumerate() {
        if i > 0 {
            rows.push(Divider::horizontal().into_any_element());
        }
        rows.push(
            Agent {
                info: info.clone(),
                open: expanded.contains(&info.id),
                first: i == 0,
                last: i == last,
                on_toggle: on_toggle.clone(),
            }
            .into_any_element(),
        );
    }
    if rows.is_empty() {
        rows.push(
            div()
                .px(CARD_PADDING)
                .child(empty_state(
                    IconName::Plug,
                    "No providers",
                    "Kune hasn't heard from its host yet",
                    cx,
                ))
                .into_any_element(),
        );
    }
    section(heading, rows, cx)
}

fn section(heading: impl IntoElement, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(heading)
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
        .into_any_element()
}

type OnToggle = Rc<dyn Fn(&HarnessId, &mut Window, &mut App)>;

pub(crate) const CARD_RADIUS: Pixels = px(9.);
pub(crate) const MARK_SIZE: Pixels = px(20.);
pub(crate) const MARK_GAP: Pixels = px(12.);
// As long as a thread's folds take.
const FOLD: Duration = Duration::from_millis(180);

// An agent's row and the settings it opens onto.
#[derive(IntoElement)]
struct Agent {
    info: HarnessInfo,
    open: bool,
    first: bool,
    last: bool,
    on_toggle: OnToggle,
}

struct AgentFold {
    presence: Presence,
    // The settings' whole height, from the last frame that drew them.
    height: Rc<Cell<Pixels>>,
}

impl RenderOnce for Agent {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = self.open;
        let fold = window.use_keyed_state(element_id("agent-fold", &self.info.id), cx, |_, _| {
            let mut presence = Presence::with_timing(FOLD, FOLD, |t| ease_out_quint()(t));
            // One that's already open when the page shows doesn't open again.
            presence.snap(open);
            AgentFold {
                presence,
                height: Rc::default(),
            }
        });
        let (shown, height) = fold.update(cx, |fold, cx| {
            (fold.presence.step(open, window, cx), fold.height.clone())
        });
        let settings = (open || shown > 0.)
            .then(|| agent_settings(&self.info, open, shown, height, self.last, cx));
        div()
            .flex()
            .flex_col()
            .child(agent_row(
                &self.info,
                shown,
                self.first,
                self.last,
                self.on_toggle,
                cx,
            ))
            .children(settings)
    }
}

fn agent_row(
    info: &HarnessInfo,
    shown: f32,
    first: bool,
    last: bool,
    on_toggle: OnToggle,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme().colors.clone();
    let hover = colors.hover;
    let enabled = cx.settings().harness_enabled(info.id.as_str());
    let summary = match enabled {
        true => summary(info),
        false if info.available => "Disabled · Available".into(),
        false => "Disabled".into(),
    };
    let checking = info.status.activity == Some(HarnessActivity::Checking);
    let spinner = busy(info).then(|| Spinner::new().size(IconSize::XSmall).color(Color::Muted));
    let update = (enabled && info.update_available().is_some()).then(|| {
        let id = info.id.clone();
        keep_click(element_id("agent-update-wrap", &info.id)).child(
            Button::new(element_id("agent-update", &info.id))
                .label("Update")
                .icon(IconName::Download)
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Small)
                .disabled(busy(info))
                .on_click(move |_, _, cx| {
                    (Client::local(cx).update_harness(id.clone(), cx)).detach_and_log_err(cx)
                }),
        )
    });
    let switch = {
        let key = info.id.as_str().to_owned();
        keep_click(element_id("agent-switch-wrap", &info.id)).child(
            Switch::new(element_id("agent-switch", &info.id))
                .checked(enabled)
                .on_change(move |on, _, cx| {
                    cx.update_settings(|settings| settings.set_harness_enabled(&key, on))
                }),
        )
    };
    let id = info.id.clone();
    div()
        .id(element_id("agent", &info.id))
        .min_h(ROW_MIN_HEIGHT)
        .px(CARD_PADDING)
        .py(px(10.))
        .flex()
        .items_center()
        .gap(MARK_GAP)
        .when(!checking, |row| {
            row.cursor_pointer()
                .hover(move |style| style.bg(hover.opacity(0.5)))
                .on_click(move |_, window, cx| on_toggle(&id, window, cx))
        })
        .when(first, |row| row.rounded_t(CARD_RADIUS))
        .when(last && shown == 0., |row| row.rounded_b(CARD_RADIUS))
        .child(
            div()
                .size(MARK_SIZE)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .when(!enabled, |this| this.opacity(0.5))
                .child(harness_mark(&info.id).icon_size(IconSize::Large)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    Text::new(info.name.clone())
                        .weight(FontWeight::MEDIUM)
                        .color(if enabled {
                            Color::Default
                        } else {
                            Color::Muted
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .children(spinner)
                        .child(
                            div().flex_1().min_w_0().child(
                                Text::new(summary)
                                    .size(TextSize::Small)
                                    .color(Color::Muted)
                                    .truncate(true),
                            ),
                        ),
                ),
        )
        .children(update)
        .child(switch)
        .child(
            div().when(checking, |this| this.opacity(0.4)).child(
                Icon::new(IconName::ChevronRight)
                    .icon_size(IconSize::Small)
                    .color(Color::Muted)
                    .transform(Transformation::rotate(radians(FRAC_PI_2 * shown))),
            ),
        )
        .into_any_element()
}

// Holds a control inside a clickable row; `ui`'s controls let the click reach the row.
fn keep_click(id: SharedString) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .on_click(|_, _, cx| cx.stop_propagation())
}

// The status, then the version: "Connected · Current 2.1.3", "Update available · 2.1.3 → 2.2.0".
fn summary(info: &HarnessInfo) -> SharedString {
    let Some((label, _)) = status(info) else {
        return "Checking…".into();
    };
    let version = match (&info.version, info.update_available()) {
        _ if !info.available => None,
        (Some(version), Some(latest)) => Some(format!("{version} → {latest}")),
        (Some(version), None) if info.status.latest_version.is_some() => {
            Some(format!("Current {version}"))
        }
        (Some(version), None) => Some(version.clone()),
        (None, _) => None,
    };
    let text = match version {
        Some(version) => format!("{label} · {version}"),
        None => label.to_owned(),
    };
    text.into()
}

// Cut to `shown` of their height, and laid out whole underneath to measure it.
fn agent_settings(
    info: &HarnessInfo,
    open: bool,
    shown: f32,
    height: Rc<Cell<Pixels>>,
    last: bool,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme().colors.clone();
    let mut children = Vec::new();
    // Its one row says it.
    let error = (info.status.error.clone()).filter(|_| !info.id.is_claude_endpoint());
    if let Some(error) = error {
        children.push(
            div()
                .pt(px(12.))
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
                )
                .into_any_element(),
        );
    }
    for (i, item) in settings_items(info).iter().enumerate() {
        if i > 0 {
            children.push(Divider::horizontal().into_any_element());
        }
        children.push((item.row)(cx));
    }
    let border = px(1.);
    let cut = (shown < 1.).then(|| (height.get() + border) * shown);
    let measure = canvas(
        move |bounds, _, _| height.set(bounds.size.height),
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();
    let content = div()
        .flex()
        .flex_col()
        .pl(CARD_PADDING + MARK_SIZE + MARK_GAP)
        .pr(CARD_PADDING)
        .children(children);
    div()
        .relative()
        .w_full()
        .bg(colors.bg.opacity(0.5))
        .border_t(border)
        .border_color(colors.border)
        .when(last, |this| this.rounded_b(CARD_RADIUS))
        .when_some(cut, |this, cut| this.h(cut).overflow_hidden())
        .child(
            div()
                .relative()
                .w_full()
                .when(cut.is_some(), |this| {
                    this.absolute().top_0().left_0().opacity(shown)
                })
                .child(inert(content, !open))
                .child(measure),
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
    items.extend(settings_items(harness));
    items
}

fn settings_items(harness: &HarnessInfo) -> Vec<Item> {
    let id = harness.id.clone();
    let mut items = Vec::new();
    if id.is_claude_endpoint() {
        let keywords = &["local", "server", "connection", "running"];
        items.push(item_for("Models", keywords, &id, models_row));
        return items;
    }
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
    if info.id.is_claude_endpoint() && !info.available {
        return (info.status.checked).then_some(("Not connected", Color::Muted));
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
    Some(("Connected", Color::Success))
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

fn models_row(id: &HarnessId, cx: &App) -> AnyElement {
    let Some(info) = harness(id, cx) else {
        return div().into_any_element();
    };
    let description = match (&info.status.error, info.models.len()) {
        (Some(error), _) => (
            error.trim_end_matches('.').to_owned().into(),
            Color::Warning,
        ),
        (None, 0) => ("Checking…".into(), Color::Muted),
        (None, 1) => ("1 model, used through Claude Code".into(), Color::Muted),
        (None, count) => (
            format!("{count} models, used through Claude Code").into(),
            Color::Muted,
        ),
    };
    let checking = info.status.activity == Some(HarnessActivity::Checking);
    let refresh_id = id.clone();
    let button = Button::new(element_id("check-models", id))
        .label("Check again")
        .loading(checking)
        .disabled(checking)
        .on_click(move |_, _, cx| refresh(Some(refresh_id.clone()), cx));
    row_with_reset("Models".into(), description, None, button)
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
    choose_file(cx, move |path, cx| {
        cx.update_device_settings(|settings| {
            settings.harness_paths.insert(id.as_str().to_owned(), path);
        })
    });
}

// How far a sign-in into an agent is: its page, and the field for the code that page shows.
#[derive(IntoElement)]
pub struct SignInPanel {
    pub harness: HarnessId,
    pub url: Option<String>,
    pub takes_code: bool,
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
