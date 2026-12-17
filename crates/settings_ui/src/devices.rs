use std::rc::Rc;

use ::devices::{Devices, Pairing, platform_name};
use gpui::{
    AnyElement, App, AppContext, Context, ElementId, Entity, Focusable, IntoElement, ParentElement,
    RenderOnce, SharedString, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use protocol::{
    DeviceId, Timestamp,
    relay::{DenyReason, DirectoryDevice},
};
use remote::{DialError, LinkStatus, TrustedController};
use theme::ActiveTheme;
use ui::{
    Align, Button, ButtonSize, ButtonVariant, Color, DropdownMenu, IconName, InputSize, Menu,
    MenuItem, Switch, Text, TextInput, TextInputEvent, TextSize, relative_time_long,
};

use crate::categories::{Item, row_with_reset};

const THIS_DEVICE: &str = "This device";
const YOUR_DEVICES: &str = "Your devices";
const CONTROLLERS: &str = "Can control this device";

pub(crate) fn items(cx: &App) -> Vec<Item> {
    let Some(devices) = Devices::try_global(cx) else {
        return vec![item("Devices", None, &[], |_| {
            row_with_reset(
                "Devices aren't available".into(),
                (
                    "Kune couldn't read which devices this one trusts; the log says why".into(),
                    Color::Warning,
                ),
                None,
                div(),
            )
        })];
    };
    let devices = devices.read(cx);
    let mut items = vec![
        item("Name", Some(THIS_DEVICE), &["rename", "computer"], |_| {
            NameRow.into_any_element()
        }),
        item(
            "Allow other devices to connect",
            Some(THIS_DEVICE),
            &["remote", "access", "control", "incoming", "pair"],
            accept_row,
        ),
        item(
            "Status",
            Some(THIS_DEVICE),
            &["relay", "connected", "online", "offline", "sign in"],
            status_row,
        ),
    ];

    let others: Vec<_> = devices
        .others()
        .map(|device| (device.id, device.name.clone()))
        .collect();
    if devices.link_state().is_some() && others.is_empty() {
        items.push(item("No other devices", Some(YOUR_DEVICES), &[], |_| {
            row_with_reset(
                "No other devices".into(),
                (
                    "Sign in to Kune on another computer to see it here".into(),
                    Color::Muted,
                ),
                None,
                div(),
            )
        }));
    }
    items.extend(others.into_iter().map(|(id, name)| Item {
        label: name.into(),
        keywords: keywords(&["device", "connect", "pair", "remote", "computer"]),
        section: Some(YOUR_DEVICES.into()),
        row: Rc::new(move |_| DeviceRow { id }.into_any_element()),
    }));
    // Paired, but gone from the account: only Disconnect is left to do. Only once the relay
    // said who's in the account.
    if devices.status() == Some(LinkStatus::Ready) {
        let gone = (devices.trust().hosts.iter())
            .filter(|host| {
                devices
                    .link_state()
                    .is_some_and(|state| state.device(host.device_id).is_none())
            })
            .map(|host| (host.device_id, host.name.clone()));
        items.extend(gone.collect::<Vec<_>>().into_iter().map(|(id, name)| Item {
            label: name.into(),
            keywords: keywords(&["device", "removed", "disconnect", "remote"]),
            section: Some(YOUR_DEVICES.into()),
            row: Rc::new(move |cx| removed_host_row(id, cx)),
        }));
    }

    let controllers = &devices.trust().controllers;
    if controllers.is_empty() {
        items.push(item("No devices yet", Some(CONTROLLERS), &[], |_| {
            row_with_reset(
                "No devices yet".into(),
                (
                    "Devices you approve can control this one and show up here".into(),
                    Color::Muted,
                ),
                None,
                div(),
            )
        }));
    }
    items.extend(controllers.iter().map(|controller| {
        let id = controller.device_id;
        Item {
            label: controller.name.clone().into(),
            keywords: keywords(&["revoke", "trusted", "remote", "control", "access"]),
            section: Some(CONTROLLERS.into()),
            row: Rc::new(move |cx| controller_row(id, cx)),
        }
    }));
    items
}

fn item(
    label: &'static str,
    section: Option<&'static str>,
    words: &[&'static str],
    row: fn(&App) -> AnyElement,
) -> Item {
    Item {
        label: label.into(),
        keywords: keywords(words)
            .into_iter()
            .chain(["devices".into()])
            .collect(),
        section: section.map(SharedString::from),
        row: Rc::new(row),
    }
}

fn keywords(words: &[&'static str]) -> Vec<SharedString> {
    words.iter().map(|&word| word.into()).collect()
}

fn element_id(what: &str, device: DeviceId) -> ElementId {
    ElementId::Name(format!("settings-device-{what}-{device}").into())
}

fn ago(at: Timestamp) -> String {
    relative_time_long(at.0, Timestamp::now().0)
}

fn accept_row(cx: &App) -> AnyElement {
    let Some(devices) = Devices::try_global(cx) else {
        return div().into_any_element();
    };
    let on = devices.read(cx).trust().accept_incoming;
    row_with_reset(
        "Allow other devices to connect".into(),
        (
            "Your account's devices can ask to control this one. You approve each the first time"
                .into(),
            Color::Muted,
        ),
        None,
        Switch::new("settings-accept-incoming")
            .checked(on)
            .on_change(move |on, _, cx| {
                devices.update(cx, |devices, cx| devices.set_accept_incoming(on, cx))
            }),
    )
}

fn status_row(cx: &App) -> AnyElement {
    let status = Devices::try_global(cx).and_then(|devices| devices.read(cx).status());
    let (text, color) = match status {
        None => ("Sign in to use your other devices", Color::Muted),
        Some(LinkStatus::Ready) => ("Connected to Kune", Color::Success),
        Some(LinkStatus::Connecting { attempt: 0 }) => ("Connecting…", Color::Muted),
        Some(LinkStatus::Connecting { .. }) => ("Can't reach Kune · Retrying…", Color::Warning),
        Some(LinkStatus::SignedOut) => ("Your session ended · Sign in again", Color::Warning),
        Some(LinkStatus::Removed) => (
            "This device was removed from your account · Sign in again",
            Color::Danger,
        ),
        Some(LinkStatus::Incompatible) => ("Update Kune to use your devices", Color::Warning),
    };
    row_with_reset("Status".into(), (text.into(), color), None, div())
}

#[derive(IntoElement)]
struct NameRow;

impl RenderOnce for NameRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(devices) = Devices::try_global(cx) else {
            return div().into_any_element();
        };
        let (id, name, signed_in) = {
            let devices = devices.read(cx);
            (
                devices.id(),
                devices.name().to_owned(),
                devices.link_state().is_some(),
            )
        };
        let description = format!(
            "{} · How your other devices see this one",
            platform_name(std::env::consts::OS)
        );
        if !signed_in {
            return row_with_reset("Name".into(), (description.into(), Color::Muted), None, {
                Text::new(name.clone()).color(Color::Muted)
            });
        }
        // Keyed by the name, so a rename from elsewhere shows.
        let form = window.use_keyed_state(
            SharedString::from(format!("settings-device-name-{name}")),
            cx,
            move |window, cx| NameForm::new(id, &name, window, cx),
        );
        let input = form.read(cx).input.clone();
        row_with_reset(
            "Name".into(),
            (description.into(), Color::Muted),
            None,
            div().w(px(180.)).child(input),
        )
    }
}

// Enter saves; the server tells every device.
struct NameForm {
    input: Entity<TextInput>,
    _submitted: Subscription,
}

impl NameForm {
    fn new(device: DeviceId, name: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .text(name.to_owned())
                .size(InputSize::Medium)
        });
        let saved = name.to_owned();
        let _submitted = cx.subscribe(&input, move |form, _, event: &TextInputEvent, cx| {
            if !matches!(event, TextInputEvent::Submitted) {
                return;
            }
            let name = form.input.read(cx).value().trim().to_owned();
            if name.is_empty() || name == saved {
                return;
            }
            if let Some(devices) = Devices::try_global(cx) {
                devices.update(cx, |devices, cx| devices.rename(device, name, cx));
            }
        });
        Self { input, _submitted }
    }
}

