use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, ease_out_quint, px,
};
use settings_ui::{UpdateButton, download_fraction, download_size, highlights, threads};
use theme::ActiveTheme;
use ui::{
    Align, Color, HoverCard, HoverCardExt, Icon, IconName, IconSize, ProgressRing, Text, TextSize,
};
use updater::{Job, UpdateError, Updater, UpdaterEvent};

const CARD_DELAY: Duration = Duration::from_millis(250);
const POP: Duration = Duration::from_millis(260);
const TOAST: Duration = Duration::from_secs(9);

// In the rail once there's a new version.
pub(crate) fn update_button(cx: &App) -> Option<AnyElement> {
    let updater = Updater::try_global(cx)?;
    let updater = updater.read(cx);
    updater.available()?;
    let colors = &cx.theme().colors;
    let ring = |fraction: f32, icon: IconName| {
        div()
            .size(px(22.))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div().absolute().inset_0().child(
                    ProgressRing::new(fraction)
                        .size(px(22.))
                        .color(Color::Default),
                ),
            )
            .child(Icon::new(icon).size(px(10.)).color(Color::Default))
            .into_any_element()
    };
    let content = match updater.job() {
        None => Icon::new(IconName::Download)
            .icon_size(IconSize::Medium)
            .color(Color::Default)
            .into_any_element(),
        Some(Job::Downloading { received, total }) => {
            ring(download_fraction(received, total), IconName::ArrowDown)
        }
        Some(Job::Verifying | Job::Restarting) => ring(1., IconName::Check),
        Some(Job::Waiting) => ring(1., IconName::Clock),
    };
    let button = div()
        .id("rail-update-trigger")
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|style| style.bg(colors.hover))
        .active(|style| style.bg(colors.border))
        .child(content);
    // The card would cover the popover.
    let button = div().child(UpdateButton::new("rail-update", |open| match open {
        true => button,
        false => button.with_hover_card(
            HoverCard::new(|_, cx| card(cx))
                .align(Align::End)
                .delay(CARD_DELAY),
        ),
    }));
    if cx.reduce_motion() {
        return Some(button.into_any_element());
    }
    let pop = Animation::new(POP).with_easing(ease_out_quint());
    Some(
        button
            .with_animation("rail-update-in", pop, |this, x| {
                this.opacity(x).h(px(28.) * x)
            })
            .into_any_element(),
    )
}

fn card(cx: &App) -> AnyElement {
    let updater = Updater::global(cx).read(cx);
    let Some(release) = updater.available() else {
        return div().into_any_element();
    };
    let version = &release.version;
    let small = |text: String| Text::new(text).size(TextSize::Small).color(Color::Muted);
    let (title, line) = match updater.job() {
        None => (
            format!("Update to {version}"),
            format!("You have {}", updater.current()),
        ),
        Some(Job::Downloading { received, total }) => (
            format!("Downloading {version}"),
            download_size(received, total).to_string(),
        ),
        Some(Job::Verifying) => (
            format!("Downloading {version}"),
            "Checking the signature".into(),
        ),
        Some(Job::Waiting) => {
            let count = updater::working(cx).len();
            let line = format!(
                "Restarts when {} {} done",
                threads(count),
                if count == 1 { "is" } else { "are" }
            );
            (format!("{version} is ready"), line)
        }
        Some(Job::Restarting) => (format!("Updating to {version}"), "Restarting".into()),
    };
    let notes = updater.job().is_none() && !release.highlights().is_empty();
    div()
        .p(px(12.))
        .flex()
        .flex_col()
        .child(Text::new(title).weight(gpui::FontWeight::MEDIUM))
        .child(small(line))
        .children(notes.then(|| div().pt(px(8.)).child(highlights(release))))
        .into_any_element()
}

pub(crate) fn on_event(event: &UpdaterEvent, cx: &mut App) {
    let UpdaterEvent::Failed { version, error } = event else {
        return;
    };
    let updater = Updater::global(cx);
    let updater = updater.read(cx);
    let still = format!("Nothing changed, you're still on {}", updater.current());
    let (message, description) = match error {
        UpdateError::Signature => (
            "The update wasn't installed".to_owned(),
            "Its signature doesn't match, so the download was thrown away".to_owned(),
        ),
        UpdateError::Network(_) | UpdateError::Protocol(_) => {
            ("Couldn't download the update".into(), still)
        }
        error => (format!("Couldn't update to {version}"), format!("{error}")),
    };
    failure_toast(message, description).show(cx);
}

pub(crate) fn failure_toast(message: String, description: String) -> ui::Toast {
    ui::Toast::new(ui::ToastKind::Error, message)
        .description(description)
        .duration(TOAST)
        .action("Try again", |_, cx| {
            Updater::global(cx).update(cx, |updater, cx| updater.update(updater.when(), cx));
        })
}

pub(crate) fn success_toast(version: &updater::Version, stopped: usize) -> ui::Toast {
    let page = Updater::page(version);
    let toast = ui::Toast::new(ui::ToastKind::Success, format!("Updated to {version}"))
        .duration(TOAST)
        .action("What's new", move |_, cx| cx.open_url(&page));
    match stopped {
        0 => toast,
        stopped => toast.description(format!("{} stopped for it", threads(stopped))),
    }
}
