use ::account::{Account, AccountState};
use ::devices::{Devices, Pairing, platform_name};
use gpui::{
    AnyElement, App, AppContext, Context, ElementId, Entity, Focusable, FontWeight, IntoElement,
    ParentElement, RenderOnce, SharedString, Styled, Subscription, Window, div, px,
};
use protocol::{
    DeviceId, Timestamp,
    relay::{DenyReason, DirectoryDevice},
};
use remote::{DialError, LinkStatus, TrustedController};
use ui::{
    Align, Button, ButtonSize, ButtonVariant, Color, DropdownMenu, Icon, IconName, IconSize,
    InputSize, Menu, MenuItem, Switch, Text, TextInput, TextInputEvent, TextSize,
    relative_time_long,
};

use crate::{
    account::{cancel_sign_in_button, sign_in_button},
    categories::{CONTROL_WIDTH, Item, empty_state, row_with_reset, setting_layout},
    providers::MARK_GAP,
    view::CARD_PADDING,
};

const THIS_DEVICE: &str = "This device";
const YOUR_DEVICES: &str = "Your devices";
const CONTROLLERS: &str = "Can control this device";
const SIGN_IN: &str = "Sign in to use your other devices";
const SIGN_IN_WHY: &str =
    "Work with the projects and threads on your other computers from this one";

