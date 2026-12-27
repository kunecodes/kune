use client::ClientError;
use gpui::{
    App, AppContext, Context, Entity, Focusable, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use protocol::{Approval, ApprovalDecision, ApprovalId, ErrorCode, Secret, secret_name};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Checkbox, CheckboxSize, Color, IconName, InputSize,
    MONOSPACE, ShelfCard, Text, TextInput, TextInputEvent, keep_press,
};

use crate::{ThreadView, thread_view::Shown};

pub(crate) const SECRET_ICON: IconName = IconName::Key;

// The key, token or password an approval asks for, being typed.
pub(crate) struct SecretForm {
    pub approval_id: ApprovalId,
    input: Entity<TextInput>,
    // What the project would keep it as.
    name: Entity<TextInput>,
    // Set once it's to be kept: the names the project has by then.
    keep: Option<Vec<String>>,
    _typing: [Subscription; 2],
}

pub(crate) fn replaces_note(saved: &[String], name: &str) -> Option<String> {
    (saved.iter().any(|saved| saved == name)).then(|| format!("Replaces the saved {name}"))
}

pub(crate) fn save_error(error: &ClientError) -> SharedString {
    match error {
        ClientError::Command(error) if error.code == ErrorCode::Unsupported => {
            "Update Kune on that device first".into()
        }
        error => error.to_string().into(),
    }
}

impl SecretForm {
    pub fn new(approval: &Approval, window: &mut Window, cx: &mut Context<ThreadView>) -> Self {
        let placeholder = (approval.secret.as_ref())
            .and_then(|secret| secret.placeholder.clone())
            .unwrap_or_else(|| "Paste or type it here".to_owned());
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .size(InputSize::Medium)
                .masked(true)
                .bordered(false)
                .filled(false)
                .placeholder(placeholder)
        });
        let name = cx.new(|cx| {
            TextInput::new(window, cx)
                .size(InputSize::XSmall)
                .bordered(false)
                .filled(false)
                .padding_x(px(0.))
                .placeholder("Name")
                .text(secret_name(&approval.title).unwrap_or_default())
        });
        let _typing = [&input, &name].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, _, cx| match event {
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Submitted => this.submit_secret(cx),
                _ => {}
            })
        });
        Self {
            approval_id: approval.id,
            input,
            name,
            keep: None,
            _typing,
        }
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        [&self.input, &self.name]
            .iter()
            .any(|input| input.focus_handle(cx).is_focused(window))
    }

    pub fn keeps(&self) -> bool {
        self.keep.is_some()
    }

    pub fn name(&self, cx: &App) -> Option<String> {
        secret_name(self.name.read(cx).value())
    }

    pub fn set_keep(&mut self, saved: Option<Vec<String>>) {
        self.keep = saved;
    }

    // Trimmed: a pasted value often brings its line break along. `None` while it's empty.
    pub fn value(&self, cx: &App) -> Option<Secret> {
        let value = self.input.read(cx).value().trim();
        (!value.is_empty()).then(|| Secret(value.to_owned()))
    }

    pub fn card(
        &self,
        shown: Shown,
        count: usize,
        busy: bool,
        window: &Window,
        cx: &mut Context<ThreadView>,
    ) -> ShelfCard {
        let Shown {
            thread_id,
            approval,
            from,
        } = shown;
        let id = approval.id;
        let name = self.name(cx);
        let ready = self.value(cx).is_some() && (self.keep.is_none() || name.is_some());
        let keeps = self.keep.is_some();
        let replaces =
            (self.keep.as_ref().zip(name)).and_then(|(saved, name)| replaces_note(saved, &name));
        let colors = &cx.theme().colors;
        let naming = self.name.focus_handle(cx).is_focused(window);
        let underline = if naming { colors.muted } else { colors.border };
        let text = colors.text;
        let keep = keep_press(
            div()
                .id("secret-keep")
                .debug_selector(|| "secret-keep".into())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .whitespace_nowrap()
                .cursor_pointer()
                .when(keeps, |this| this.text_color(Color::Soft.hsla(cx)))
                .hover(move |style| style.text_color(text))
                .on_click(cx.listener(|this, _, _, cx| this.keep_secret(cx))),
        )
        .child(
            Checkbox::new("secret-keep-check")
                .checked(keeps)
                .size(CheckboxSize::Small),
        )
        .child(match keeps {
            true => "Save to project as",
            false => "Save to project",
        });
        let name = keeps.then(|| {
            div()
                .debug_selector(|| "secret-name".into())
                .w(px(140.))
                .min_w_0()
                .font_family(MONOSPACE)
                .border_b_1()
                .border_color(underline)
                .child(self.name.clone())
        });
        let muted = |text: String| Text::new(text).color(Color::Muted);
        let button = |id: &'static str, label: &'static str, variant| {
            Button::new(id)
                .debug_selector(move || id.into())
                .label(label)
                .size(ButtonSize::Small)
                .variant(variant)
        };
        let typing = self.input.focus_handle(cx).is_focused(window);
        let field = div()
            .debug_selector(|| "secret-field".into())
            .h(px(34.))
            .pr(px(5.))
            .flex()
            .items_center()
            .gap(px(2.))
            .rounded(px(8.))
            .border_1()
            .border_color(if typing { colors.muted } else { colors.border })
            .bg(colors.raised)
            .child(div().flex_1().min_w_0().child(self.input.clone()))
            .child(
                button("secret-decline", "Decline", ButtonVariant::Ghost)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.answer(thread_id, id, ApprovalDecision::Deny, Vec::new(), cx)
                    })),
            )
            .child(
                button("secret-use", "Use", ButtonVariant::Accent)
                    .disabled(busy || !ready)
                    .on_click(cx.listener(|this, _, _, cx| this.submit_secret(cx))),
            );
        ShelfCard::new(SECRET_ICON, approval.title)
            .when(count > 1, |card| card.note(format!("1 of {count}")))
            .children(from.map(|from| muted(format!("From {from}")).truncate(true)))
            .children(approval.detail.map(muted))
            .child(div().pt(px(6.)).pb(px(3.)).child(field))
            .children(replaces.map(muted))
            .last(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(keep)
                    .children(name),
            )
    }
}