// What's being done to one of the other devices' rows, if anything.
#[derive(Default)]
struct RowEdit {
    renaming: Option<(DeviceId, Entity<TextInput>, Subscription)>,
    removing: Option<DeviceId>,
}

impl RowEdit {
    fn rename(
        &mut self,
        device: DeviceId,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .text(name.to_owned())
                .size(InputSize::Small)
        });
        let subscription =
            cx.subscribe(
                &input,
                move |edit, _, event: &TextInputEvent, cx| match event {
                    TextInputEvent::Submitted => edit.save(cx),
                    TextInputEvent::Cancelled => edit.cancel(cx),
                    _ => {}
                },
            );
        let focus = input.read(cx).focus_handle(cx);
        window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        self.removing = None;
        self.renaming = Some((device, input, subscription));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((device, input, _)) = self.renaming.take() else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        if !name.is_empty()
            && let Some(devices) = Devices::try_global(cx)
        {
            devices.update(cx, |devices, cx| devices.rename(device, name, cx));
        }
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.renaming = None;
        self.removing = None;
        cx.notify();
    }
}

#[derive(IntoElement)]
struct DeviceRow {
    id: DeviceId,
}

impl RenderOnce for DeviceRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let Some(devices) = Devices::try_global(cx) else {
            return div().into_any_element();
        };
        let Some(device) = devices.read(cx).others().find(|d| d.id == id).cloned() else {
            return div().into_any_element();
        };
        let edit = window.use_keyed_state("settings-device-edit", cx, |_, _| RowEdit::default());

        if edit.read(cx).removing == Some(id) {
            return remove_confirm(&device, devices, edit);
        }
        let renaming = edit
            .read(cx)
            .renaming
            .as_ref()
            .filter(|(device, ..)| *device == id)
            .map(|(_, input, _)| input.clone());
        if let Some(input) = renaming {
            let save = edit.clone();
            return row_with_reset(
                "Rename".into(),
                (
                    format!("{} · Enter saves", platform_name(&device.platform)).into(),
                    Color::Muted,
                ),
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(180.)).child(input))
                    .child(
                        Button::new(element_id("rename-cancel", id))
                            .label("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .on_click(move |_, _, cx| edit.update(cx, |edit, cx| edit.cancel(cx))),
                    )
                    .child(
                        Button::new(element_id("rename-save", id))
                            .label("Save")
                            .variant(ButtonVariant::Accent)
                            .on_click(move |_, _, cx| save.update(cx, |edit, cx| edit.save(cx))),
                    ),
            );
        }

        let (description, action) = state(&device, &devices, cx);
        device_row(
            &device,
            description,
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(action)
                .child(device_menu(&device, edit)),
            cx,
        )
    }
}

