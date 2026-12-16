use std::{cell::Cell, collections::HashSet, rc::Rc};

use account::{Account, AccountState, CancelSignIn, Device, SignIn, SignOut};
use gpui::{
    Action, AnyElement, App, AppContext, Context, ElementId, Entity, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, RenderOnce, SharedString, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use protocol::{DeviceId, Timestamp};
use relay::DialTarget;
use remote::{RelayStatus, Remote};
use settings::Settings as _;
use theme::ActiveTheme;
use ui::{
    Align, Avatar, Button, ButtonSize, ButtonVariant, Color, DismissModal, Divider, DropdownMenu,
    Icon, IconName, IconSize, InputSize, Menu, MenuItem, Side, Spinner, Switch, Text, TextInput,
    TextInputEvent, TextSize, Toast, ToastId, ToastKind, Tooltip, TooltipExt,
};

use crate::categories::{Item, row_with_reset};

const MAX_NAME: usize = 100;

pub(crate) fn items(cx: &App) -> Vec<Item> {
    let mut items = vec![Item {
        label: "Kune account".into(),
        keywords: [
            "sign in", "log in", "login", "sign out", "email", "github", "profile",
        ]
        .into_iter()
        .map(SharedString::from)
        .collect(),
        section: None,
        row: Rc::new(profile_row),
    }];
    if Account::global(cx).read(cx).profile().is_some() {
        items.push(Item {
            label: "Remote access".into(),
            keywords: [
                "remote",
                "relay",
                "connect",
                "pair",
                "access",
                "other devices",
            ]
            .into_iter()
            .map(SharedString::from)
            .collect(),
            section: None,
            row: Rc::new(remote_access_row),
        });
        items.push(Item {
            label: "Devices".into(),
            keywords: [
                "device", "computer", "machine", "rename", "sign out", "remove", "revoke",
            ]
            .into_iter()
            .map(SharedString::from)
            .collect(),
            section: Some("Devices".into()),
            row: Rc::new(|_| DevicesList.into_any_element()),
        });
    }
    items
}

fn profile_row(cx: &App) -> AnyElement {
    let account = Account::global(cx).read(cx);
    match account.state() {
        AccountState::SignedIn(profile) => {
            let name = SharedString::from(profile.display_name().to_owned());
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(10.))
                .child(
                    Avatar::new(name.clone())
                        .image(account.avatar())
                        .size(px(36.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(Text::new(name).weight(FontWeight::MEDIUM).truncate(true))
                        .child(
                            Text::new(profile.user.email.clone())
                                .size(TextSize::Small)
                                .color(Color::Muted)
                                .truncate(true),
                        ),
                )
                .child(action_button(
                    "settings-account-sign-out",
                    "Sign out",
                    SignOut,
                ))
                .into_any_element()
        }
        AccountState::SigningIn => row_with_reset(
            "Kune account".into(),
            ("Finish signing in in your browser".into(), Color::Muted),
            None,
            action_button("settings-account-cancel", "Cancel", CancelSignIn)
                .variant(ButtonVariant::Ghost),
        ),
        AccountState::SignedOut => {
            let description = match account.error() {
                Some(error) => (error.to_string().into(), Color::Danger),
                None => ("Not signed in".into(), Color::Muted),
            };
            row_with_reset(
                "Kune account".into(),
                description,
                None,
                action_button("settings-account-sign-in", "Sign in", SignIn)
                    .variant(ButtonVariant::Accent),
            )
        }
    }
}

fn remote_access_row(cx: &App) -> AnyElement {
    let on = cx.device_settings().remote_access;
    let remote = Remote::global(cx).read(cx);
    let clients: Vec<_> = (remote.connected_clients().iter())
        .map(|(_, name)| name.as_str())
        .collect();
    let description = match (on, remote.status()) {
        (false, _) => (
            "Let your other devices run agents on this computer".into(),
            Color::Muted,
        ),
        (true, RelayStatus::Online) if !clients.is_empty() => (
            format!("On · In use by {}", clients.join(", ")),
            Color::Muted,
        ),
        (true, RelayStatus::Online) => (
            "On · Your other devices can ask to connect".into(),
            Color::Muted,
        ),
        (true, RelayStatus::Offline { error }) => {
            (format!("On · Offline, retrying ({error})"), Color::Warning)
        }
        (true, _) => ("On · Connecting…".into(), Color::Muted),
    };
    row_with_reset(
        "Remote access".into(),
        (description.0.into(), description.1),
        None,
        Switch::new("settings-remote-access")
            .checked(on)
            .on_change(|on, _, cx| {
                cx.update_device_settings(|settings| settings.remote_access = on)
            }),
    )
}

fn action_button(id: &'static str, label: &'static str, action: impl Action) -> Button {
    Button::new(id)
        .label(label)
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

#[derive(IntoElement)]
struct DevicesList;

impl RenderOnce for DevicesList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        window.use_keyed_state("settings-devices", cx, DevicesView::new)
    }
}

struct DevicesView {
    user: Option<String>,
    devices: Option<Vec<Device>>,
    error: Option<SharedString>,
    loading: Option<Task<()>>,
    renaming: Option<Rename>,
    connecting: HashSet<String>,
    _account: Subscription,
    _remote: Subscription,
}

struct Rename {
    id: String,
    input: Entity<TextInput>,
    _events: Subscription,
}

impl DevicesView {
    fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = Account::global(cx);
        let _account = cx.observe(&account, |this, account, cx| {
            let user = user_id(&account, cx);
            if user != this.user {
                this.user = user;
                this.devices = None;
                this.renaming = None;
                this.load(cx);
            }
        });
        let _remote = cx.observe(&Remote::global(cx), |_, _, cx| cx.notify());
        let mut this = Self {
            user: user_id(&account, cx),
            devices: None,
            error: None,
            loading: None,
            renaming: None,
            connecting: HashSet::new(),
            _account,
            _remote,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        if self.user.is_none() {
            self.loading = None;
            return;
        }
        let devices = Account::global(cx).update(cx, |account, cx| account.devices(cx));
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = devices.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                match result {
                    Ok(devices) => this.devices = Some(devices),
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn device_mut(&mut self, id: &str) -> Option<&mut Device> {
        self.devices
            .iter_mut()
            .flatten()
            .find(|device| device.id == id)
    }

    fn start_rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.device_mut(&id).map(|device| device.name.clone()) else {
            return;
        };
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .text(name)
                .size(InputSize::Small)
                .max_length(MAX_NAME)
        });
        input.update(cx, |input, cx| input.select_all_text(cx));
        let _events =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &TextInputEvent, _, cx| match event {
                    TextInputEvent::Submitted | TextInputEvent::Blurred => {
                        this.finish_rename(true, cx)
                    }
                    TextInputEvent::Cancelled => this.finish_rename(false, cx),
                    _ => {}
                },
            );
        window.focus(&input.focus_handle(cx), cx);
        self.renaming = Some(Rename { id, input, _events });
        cx.notify();
    }

    fn finish_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(rename) = self.renaming.take() else {
            return;
        };
        cx.notify();
        let name = rename.input.read(cx).value().trim().to_owned();
        let Some(device) = self.device_mut(&rename.id) else {
            return;
        };
        if !commit || name.is_empty() || device.name == name {
            return;
        }
        let previous = std::mem::replace(&mut device.name, name.clone());
        let id = rename.id;
        let renamed = Account::global(cx).update(cx, |account, cx| {
            account.rename_device(id.clone(), name, cx)
        });
        cx.spawn(async move |this, cx| {
            let result = renamed.await;
            this.update(cx, |this, cx| {
                let Some(device) = this.device_mut(&id) else {
                    return;
                };
                match result {
                    Ok(renamed) => *device = renamed,
                    Err(error) => {
                        device.name = previous;
                        Toast::new(ToastKind::Error, "Couldn't rename the device")
                            .description(error.to_string())
                            .show(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn sign_out_device(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(devices) = &mut self.devices else {
            return;
        };
        let Some(index) = devices.iter().position(|device| device.id == id) else {
            return;
        };
        let device = devices.remove(index);
        cx.notify();
        let removed = Account::global(cx).update(cx, |account, cx| account.remove_device(id, cx));
        cx.spawn(async move |this, cx| {
            let result = removed.await;
            this.update(cx, |this, cx| match result {
                Ok(()) => {
                    Toast::new(ToastKind::Success, format!("Signed out {}", device.name)).show(cx);
                }
                Err(error) => {
                    Toast::new(
                        ToastKind::Error,
                        format!("Couldn't sign out {}", device.name),
                    )
                    .description(error.to_string())
                    .show(cx);
                    this.load(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn connect(&mut self, device: &Device, cx: &mut Context<Self>) {
        let Ok(device_id) = device.id.parse::<DeviceId>() else {
            return;
        };
        let target = DialTarget {
            device_id,
            name: device.name.clone(),
            public_key: device.public_key,
        };
        let name = device.name.clone();
        let asking: Rc<Cell<Option<ToastId>>> = Rc::default();
        let connected = Remote::global(cx).update(cx, |remote, cx| {
            let (asking, name) = (asking.clone(), name.clone());
            remote.connect(
                target,
                move |code, cx| {
                    let toast = Toast::new(ToastKind::Info, format!("Allow this device on {name}"))
                        .description(format!(
                            "Check that {name} shows {code}, then allow it there."
                        ))
                        .persistent()
                        .show(cx);
                    asking.set(Some(toast));
                },
                cx,
            )
        });
        self.connecting.insert(device.id.clone());
        cx.notify();
        let id = device.id.clone();
        cx.spawn(async move |this, cx| {
            let result = connected.await;
            this.update(cx, |this, cx| {
                this.connecting.remove(&id);
                if let Some(toast) = asking.take() {
                    toast.dismiss(cx);
                }
                match result {
                    Ok(host) => Toast::new(ToastKind::Success, format!("Connected to {host}"))
                        .description("Its projects are in the sidebar now.")
                        .show(cx),
                    Err(error) => {
                        Toast::new(ToastKind::Error, format!("Couldn't connect to {name}"))
                            .description(error.to_string())
                            .show(cx)
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn device_row(&self, device: &Device, now: Timestamp, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let renaming = (self.renaming.as_ref())
            .filter(|rename| rename.id == device.id)
            .map(|rename| rename.input.clone());
        let status = DeviceStatus::of(device, cx);
        let mut details = Vec::new();
        if device.current {
            details.push("This device".to_owned());
        }
        details.push(platform_label(&device.platform));
        details.push(format!("v{}", device.version));
        if !device.current {
            details.push(if status.online {
                "Online".to_owned()
            } else {
                last_seen(device.last_seen_at, now)
            });
        }
        if status.host {
            details.push("In your sidebar".to_owned());
        }
        if status.client {
            details.push("Can use this computer".to_owned());
        }
        let online = status.online && !device.current;
        let connecting = self.connecting.contains(&device.id);

        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(10.))
            .child(
                div()
                    .size(px(36.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(colors.surface)
                    .border_1()
                    .border_color(colors.border)
                    .relative()
                    .child(Icon::new(IconName::Monitor).color(Color::Muted))
                    .when(online, |this| {
                        this.child(
                            div()
                                .absolute()
                                .right(px(-3.))
                                .bottom(px(-3.))
                                .size(px(10.))
                                .rounded_full()
                                .bg(colors.success)
                                .border_2()
                                .border_color(colors.bg),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .map(|this| match renaming {
                        // The modal closes on escape; here escape only ends the rename.
                        Some(input) => this.child(
                            div()
                                .on_action(|_: &DismissModal, _, _| {})
                                .max_w(px(280.))
                                .child(input),
                        ),
                        None => this.child(Text::new(device.name.clone()).truncate(true)),
                    })
                    .child(
                        Text::new(details.join(" · "))
                            .size(TextSize::Small)
                            .color(Color::Muted)
                            .truncate(true),
                    ),
            )
            .when(connecting, |this| {
                this.child(Spinner::new().size(IconSize::Small).color(Color::Muted))
            })
            .child(self.device_menu(device, status, cx))
            .into_any_element()
    }

    fn device_menu(
        &self,
        device: &Device,
        status: DeviceStatus,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = device.id.clone();
        let current = device.current;
        let this = cx.entity().downgrade();
        let device = device.clone();
        let can_connect = !current && !status.host && status.online && status.accepting;
        let connecting = self.connecting.contains(&id);
        DropdownMenu::new(ElementId::Name(format!("settings-device-{id}").into()))
            .trigger(
                Button::new(ElementId::Name(format!("settings-device-menu-{id}").into()))
                    .icon(IconName::MenuDots)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .with_tooltip(Tooltip::new("More")),
            )
            .side(Side::Bottom)
            .align(Align::End)
            .menu(move |_, _| {
                let (rename, sign_out, connect) = (this.clone(), this.clone(), this.clone());
                let device_id = status.device_id;
                let (rename_id, sign_out_id) = (id.clone(), id.clone());
                let mut menu = Menu::new();
                if can_connect {
                    let device = device.clone();
                    menu = menu
                        .item(
                            MenuItem::new("Connect")
                                .icon(IconName::Plug)
                                .disabled(connecting)
                                .on_click(move |_, cx| {
                                    connect
                                        .update(cx, |this, cx| this.connect(&device, cx))
                                        .ok();
                                }),
                        )
                        .separator();
                }
                if status.host {
                    menu = menu.item(
                        MenuItem::new("Stop using")
                            .icon(IconName::Plug)
                            .description("Its projects leave the sidebar")
                            .on_click(move |_, cx| {
                                if let Some(device_id) = device_id {
                                    Remote::global(cx)
                                        .update(cx, |remote, cx| remote.forget_host(device_id, cx));
                                }
                            }),
                    );
                }
                if status.client {
                    menu = menu.item(
                        MenuItem::new("Remove access")
                            .icon(IconName::Lock)
                            .description("It can no longer use this computer")
                            .on_click(move |_, cx| {
                                if let Some(device_id) = device_id {
                                    Remote::global(cx).update(cx, |remote, cx| {
                                        remote.remove_client(device_id, cx)
                                    });
                                }
                            }),
                    );
                }
                menu.item(MenuItem::new("Rename").icon(IconName::Pen).on_click(
                    move |window, cx| {
                        rename
                            .update(cx, |this, cx| {
                                this.start_rename(rename_id.clone(), window, cx)
                            })
                            .ok();
                    },
                ))
                .separator()
                .item(
                    MenuItem::new("Sign out")
                        .icon(IconName::Logout)
                        .destructive(true)
                        .on_click(move |window, cx| {
                            if current {
                                window.dispatch_action(SignOut.boxed_clone(), cx);
                            } else {
                                sign_out
                                    .update(cx, |this, cx| {
                                        this.sign_out_device(sign_out_id.clone(), cx)
                                    })
                                    .ok();
                            }
                        }),
                )
            })
    }
}

impl Render for DevicesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match (&self.devices, &self.error) {
            (_, Some(error)) => status_row(
                Text::new(error.clone())
                    .size(TextSize::Small)
                    .color(Color::Danger)
                    .truncate(true),
                Some(
                    Button::new("settings-devices-retry")
                        .label("Try again")
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                ),
            ),
            (None, None) => status_row(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Spinner::new().size(IconSize::Small).color(Color::Muted))
                    .child(
                        Text::new("Loading devices…")
                            .size(TextSize::Small)
                            .color(Color::Muted),
                    ),
                None,
            ),
            (Some(devices), None) => {
                let now = Timestamp::now();
                let mut rows = Vec::new();
                for (i, device) in devices.iter().enumerate() {
                    if i > 0 {
                        rows.push(Divider::horizontal().into_any_element());
                    }
                    rows.push(self.device_row(device, now, cx));
                }
                div().flex().flex_col().children(rows).into_any_element()
            }
        };
        div().child(body)
    }
}

fn status_row(content: impl IntoElement, action: Option<Button>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .py(px(10.))
        .child(div().flex_1().min_w_0().child(content))
        .children(action)
        .into_any_element()
}

// What the relay says about a device, falling back on the server's list while this device
// isn't on the relay.
#[derive(Clone, Copy)]
struct DeviceStatus {
    device_id: Option<DeviceId>,
    online: bool,
    accepting: bool,
    // Paired with as a host.
    host: bool,
    // May use this computer's host.
    client: bool,
}

impl DeviceStatus {
    fn of(device: &Device, cx: &App) -> Self {
        let device_id = device.id.parse::<DeviceId>().ok();
        let remote = Remote::global(cx).read(cx);
        let presence = device_id.and_then(|id| remote.presence(id));
        Self {
            device_id,
            online: presence.map_or(device.online, |presence| presence.online),
            accepting: presence.map_or(device.accepting, |presence| presence.accepting),
            host: device_id.is_some_and(|id| remote.is_host(id)),
            client: device_id.is_some_and(|id| remote.is_client(id)),
        }
    }
}

fn user_id(account: &Entity<Account>, cx: &App) -> Option<String> {
    (account.read(cx).profile()).map(|profile| profile.user.id.clone())
}

fn platform_label(platform: &str) -> String {
    match platform {
        "windows" => "Windows".into(),
        "macos" => "macOS".into(),
        "linux" => "Linux".into(),
        other => other.into(),
    }
}

fn last_seen(then: Timestamp, now: Timestamp) -> String {
    const MINUTE: i64 = 60_000;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    const MONTH: i64 = 30 * DAY;
    let ago = now.0.saturating_sub(then.0);
    let (count, unit) = match ago {
        ..MINUTE => return "Active now".into(),
        MINUTE..HOUR => (ago / MINUTE, "minute"),
        HOUR..DAY => (ago / HOUR, "hour"),
        DAY..MONTH => (ago / DAY, "day"),
        MONTH.. => (ago / MONTH, "month"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("Active {count} {unit}{plural} ago")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_seen_picks_the_largest_whole_unit() {
        let now = Timestamp(1_000_000_000_000);
        let ago = |millis: i64| last_seen(Timestamp(now.0 - millis), now);
        assert_eq!(ago(-5_000), "Active now");
        assert_eq!(ago(59_999), "Active now");
        assert_eq!(ago(60_000), "Active 1 minute ago");
        assert_eq!(ago(3 * 3_600_000), "Active 3 hours ago");
        assert_eq!(ago(86_400_000), "Active 1 day ago");
        assert_eq!(ago(65 * 86_400_000), "Active 2 months ago");
    }
}
