use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, relative,
};
use settings::{DeviceSettings, Settings, UpdateChannel};
use theme::ActiveTheme;
use ui::{
    Align, Button, ButtonVariant, Color, Icon, IconName, MarkSpinner, Popover, Select,
    SelectOption, Side, Switch, Text, TextSize, relative_time_long,
};
use updater::{Job, Release, Updater, When};

use crate::categories::{CONTROL_WIDTH, Item, setting_row};

const MENU_WIDTH: f32 = 288.;
const THREADS_SHOWN: usize = 4;

pub(crate) fn items() -> Vec<Item> {
    vec![
        Item::new(
            "Kune",
            &[
                "version",
                "update",
                "upgrade",
                "release",
                "new",
                "changelog",
            ],
            version_row,
        )
        .section("Version"),
        Item::new(
            "Channel",
            &["update", "stable", "preview", "beta", "release"],
            channel_row,
        )
        .section("Version"),
        Item::new(
            "Check automatically",
            &["check for updates", "version", "upgrade", "github"],
            check_row,
        )
        .section("Version"),
    ]
}

pub fn threads(count: usize) -> String {
    match count {
        1 => "1 thread".into(),
        count => format!("{count} threads"),
    }
}

// E.g. "31 of 84 MB".
pub fn download_size(received: u64, total: u64) -> SharedString {
    let mb = |bytes: u64| (bytes as f64 / 1e6).round() as u64;
    match total {
        0 => SharedString::default(),
        total => format!("{} of {} MB", mb(received.min(total)), mb(total)).into(),
    }
}

pub fn download_fraction(received: u64, total: u64) -> f32 {
    match total {
        0 => 0.,
        total => (received as f32 / total as f32).min(1.),
    }
}

// The new version's button, and what it asks before it stops threads.
#[derive(IntoElement)]
pub struct UpdateButton {
    id: ElementId,
    // By whether its popover is open.
    trigger: Box<dyn FnOnce(bool) -> AnyElement>,
    side: Side,
}

impl UpdateButton {
    pub fn new<E: IntoElement>(
        id: impl Into<ElementId>,
        trigger: impl FnOnce(bool) -> E + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            trigger: Box::new(move |open| trigger(open).into_any_element()),
            side: Side::Right,
        }
    }

    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }
}

impl RenderOnce for UpdateButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = window.use_keyed_state(self.id.clone(), cx, |_, _| false);
        let updater = Updater::global(cx).read(cx);
        let gone = updater.available().is_none() || updater.job() == Some(Job::Restarting);
        let shown = *open.read(cx) && !gone;
        let changed = open.clone();
        Popover::new(ElementId::NamedChild(
            std::sync::Arc::new(self.id),
            "popover".into(),
        ))
        .side(self.side)
        .align(Align::End)
        .offset(px(6.))
        .open(shown)
        .on_open_change(move |wanted, _, cx| {
            let idle = Updater::global(cx).read(cx).job().is_none();
            if wanted && idle && updater::working(cx).is_empty() {
                return Updater::global(cx)
                    .update(cx, |updater, cx| updater.update(When::ThreadsDone, cx));
            }
            changed.update(cx, |open, cx| {
                *open = wanted;
                cx.notify();
            });
        })
        .trigger((self.trigger)(shown))
        .content(move |_, cx| {
            let open = open.clone();
            menu(
                move |cx| {
                    open.update(cx, |open, cx| {
                        *open = false;
                        cx.notify();
                    })
                },
                cx,
            )
        })
    }
}