fn device_row(
    device: &DirectoryDevice,
    (description, color): (SharedString, Color),
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme().colors.clone();
    let dot = div()
        .size(px(7.))
        .rounded_full()
        .map(|dot| match device.online {
            true => dot.bg(Color::Success.hsla(cx)),
            false => dot.border_1().border_color(colors.muted),
        });
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .py(px(10.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(dot)
                        .child(Text::new(device.name.clone()).truncate(true)),
                )
                .child(
                    Text::new(description)
                        .size(TextSize::Small)
                        .color(color)
                        .truncate(true),
                ),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

// The row's description and its button: pairing, paired, or neither.
fn state(
    device: &DirectoryDevice,
    devices: &Entity<Devices>,
    cx: &App,
) -> ((SharedString, Color), AnyElement) {
    let id = device.id;
    let name = &device.name;
    let read = devices.read(cx);
    let platform = platform_name(&device.platform);
    let presence = match device.online {
        true => "Online".to_owned(),
        false => format!("Last seen {}", ago(device.last_seen_at)),
    };
    let devices = devices.clone();
    let button = |what: &str, label: &'static str, variant: ButtonVariant| {
        Button::new(element_id(what, id))
            .label(label)
            .variant(variant)
    };

    match read.pairing(id) {
        Some(Pairing::Waiting { code }) => {
            let text = match code {
                Some(code) => format!("Approve on {name} · {code}"),
                None => format!("Asking {name}…"),
            };
            return (
                (text.into(), Color::Info),
                button("cancel", "Cancel", ButtonVariant::Ghost)
                    .on_click(move |_, _, cx| {
                        devices.update(cx, |devices, cx| devices.cancel_pairing(id, cx))
                    })
                    .into_any_element(),
            );
        }
        Some(Pairing::Failed(error)) => {
            return (
                (dial_error(error, name).into(), Color::Danger),
                button("retry", "Try again", ButtonVariant::Default)
                    .on_click(move |_, _, cx| {
                        devices.update(cx, |devices, cx| devices.pair(id, cx))
                    })
                    .into_any_element(),
            );
        }
        None => {}
    }

    if let Some(host) = read.trust().host(id) {
        let forget = button("forget", "Disconnect", ButtonVariant::Default)
            .on_click(move |_, _, cx| devices.update(cx, |devices, cx| devices.forget(id, cx)));
        if host.public_key != device.public_key {
            return (
                (
                    format!("{name}'s identity changed. Disconnect and connect again").into(),
                    Color::Warning,
                ),
                forget.into_any_element(),
            );
        }
        return (
            (format!("Paired · {presence}").into(), Color::Muted),
            forget.into_any_element(),
        );
    }

    let ready = read.status() == Some(LinkStatus::Ready);
    let description = match (device.online, device.accepts_remote) {
        (true, false) => format!("{platform} · Remote access off"),
        _ => format!("{platform} · {presence}"),
    };
    (
        (description.into(), Color::Muted),
        button("connect", "Connect", ButtonVariant::Default)
            .disabled(!ready || !device.online || !device.accepts_remote)
            .on_click(move |_, _, cx| devices.update(cx, |devices, cx| devices.pair(id, cx)))
            .into_any_element(),
    )
}

fn dial_error(error: DialError, name: &str) -> String {
    match error {
        DialError::RelayUnavailable => "Not connected to Kune".into(),
        DialError::Offline => format!("{name} is offline"),
        DialError::UnknownDevice => format!("{name} isn't in your account anymore"),
        DialError::IdentityChanged => format!("{name}'s identity changed"),
        DialError::PairingRequired => format!("{name} needs to approve this device again"),
        DialError::Timeout => format!("{name} didn't answer"),
        DialError::Closed => "The connection closed".into(),
        DialError::Denied(reason) => match reason {
            DenyReason::Declined => format!("{name} declined"),
            DenyReason::Expired => format!("Nobody answered on {name}"),
            DenyReason::IncomingDisabled => format!("{name} doesn't allow connections"),
            DenyReason::RateLimited => {
                format!("{name} declined recently. Try again in a few minutes")
            }
            DenyReason::Revoked => format!("{name} doesn't trust this device"),
            DenyReason::IdentityChanged => format!("{name} doesn't recognize this device's key"),
            DenyReason::Incompatible => format!("{name} runs an incompatible version of Kune"),
            DenyReason::Unknown => format!("{name} refused"),
        },
    }
}

fn device_menu(device: &DirectoryDevice, edit: Entity<RowEdit>) -> impl IntoElement {
    let id = device.id;
    let name = device.name.clone();
    DropdownMenu::new(element_id("menu", id))
        .align(Align::End)
        .trigger(
            Button::new(element_id("menu-trigger", id))
                .icon(IconName::MenuDots)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small),
        )
        .menu(move |_, _| {
            let rename = edit.clone();
            let remove = edit.clone();
            let name = name.clone();
            Menu::new()
                .item(
                    MenuItem::new("Rename")
                        .icon(IconName::Pen)
                        .on_click(move |window, cx| {
                            rename.update(cx, |edit, cx| edit.rename(id, &name, window, cx))
                        }),
                )
                .separator()
                .item(
                    MenuItem::new("Remove from account")
                        .icon(IconName::Trash)
                        .destructive(true)
                        .on_click(move |_, cx| {
                            remove.update(cx, |edit, cx| {
                                edit.renaming = None;
                                edit.removing = Some(id);
                                cx.notify();
                            })
                        }),
                )
        })
}

