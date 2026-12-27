use ::account::{Account, AccountState};
use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement, RenderOnce, SharedString,
    Styled, Window, div, px,
};
use ui::{Avatar, Button, ButtonVariant, Color, Spinner, Text};

use crate::{
    categories::{Item, row_with_reset, setting_layout},
    providers::MARK_GAP,
};

const YOUR_ACCOUNT: &str = "Your account";

pub(crate) fn items(cx: &App) -> Vec<Item> {
    match Account::global(cx).read(cx).state() {
        AccountState::SignedOut => vec![
            Item::new(
                "Sign in to Kune",
                &["log in", "login", "sign up", "register", "github", "email"],
                signed_out_row,
            )
            .section(YOUR_ACCOUNT),
        ],
        AccountState::SigningIn => vec![
            Item::new(
                "Signing in",
                &["log in", "login", "cancel", "browser"],
                signing_in_row,
            )
            .section(YOUR_ACCOUNT),
        ],
        AccountState::SignedIn(profile) => {
            let words = ["profile", "name", "email", "avatar", "picture"]
                .into_iter()
                .map(SharedString::from)
                .chain([profile.user.email.clone().into()])
                .collect();
            vec![
                Item::build(profile.display_name().to_owned(), words, profile_row)
                    .section(YOUR_ACCOUNT),
                Item::new("Sign out", &["log out", "logout", "session"], sign_out_row)
                    .section(YOUR_ACCOUNT),
                Item::new(
                    "Delete account",
                    &["remove", "erase", "close", "data", "privacy"],
                    |_| DeleteRow.into_any_element(),
                )
                .section(YOUR_ACCOUNT),
            ]
        }
    }
}

fn signed_out_row(cx: &App) -> AnyElement {
    let description = match Account::global(cx).read(cx).error() {
        Some(error) => (error.to_string().into(), Color::Danger),
        None => (
            "Use your other devices from this one. Everything here works without an account".into(),
            Color::Muted,
        ),
    };
    row_with_reset(
        "Sign in to Kune".into(),
        description,
        None,
        sign_in_button("settings-account-sign-in"),
    )
}

pub(crate) fn sign_in_button(id: &'static str) -> Button {
    Button::new(id)
        .label("Sign in")
        .variant(ButtonVariant::Accent)
        .on_click(|_, _, cx| {
            Account::global(cx).update(cx, |account, cx| account.sign_in(cx));
        })
}

pub(crate) fn cancel_sign_in_button(id: &'static str) -> Button {
    Button::new(id).label("Cancel").on_click(|_, _, cx| {
        Account::global(cx).update(cx, |account, cx| account.cancel_sign_in(cx));
    })
}

fn signing_in_row(_: &App) -> AnyElement {
    row_with_reset(
        "Signing in".into(),
        ("Continue in your browser".into(), Color::Muted),
        None,
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(Spinner::new().color(Color::Muted))
            .child(cancel_sign_in_button("settings-account-cancel-sign-in")),
    )
}

fn sign_out_row(cx: &App) -> AnyElement {
    row_with_reset(
        "Sign out".into(),
        (
            "Your projects and threads stay on this device".into(),
            Color::Muted,
        ),
        None,
        Button::new("settings-account-sign-out")
            .label("Sign out")
            .disabled(Account::global(cx).read(cx).deleting())
            .on_click(|_, _, cx| {
                Account::global(cx).update(cx, |account, cx| account.sign_out(cx));
            }),
    )
}

fn profile_row(cx: &App) -> AnyElement {
    let account = Account::global(cx);
    let account = account.read(cx);
    let Some(profile) = account.profile() else {
        return div().into_any_element();
    };
    // Without a name the email is the label, so it isn't repeated under it.
    let description = match profile.user.name {
        Some(_) => profile.user.email.clone(),
        None => String::new(),
    };
    div()
        .flex()
        .items_center()
        .gap(MARK_GAP)
        .child(
            Avatar::new(profile.display_name().to_owned())
                .image(account.avatar())
                .size(px(32.)),
        )
        .child(
            div().flex_1().min_w_0().child(setting_layout(
                Text::new(profile.display_name().to_owned())
                    .weight(FontWeight::MEDIUM)
                    .truncate(true),
                (description.into(), Color::Muted),
                div(),
            )),
        )
        .into_any_element()
}

#[derive(IntoElement)]
struct DeleteRow;

impl RenderOnce for DeleteRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let confirming = window.use_keyed_state("settings-account-delete", cx, |_, _| false);
        if !*confirming.read(cx) {
            return row_with_reset(
                "Delete account".into(),
                (
                    "Your projects and threads stay on your devices".into(),
                    Color::Muted,
                ),
                None,
                Button::new("settings-account-delete-start")
                    .label("Delete")
                    .variant(ButtonVariant::Destructive)
                    .loading(Account::global(cx).read(cx).deleting())
                    .on_click(move |_, _, cx| set(&confirming, true, cx)),
            );
        }
        let cancel = confirming.clone();
        row_with_reset(
            "Delete your Kune account?".into(),
            (
                "All your devices are signed out and can't reach each other. This can't be undone"
                    .into(),
                Color::Warning,
            ),
            None,
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new("settings-account-delete-cancel")
                        .label("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, _, cx| set(&cancel, false, cx)),
                )
                .child(
                    Button::new("settings-account-delete-confirm")
                        .label("Delete account")
                        .variant(ButtonVariant::Destructive)
                        .on_click(move |_, _, cx| {
                            set(&confirming, false, cx);
                            Account::global(cx).update(cx, |account, cx| account.delete(cx));
                        }),
                ),
        )
    }
}

fn set(state: &Entity<bool>, value: bool, cx: &mut App) {
    state.update(cx, |state, cx| {
        *state = value;
        cx.notify();
    });
}