fn menu(close: impl Fn(&mut App) + Clone + 'static, cx: &mut App) -> AnyElement {
    let updater = Updater::global(cx).read(cx);
    let Some(version) = updater.available().map(|release| release.version.clone()) else {
        return div().into_any_element();
    };
    let (job, when) = (updater.job(), updater.when());
    let working = updater::working(cx);
    let count = working.len();
    let cancel = {
        let close = close.clone();
        move |variant| {
            Button::new("update-cancel")
                .label("Cancel")
                .variant(variant)
                .on_click(move |_, _, cx| {
                    cancel(cx);
                    close(cx);
                })
        }
    };
    let list = div()
        .flex()
        .flex_col()
        .children((working.iter().take(THREADS_SHOWN)).map(|(id, title)| {
            div()
                .h(px(24.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(MarkSpinner::new(SharedString::from(format!("update-{id}"))))
                .child(
                    div().flex_1().min_w_0().child(
                        Text::new(title.clone())
                            .size(TextSize::Small)
                            .truncate(true),
                    ),
                )
        }))
        .when(count > THREADS_SHOWN, |this| {
            this.child(small(format!("and {} more", count - THREADS_SHOWN)))
        });
    let panel = div()
        .w(px(MENU_WIDTH))
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(10.));
    let end = || div().flex().justify_end().gap(px(8.));

    match job {
        Some(Job::Waiting) => panel
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(title(format!("{version} is ready")))
                    .child(small(match count {
                        0 => "Kune is about to restart",
                        1 => "Kune restarts when this thread is done",
                        _ => "Kune restarts when these threads are done",
                    })),
            )
            .child(list)
            .child(
                end().child(cancel(ButtonVariant::Ghost)).child(
                    Button::new("update-now")
                        .label("Update now")
                        .on_click(move |_, _, cx| {
                            close(cx);
                            start(When::Now, cx);
                        }),
                ),
            )
            .into_any_element(),
        Some(Job::Restarting) => panel.into_any_element(),
        Some(job @ (Job::Downloading { .. } | Job::Verifying)) => {
            let (received, total) = match job {
                Job::Downloading { received, total } => (received, total),
                _ => (1, 1),
            };
            let verifying = job == Job::Verifying;
            panel
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(title(match verifying {
                            true => "Checking the signature".into(),
                            false => format!("Downloading {version}"),
                        }))
                        .when(!verifying, |this| {
                            this.child(small(download_size(received, total)))
                        }),
                )
                .child(progress_bar(download_fraction(received, total), cx))
                .child(small(match (when, count) {
                    (_, 0) => "Restarts when it's done",
                    (When::ThreadsDone, _) => "Restarts when your threads are done",
                    (When::Now, _) => "Your threads work until the download is done",
                }))
                .child(end().child(cancel(ButtonVariant::Default)))
                .into_any_element()
        }
        // They finished with this open.
        None if count == 0 => panel
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(title(format!("Update to {version}")))
                    .child(small("Nothing is working anymore")),
            )
            .child(
                end().child(
                    Button::new("update-start")
                        .label("Update")
                        .variant(ButtonVariant::Accent)
                        .on_click(move |_, _, cx| {
                            close(cx);
                            start(When::ThreadsDone, cx);
                        }),
                ),
            )
            .into_any_element(),
        None => {
            let later = close.clone();
            panel
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(title(format!(
                            "{} {} working",
                            threads(count),
                            if count == 1 { "is" } else { "are" }
                        )))
                        .child(small(match count {
                            1 => "Updating now stops it",
                            _ => "Updating now stops them",
                        })),
                )
                .child(list)
                .child(
                    end()
                        .child(Button::new("update-when-done").label("When done").on_click(
                            move |_, _, cx| {
                                later(cx);
                                start(When::ThreadsDone, cx);
                            },
                        ))
                        .child(
                            Button::new("update-at-once")
                                .label("Update now")
                                .variant(ButtonVariant::Accent)
                                .on_click(move |_, _, cx| {
                                    close(cx);
                                    start(When::Now, cx);
                                }),
                        ),
                )
                .into_any_element()
        }
    }
}

fn start(when: When, cx: &mut App) {
    Updater::global(cx).update(cx, |updater, cx| updater.update(when, cx));
}

fn cancel(cx: &mut App) {
    Updater::global(cx).update(cx, |updater, cx| updater.cancel(cx));
}

fn title(text: impl Into<SharedString>) -> Text {
    Text::new(text).weight(FontWeight::MEDIUM)
}

fn small(text: impl Into<SharedString>) -> Text {
    Text::new(text).size(TextSize::Small).color(Color::Muted)
}

pub(crate) fn progress_bar(fraction: f32, cx: &App) -> impl IntoElement {
    let colors = &cx.theme().colors;
    div()
        .h(px(4.))
        .w_full()
        .rounded_full()
        .bg(colors.muted.opacity(0.25))
        .child(
            div()
                .h_full()
                .w(relative(fraction))
                .rounded_full()
                .bg(colors.text),
        )
}

// The first of a release's notes.
pub fn highlights(release: &Release) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .children(release.highlights().into_iter().map(|line| {
            div()
                .flex()
                .gap(px(8.))
                .child(small("•"))
                .child(div().flex_1().min_w_0().child(small(line)))
        }))
}

