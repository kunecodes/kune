use client::ClientError;
use gpui::{
    App, AppContext, Context, Entity, Focusable, InteractiveElement, ParentElement, SharedString,
    Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use protocol::{Approval, ApprovalDecision, ApprovalId, ErrorCode, Secret, ThreadId, secret_name};
use ui::{
    Button, ButtonSize, ButtonVariant, Color, IconName, InputSize, ShelfItem, Text, TextInput,
    TextInputEvent, TextSize,
};

use crate::ThreadView;

pub(crate) const SECRET_ICON: IconName = IconName::Key;

// The key, token or password an approval asks for, being typed.
pub(crate) struct SecretForm {
    pub approval_id: ApprovalId,
    input: Entity<TextInput>,
    // What the project would keep it as.
    name: Entity<TextInput>,
    // Asked for once it's to be kept: with the names the project has by then.
    naming: Option<Vec<String>>,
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
                .placeholder(placeholder)
        });
        let name = cx.new(|cx| {
            TextInput::new(window, cx)
                .size(InputSize::Medium)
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
            naming: None,
            _typing,
        }
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        [&self.input, &self.name]
            .iter()
            .any(|input| input.focus_handle(cx).is_focused(window))
    }

    pub fn is_naming(&self) -> bool {
        self.naming.is_some()
    }

    pub fn name(&self, cx: &App) -> Option<String> {
        secret_name(self.name.read(cx).value())
    }

    pub fn set_naming(&mut self, saved: Option<Vec<String>>, window: &mut Window, cx: &mut App) {
        self.naming = saved;
        let input = match self.is_naming() {
            true => self.name.clone(),
            false => self.input.clone(),
        };
        window.focus(&input.focus_handle(cx), cx);
        if self.is_naming() {
            input.update(cx, |input, cx| input.select_all_text(cx));
        }
    }

    // Trimmed: a pasted value often brings its line break along. `None` while it's empty.
    pub fn value(&self, cx: &App) -> Option<Secret> {
        let value = self.input.read(cx).value().trim();
        (!value.is_empty()).then(|| Secret(value.to_owned()))
    }

    pub fn card(
        &self,
        thread_id: ThreadId,
        approval: Approval,
        from: Option<SharedString>,
        count: usize,
        busy: bool,
        cx: &mut Context<ThreadView>,
    ) -> ShelfItem {
        let id = approval.id;
        let empty = self.value(cx).is_none();
        let name = self.name(cx);
        let nameless = name.is_none();
        let button = |id: &'static str, label: &'static str, variant| {
            Button::new(id)
                .label(label)
                .size(ButtonSize::Medium)
                .variant(variant)
        };
        ShelfItem::new(IconName::Key, approval.title)
            .icon_color(Color::Accent)
            .when(count > 1, |this| {
                this.end(
                    Text::new(format!("1 of {count}"))
                        .size(TextSize::XSmall)
                        .color(Color::Muted),
                )
            })
            .children(from.map(|from| {
                Text::new(format!("From {from}"))
                    .size(TextSize::Small)
                    .color(Color::Muted)
                    .truncate(true)
            }))
            .children(
                (approval.detail)
                    .map(|reason| Text::new(reason).size(TextSize::Small).color(Color::Muted)),
            )
            .child(
                div()
                    .debug_selector(|| "secret-field".into())
                    .pt(px(2.))
                    .child(self.input.clone()),
            )
            .when_some(self.naming.as_ref(), |this, saved| {
                let note = (name.and_then(|name| replaces_note(saved, &name)))
                    .unwrap_or_else(|| "Mention it with @ in any of the project’s chats".into());
                this.child(
                    div()
                        .debug_selector(|| "secret-name".into())
                        .child(self.name.clone()),
                )
                .child(Text::new(note).size(TextSize::Small).color(Color::Muted))
            })
            .map(|this| match self.is_naming() {
                false => this
                    .action(
                        button("secret-decline", "Decline", ButtonVariant::Ghost)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.answer(thread_id, id, ApprovalDecision::Deny, Vec::new(), cx)
                            })),
                    )
                    .action(
                        div().debug_selector(|| "secret-keep".into()).child(
                            button("secret-keep", "Save to project", ButtonVariant::Outline)
                                .disabled(busy || empty)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.name_secret(true, window, cx)
                                })),
                        ),
                    )
                    .action(
                        button("secret-use", "Use for session", ButtonVariant::Accent)
                            .disabled(busy || empty)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_secret(cx))),
                    ),
                true => this
                    .action(
                        button("secret-back", "Back", ButtonVariant::Ghost)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.name_secret(false, window, cx)
                            })),
                    )
                    .action(
                        button("secret-save", "Save to project", ButtonVariant::Accent)
                            .disabled(busy || empty || nameless)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_secret(cx))),
                    ),
            })
    }
}
