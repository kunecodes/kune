use gpui::{
    App, AppContext, Context, Entity, Focusable, InteractiveElement, ParentElement, SharedString,
    Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use protocol::{Approval, ApprovalDecision, ApprovalId, Secret, ThreadId};
use ui::{
    Button, ButtonSize, ButtonVariant, Color, IconName, InputSize, ShelfItem, Text, TextInput,
    TextInputEvent, TextSize,
};

use crate::ThreadView;

// The key, token or password an approval asks for, being typed.
pub(crate) struct SecretForm {
    pub approval_id: ApprovalId,
    input: Entity<TextInput>,
    _typing: Subscription,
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
        let _typing = cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
            TextInputEvent::Changed => cx.notify(),
            TextInputEvent::Submitted => this.save_secret(cx),
            _ => {}
        });
        Self {
            approval_id: approval.id,
            input,
            _typing,
        }
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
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
            .action(
                Button::new("secret-decline")
                    .label("Decline")
                    .size(ButtonSize::Medium)
                    .variant(ButtonVariant::Ghost)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.answer(thread_id, id, ApprovalDecision::Deny, Vec::new(), cx)
                    })),
            )
            .action(
                Button::new("secret-save")
                    .label("Save")
                    .size(ButtonSize::Medium)
                    .variant(ButtonVariant::Accent)
                    .disabled(busy || empty)
                    .on_click(cx.listener(|this, _, _, cx| this.save_secret(cx))),
            )
    }
}