fn version_row(cx: &App) -> AnyElement {
    let updater = Updater::global(cx).read(cx);
    let colors = &cx.theme().colors;
    let found = updater.available();
    let version = found.map(|release| release.version.to_string());
    let version = version.unwrap_or_default();
    let count = updater::working(cx).len();
    let check = |label: &'static str| {
        Button::new("settings-update-check")
            .label(label)
            .on_click(|_, _, cx| Updater::global(cx).update(cx, |updater, cx| updater.check(cx)))
    };
    let mut bar = None;
    let mut color = Color::Muted;
    let (line, control): (SharedString, AnyElement) = match updater.job() {
        _ if !updater.is_supported() => (
            "A development build, which doesn't update itself".into(),
            div().into_any_element(),
        ),
        Some(job @ (Job::Downloading { .. } | Job::Verifying)) => {
            let line = match job {
                Job::Downloading { received, total } => {
                    bar = Some(download_fraction(received, total));
                    let size = download_size(received, total);
                    format!("Downloading {version}  {size}")
                }
                _ => {
                    bar = Some(1.);
                    format!("Checking the signature of {version}")
                }
            };
            (line.into(), cancel_button(ButtonVariant::Default))
        }
        Some(Job::Waiting) => (
            format!(
                "{version} is ready, restarts when {} {} done",
                threads(count),
                if count == 1 { "is" } else { "are" }
            )
            .into(),
            div()
                .flex()
                .gap(px(8.))
                .child(cancel_button(ButtonVariant::Ghost))
                .child(
                    Button::new("settings-update-now")
                        .label("Update now")
                        .on_click(|_, _, cx| start(When::Now, cx)),
                )
                .into_any_element(),
        ),
        Some(Job::Restarting) => ("Restarting".into(), div().into_any_element()),
        None if updater.is_checking() => (
            "Looking for a new version".into(),
            check("Checking").loading(true).into_any_element(),
        ),
        None if found.is_some() => (
            format!("{version} is available").into(),
            UpdateButton::new("settings-update", |_| {
                Button::new("settings-update-trigger")
                    .label("Update")
                    .variant(ButtonVariant::Accent)
            })
            .side(Side::Bottom)
            .into_any_element(),
        ),
        None => {
            let line = match (updater.check_error(), updater.checked()) {
                (Some(error), _) => {
                    color = Color::Danger;
                    error.to_string()
                }
                _ if updater.is_ahead() => {
                    "Ahead of Stable, you keep it until Stable catches up".into()
                }
                (None, Some(checked)) => format!("Up to date, checked {}", ago(checked)),
                (None, None) => "Not checked yet".into(),
            };
            (line.into(), check("Check for updates").into_any_element())
        }
    };

    let card = div()
        .py(px(14.))
        .flex()
        .items_center()
        .gap(px(14.))
        .child(
            div()
                .size(px(44.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .bg(colors.raised)
                .border_1()
                .border_color(colors.border)
                .child(Icon::new(IconName::Kune).size(px(24.))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(title(format!("Kune {}", updater.current())))
                .child(Text::new(line).size(TextSize::Small).color(color))
                .children(bar.map(|bar| div().pt(px(5.)).child(progress_bar(bar, cx)))),
        )
        .child(div().flex_none().child(control));

    div()
        .child(card)
        .children(found.map(|release| {
            let page = release.page.clone();
            div()
                .py(px(12.))
                .border_t_1()
                .border_color(colors.border)
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    Text::new(format!("New in {version}"))
                        .size(TextSize::Small)
                        .weight(FontWeight::MEDIUM),
                )
                .child(highlights(release))
                .child(
                    div().flex().child(
                        div()
                            .id("settings-update-notes")
                            .text_size(TextSize::Small.px())
                            .text_color(colors.muted)
                            .cursor_pointer()
                            .hover(|style| style.text_color(colors.text).underline())
                            .child("Release notes")
                            .on_click(move |_, _, cx| cx.open_url(&page)),
                    ),
                )
        }))
        .into_any_element()
}

fn cancel_button(variant: ButtonVariant) -> AnyElement {
    Button::new("settings-update-cancel")
        .label("Cancel")
        .variant(variant)
        .on_click(|_, _, cx| cancel(cx))
        .into_any_element()
}

fn ago(then: SystemTime) -> String {
    let ms = |time: SystemTime| {
        let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    };
    relative_time_long(ms(then), ms(SystemTime::now()))
}

fn channel_row(cx: &App) -> AnyElement {
    let current = cx.device_settings().update_channel;
    let options = vec![
        SelectOption::new(UpdateChannel::Stable, "Stable"),
        SelectOption::new(UpdateChannel::Preview, "Preview"),
    ];
    let set = |channel: UpdateChannel, cx: &mut App| {
        cx.update_device_settings(|settings| settings.update_channel = channel);
    };
    setting_row(
        "Channel",
        match current {
            UpdateChannel::Stable => "Finished versions, tried out in Preview first",
            UpdateChannel::Preview => "New things sooner, with more bugs",
        },
        current != UpdateChannel::default(),
        move |cx| set(UpdateChannel::default(), cx),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-update-channel", options)
                .value(Some(current))
                .full_width(true)
                .on_change(move |channel: &UpdateChannel, _, cx| set(*channel, cx)),
        ),
    )
}

fn check_row(cx: &App) -> AnyElement {
    let on = cx.device_settings().check_for_updates;
    let default = DeviceSettings::default().check_for_updates;
    let set = |on: bool, cx: &mut App| {
        cx.update_device_settings(|settings| settings.check_for_updates = on);
    };
    setting_row(
        "Check automatically",
        "When Kune starts and every hour. Nothing downloads until you press Update",
        on != default,
        move |cx| set(default, cx),
        Switch::new("settings-switch-updates")
            .checked(on)
            .on_change(move |on, _, cx| set(on, cx)),
    )
}
