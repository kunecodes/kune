use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use client::Client;
use gpui::{
    AnyElement, App, ClickEvent, FontWeight, Global, InteractiveElement, IntoElement,
    ParentElement, SharedString, Styled, TaskExt, Window, div, prelude::FluentBuilder, px,
};
use model_picker::harness_mark;
use protocol::{DeviceId, HarnessActivity, HarnessId, HarnessInfo};
use settings::Settings;
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, Color, IconName, IconPosition, Text, TextSize};

// A check runs every CLI and asks for its latest release, too much for each new draft.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Default)]
struct Checked(HashMap<DeviceId, Instant>);

impl Global for Checked {}

pub(crate) fn check(client: &Client, cx: &mut App) {
    if !client.is_connected() {
        return;
    }
    let host = client.host_id();
    let checked = &mut cx.default_global::<Checked>().0;
    if (checked.get(&host)).is_some_and(|at| at.elapsed() < CHECK_EVERY) {
        return;
    }
    checked.insert(host, Instant::now());
    let check = client.refresh_harnesses(None, cx);
    cx.spawn(async move |cx| {
        if let Err(error) = check.await {
            tracing::debug!(%error, "couldn't check the providers for updates");
            cx.update(|cx| cx.default_global::<Checked>().0.remove(&host));
        }
    })
    .detach();
}

// A line saying there are updates, which opens the list above itself so it stays under the
// pointer.
pub(crate) fn updates(
    client: &Client,
    open: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    let store = client.host_store();
    let settings = cx.settings();
    let outdated: Vec<(&HarnessInfo, &str)> = (store.read(cx).harnesses().iter())
        .filter(|info| settings.harness_enabled(info.id.as_str()))
        .filter_map(|info| Some((info, info.update_available()?)))
        .collect();
    let updating: Vec<&str> = (outdated.iter())
        .filter(|(info, _)| info.status.activity == Some(HarnessActivity::Updating))
        .map(|(info, _)| info.name.as_str())
        .collect();
    let label = match (updating.as_slice(), outdated.as_slice()) {
        (_, []) => return None,
        ([], [(info, _)]) => format!("{} update available", info.name),
        ([], all) => format!("{} updates available", all.len()),
        ([name], _) => format!("Updating {name}…"),
        (names, _) => format!("Updating {} providers…", names.len()),
    };
    let toggle = Button::new("updates")
        .label(label)
        .icon(match open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        })
        .icon_position(IconPosition::End)
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::Small)
        .on_click(on_toggle);
    Some(
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .when(open, |this| this.child(list(client, &outdated, cx)))
            .child(
                div()
                    .flex_none()
                    .debug_selector(|| "updates".into())
                    .child(toggle),
            )
            .into_any_element(),
    )
}

fn list(client: &Client, outdated: &[(&HarnessInfo, &str)], cx: &App) -> impl IntoElement {
    let idle: Vec<HarnessId> = (outdated.iter())
        .filter(|(info, _)| info.status.activity.is_none())
        .map(|(info, _)| info.id.clone())
        .collect();
    let update_all = (outdated.len() > 1).then(|| {
        let client = client.clone();
        let button = Button::new("update-all")
            .label("Update all")
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::XSmall)
            .disabled(idle.is_empty())
            .on_click(move |_, _, cx| {
                for id in &idle {
                    update(&client, id, cx);
                }
            });
        div().flex().justify_end().child(button)
    });
    let rows = (outdated.iter()).map(|(info, latest)| row(client, info, latest));
    div()
        .w_full()
        .max_w(px(320.))
        .pl(px(10.))
        .pr(px(6.))
        .py(px(6.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .rounded(px(10.))
        .border_1()
        .border_color(cx.theme().colors.border)
        .children(rows)
        .children(update_all)
}

fn row(client: &Client, info: &HarnessInfo, latest: &str) -> impl IntoElement {
    let updating = info.status.activity == Some(HarnessActivity::Updating);
    let versions = match &info.version {
        _ if updating => format!("Updating to {latest}…"),
        Some(version) => format!("{version} → {latest}"),
        None => latest.to_owned(),
    };
    let selector = format!("update-{}", info.id);
    let button = Button::new(SharedString::from(selector.clone()))
        .label("Update")
        .size(ButtonSize::XSmall)
        .loading(updating)
        // Checking too: right after an update the version is still the old one.
        .disabled(info.status.activity.is_some())
        .on_click({
            let (client, id) = (client.clone(), info.id.clone());
            move |_, _, cx| update(&client, &id, cx)
        });
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(harness_mark(&info.id))
                .child(
                    div().flex_none().child(
                        Text::new(info.name.clone())
                            .size(TextSize::Small)
                            .weight(FontWeight::MEDIUM),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Text::new(versions)
                            .size(TextSize::Small)
                            .color(Color::Muted)
                            .truncate(true),
                    ),
                )
                .child(
                    div()
                        .flex_none()
                        .debug_selector(move || selector)
                        .child(button),
                ),
        )
        .when_some(info.status.error.clone(), |this, error| {
            this.child(Text::new(error).size(TextSize::Small).color(Color::Danger))
        })
}

// What goes wrong updating comes back as the status's `error`.
fn update(client: &Client, id: &HarnessId, cx: &App) {
    (client.update_harness(id.clone(), cx)).detach_and_log_err(cx);
}