fn remove_confirm(
    device: &DirectoryDevice,
    devices: Entity<Devices>,
    edit: Entity<RowEdit>,
) -> AnyElement {
    let id = device.id;
    let done = edit.clone();
    row_with_reset(
        format!("Remove {} from your account?", device.name).into(),
        (
            "It's signed out, and every device stops trusting it".into(),
            Color::Warning,
        ),
        None,
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Button::new(element_id("remove-cancel", id))
                    .label("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_click(move |_, _, cx| edit.update(cx, |edit, cx| edit.cancel(cx))),
            )
            .child(
                Button::new(element_id("remove-confirm", id))
                    .label("Remove")
                    .variant(ButtonVariant::Destructive)
                    .on_click(move |_, _, cx| {
                        devices.update(cx, |devices, cx| devices.remove(id, cx));
                        done.update(cx, |edit, cx| edit.cancel(cx));
                    }),
            ),
    )
}

fn removed_host_row(id: DeviceId, cx: &App) -> AnyElement {
    let Some(devices) = Devices::try_global(cx) else {
        return div().into_any_element();
    };
    let Some(host) = devices.read(cx).trust().host(id).cloned() else {
        return div().into_any_element();
    };
    row_with_reset(
        host.name.into(),
        (
            format!(
                "{} · Removed from your account",
                platform_name(&host.platform)
            )
            .into(),
            Color::Warning,
        ),
        None,
        Button::new(element_id("forget-removed", id))
            .label("Disconnect")
            .on_click(move |_, _, cx| devices.update(cx, |devices, cx| devices.forget(id, cx))),
    )
}