pub(crate) fn items(cx: &App) -> Vec<Item> {
    let Some(devices) = Devices::try_global(cx) else {
        return vec![item("Devices", None, &[], |cx| {
            empty_state(
                IconName::ShieldWarning,
                "Devices aren't available",
                "Kune couldn't read which devices this one trusts; the log says why",
                cx,
            )
        })];
    };
    if Account::global(cx).read(cx).profile().is_none() {
        return vec![item(
            SIGN_IN,
            None,
            &["log in", "remote", "connect", "pair", "computer"],
            sign_in_row,
        )];
    }
    let devices = devices.read(cx);
    let this = devices.id();
    let words = keywords(&[
        "devices",
        "this device",
        "name",
        "rename",
        "computer",
        "status",
        "relay",
        "connected",
        "online",
        "offline",
    ]);
    let mut items = vec![
        Item::build(devices.name().to_owned(), words, move |_| {
            DeviceRow { id: this }.into_any_element()
        })
        .in_section(Some(THIS_DEVICE)),
        item(
            "Allow other devices to connect",
            Some(THIS_DEVICE),
            &["remote", "access", "control", "incoming", "pair"],
            accept_row,
        ),
    ];

    let others: Vec<_> = devices
        .others()
        .map(|device| (device.id, device.name.clone()))
        .collect();
    if devices.link_state().is_some() && others.is_empty() {
        items.push(item("No other devices", Some(YOUR_DEVICES), &[], |_| {
            no_other_devices()
        }));
    }
    items.extend(others.into_iter().map(|(id, name)| {
        let words = keywords(&["device", "connect", "pair", "remote", "computer"]);
        Item::build(name, words, move |_| DeviceRow { id }.into_any_element())
            .in_section(Some(YOUR_DEVICES))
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
        items.extend(gone.collect::<Vec<_>>().into_iter().map(|(id, name)| {
            let words = keywords(&["device", "removed", "disconnect", "remote"]);
            Item::build(name, words, move |cx| removed_host_row(id, cx))
                .in_section(Some(YOUR_DEVICES))
        }));
    }

    let controllers = &devices.trust().controllers;
    items.extend(controllers.iter().map(|controller| {
        let id = controller.device_id;
        let words = keywords(&["revoke", "trusted", "remote", "control", "access"]);
        Item::build(controller.name.clone(), words, move |cx| {
            controller_row(id, cx)
        })
        .in_section(Some(CONTROLLERS))
    }));
    items
}

fn item(
    label: &'static str,
    section: Option<&'static str>,
    words: &[&'static str],
    row: fn(&App) -> AnyElement,
) -> Item {
    let words = keywords(words)
        .into_iter()
        .chain(["devices".into()])
        .collect();
    Item::build(label, words, row).in_section(section)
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

// The title, description and button to sign in with, or to cancel while that's going on.
fn sign_in_parts(cx: &App) -> (&'static str, &'static str, Button) {
    match Account::global(cx).read(cx).state() {
        AccountState::SigningIn => (
            "Signing in",
            "Continue in your browser",
            cancel_sign_in_button("settings-devices-cancel-sign-in"),
        ),
        _ => (
            SIGN_IN,
            SIGN_IN_WHY,
            sign_in_button("settings-devices-sign-in"),
        ),
    }
}

// The whole page while signed out. A search shows `sign_in_row` instead.
pub(crate) fn signed_out_page(cx: &App) -> Option<AnyElement> {
    if Devices::try_global(cx).is_none() || Account::global(cx).read(cx).profile().is_some() {
        return None;
    }
    let (title, description, button) = sign_in_parts(cx);
    let page = div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(
            Icon::new(IconName::Devices)
                .size(px(48.))
                .color(Color::Muted),
        )
        .child(
            div().mt(px(20.)).child(
                Text::new(title)
                    .size(TextSize::XLarge)
                    .weight(FontWeight::SEMIBOLD),
            ),
        )
        .child(
            div()
                .mt(px(6.))
                .child(Text::new(description).color(Color::Muted)),
        )
        .child(div().mt(px(20.)).child(button.size(ButtonSize::Large)));
    Some(page.into_any_element())
}

fn sign_in_row(cx: &App) -> AnyElement {
    let (title, description, button) = sign_in_parts(cx);
    row_with_reset(
        title.into(),
        (description.into(), Color::Muted),
        None,
        button,
    )
}

fn no_other_devices() -> AnyElement {
    div()
        .py(CARD_PADDING)
        .flex()
        .items_center()
        .gap(MARK_GAP)
        .child(device_icon(false))
        .child(
            Text::new("Sign in to Kune on another computer to see it here")
                .size(TextSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}

fn device_icon(online: bool) -> Icon {
    Icon::new(IconName::Devices)
        .icon_size(IconSize::Large)
        .color(if online { Color::Default } else { Color::Muted })
}

// A row under "Your devices", the only ones with an icon.
fn other_device_row(
    online: bool,
    label: impl Into<SharedString>,
    description: (SharedString, Color),
    control: impl IntoElement,
) -> AnyElement {
    let label = Text::new(label).weight(FontWeight::MEDIUM).truncate(true);
    div()
        .flex()
        .items_center()
        .gap(MARK_GAP)
        .child(device_icon(online))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(setting_layout(label, description, control)),
        )
        .into_any_element()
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

fn this_device_row(devices: &Devices, edit: Entity<RowEdit>) -> AnyElement {
    let id = devices.id();
    let name = devices.name().to_owned();
    let status = devices.status();
    let (text, color) = match status {
        None => ("Couldn't connect to Kune", Color::Warning),
        Some(LinkStatus::Ready) => ("Online", Color::Muted),
        Some(LinkStatus::Connecting { attempt: 0 }) => ("Connecting…", Color::Muted),
        Some(LinkStatus::Connecting { .. }) => ("Can't reach Kune · Retrying…", Color::Warning),
        Some(LinkStatus::SignedOut) => ("Your session ended · Sign in again", Color::Warning),
        Some(LinkStatus::Removed) => (
            "This device was removed from your account · Sign in again",
            Color::Danger,
        ),
        Some(LinkStatus::Incompatible) => ("Update Kune to use your devices", Color::Warning),
    };
    let description = format!("{} · {text}", platform_name(std::env::consts::OS));
    // The account keeps the name, so it can't be changed without a link.
    let rename = devices.link_state().is_some().then(|| {
        let name = name.clone();
        Button::new(element_id("rename", id))
            .label("Rename")
            .on_click(move |_, window, cx| {
                edit.update(cx, |edit, cx| edit.rename(id, &name, window, cx))
            })
    });
    row_with_reset(
        name.into(),
        (description.into(), color),
        None,
        div().children(rename),
    )
}

// What's being done to one of the devices' rows, if anything.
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
                .size(InputSize::Medium)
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
        // One for every row, so only one is edited at a time.
        let edit = window.use_keyed_state("settings-device-edit", cx, |_, _| RowEdit::default());
        let renaming = edit
            .read(cx)
            .renaming
            .as_ref()
            .filter(|(device, ..)| *device == id)
            .map(|(_, input, _)| input.clone());
        let this = devices.read(cx).id() == id;
        if let Some(input) = renaming {
            return rename_row(id, this, input, edit);
        }
        if this {
            return this_device_row(devices.read(cx), edit);
        }
        let Some(device) = devices.read(cx).others().find(|d| d.id == id).cloned() else {
            return div().into_any_element();
        };
        if edit.read(cx).removing == Some(id) {
            return remove_confirm(&device, devices, edit);
        }

        let (description, action) = state(&device, &devices, cx);
        other_device_row(
            device.online,
            device.name.clone(),
            description,
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(action)
                .child(device_menu(&device, edit)),
        )
    }
}

fn rename_row(
    id: DeviceId,
    this: bool,
    input: Entity<TextInput>,
    edit: Entity<RowEdit>,
) -> AnyElement {
    let save = edit.clone();
    let label = "Rename";
    let description = ("Your other devices see it too".into(), Color::Muted);
    let control = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().w(CONTROL_WIDTH).child(input))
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
        );
    match this {
        true => row_with_reset(label.into(), description, None, control),
        false => other_device_row(true, label, description, control),
    }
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
            let description = match code {
                Some(code) => (format!("Approve on {name} · {code}").into(), Color::Default),
                None => (format!("Asking {name}…").into(), Color::Muted),
            };
            return (
                description,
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
    other_device_row(
        device.online,
        format!("Remove {} from your account?", device.name),
        (
            "It's signed out, and every device stops trusting it".into(),
            Color::Warning,
        ),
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
    other_device_row(
        false,
        host.name,
        (
            format!(
                "{} · Removed from your account",
                platform_name(&host.platform)
            )
            .into(),
            Color::Warning,
        ),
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