fn controller_row(id: DeviceId, cx: &App) -> AnyElement {
    let Some(devices) = Devices::try_global(cx) else {
        return div().into_any_element();
    };
    let read = devices.read(cx);
    let Some(controller) = read
        .trust()
        .controllers
        .iter()
        .find(|controller| controller.device_id == id)
        .cloned()
    else {
        return div().into_any_element();
    };
    row_with_reset(
        controller.name.clone().into(),
        (controller_description(&controller).into(), Color::Muted),
        None,
        Button::new(element_id("revoke", id))
            .label("Revoke")
            .on_click(move |_, _, cx| devices.update(cx, |devices, cx| devices.revoke(id, cx))),
    )
}

fn controller_description(controller: &TrustedController) -> String {
    let platform = platform_name(&controller.platform);
    match controller.last_connected_at {
        Some(at) => format!("{platform} · Last connected {}", ago(at)),
        None => format!("{platform} · Approved {}", ago(controller.approved_at)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_says_who() {
        let reasons = [
            DenyReason::Declined,
            DenyReason::Expired,
            DenyReason::IncomingDisabled,
            DenyReason::RateLimited,
            DenyReason::Revoked,
            DenyReason::IdentityChanged,
            DenyReason::Incompatible,
            DenyReason::Unknown,
        ];
        for reason in reasons {
            assert!(dial_error(DialError::Denied(reason), "Gaming PC").contains("Gaming PC"));
        }
    }
}
