use std::collections::BTreeSet;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use protocol::{Approval, ApprovalId, Question};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Checkbox, CheckboxSize, Color, IconName, InputSize,
    ShelfItem, Text, TextInput, TextInputEvent, TextSize,
};

use crate::ThreadView;

// The answers being given to an approval's questions, one question at a time. Each question
// takes picked options, the user's own words, or both when it allows several.
pub(crate) struct QuestionForm {
    pub approval_id: ApprovalId,
    questions: Vec<Question>,
    pub step: usize,
    picks: Vec<BTreeSet<usize>>,
    others: Vec<Entity<TextInput>>,
    _subscriptions: Vec<Subscription>,
}

impl QuestionForm {
    pub fn new(approval: &Approval, window: &mut Window, cx: &mut Context<ThreadView>) -> Self {
        let questions = approval.questions.clone();
        let mut _subscriptions = Vec::new();
        let others = (questions.iter().enumerate())
            .map(|(ix, question)| {
                let placeholder = match question.options.is_empty() {
                    true => "Your answer",
                    false => "Something else…",
                };
                let input = cx.new(|cx| {
                    TextInput::new(window, cx)
                        .size(InputSize::Medium)
                        .placeholder(placeholder)
                });
                _subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this, _, event, window, cx| match event {
                        TextInputEvent::Changed => this.typed_answer(ix, cx),
                        TextInputEvent::Submitted => this.next_question(window, cx),
                        _ => {}
                    },
                ));
                input
            })
            .collect();
        Self {
            approval_id: approval.id,
            picks: vec![BTreeSet::new(); questions.len()],
            questions,
            step: 0,
            others,
            _subscriptions,
        }
    }

    fn other(&self, ix: usize, cx: &App) -> String {
        self.others[ix].read(cx).value().trim().to_owned()
    }

    fn answer(&self, ix: usize, cx: &App) -> Vec<String> {
        let question = &self.questions[ix];
        let mut answer: Vec<String> = (self.picks[ix].iter())
            .filter_map(|&option| question.options.get(option))
            .map(|option| option.label.clone())
            .collect();
        let other = self.other(ix, cx);
        if !other.is_empty() {
            answer.push(other);
        }
        answer
    }

    pub fn answers(&self, cx: &App) -> Vec<Vec<String>> {
        (0..self.questions.len())
            .map(|ix| self.answer(ix, cx))
            .collect()
    }

    pub fn answered(&self, cx: &App) -> bool {
        !self.answer(self.step, cx).is_empty()
    }

    pub fn is_last(&self) -> bool {
        self.step + 1 >= self.questions.len()
    }

    pub fn step(&mut self, forward: bool) {
        self.step = match forward {
            true => (self.step + 1).min(self.questions.len().saturating_sub(1)),
            false => self.step.saturating_sub(1),
        };
    }

    // One pick replaces another, and the user's own words, unless several are allowed.
    pub fn pick(&mut self, option: usize, cx: &mut App) {
        let step = self.step;
        let picks = &mut self.picks[step];
        if self.questions[step].multi_select {
            if !picks.remove(&option) {
                picks.insert(option);
            }
            return;
        }
        picks.clear();
        picks.insert(option);
        self.others[step].update(cx, |input, cx| input.set_text("", cx));
    }

    pub fn typed(&mut self, ix: usize, cx: &App) {
        if !self.questions[ix].multi_select && !self.other(ix, cx).is_empty() {
            self.picks[ix].clear();
        }
    }

    pub fn card(&self, busy: bool, cx: &mut Context<ThreadView>) -> ShelfItem {
        let step = self.step;
        let question = &self.questions[step];
        let count = self.questions.len();
        let title = (question.header.clone()).unwrap_or_else(|| "Question".to_owned());
        let options: Vec<_> = (question.options.iter().enumerate())
            .map(|(ix, option)| {
                let picked = self.picks[step].contains(&ix);
                option_row(
                    ix,
                    &option.label,
                    option.description.as_deref(),
                    picked,
                    question.multi_select,
                    busy,
                    cx,
                )
            })
            .collect();
        let answered = self.answered(cx);
        let next = match self.is_last() {
            true => "Submit",
            false => "Next",
        };
        ShelfItem::new(IconName::Question, title)
            .icon_color(Color::Accent)
            .when(count > 1, |this| {
                this.end(
                    Text::new(format!("{} of {count}", step + 1))
                        .size(TextSize::XSmall)
                        .color(Color::Muted),
                )
            })
            .child(Text::new(question.question.clone()).size(TextSize::Small))
            .child(
                div()
                    .ml(px(-8.))
                    .pt(px(2.))
                    .flex()
                    .flex_col()
                    .children(options),
            )
            .child(div().pt(px(2.)).child(self.others[step].clone()))
            .action(
                Button::new("question-skip")
                    .label("Skip")
                    .size(ButtonSize::Medium)
                    .variant(ButtonVariant::Ghost)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.skip_questions(cx))),
            )
            .when(step > 0, |this| {
                this.action(
                    Button::new("question-back")
                        .label("Back")
                        .size(ButtonSize::Medium)
                        .variant(ButtonVariant::Outline)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.previous_question(cx))),
                )
            })
            .action(
                Button::new("question-next")
                    .label(next)
                    .size(ButtonSize::Medium)
                    .variant(ButtonVariant::Accent)
                    .disabled(busy || !answered)
                    .on_click(cx.listener(|this, _, window, cx| this.next_question(window, cx))),
            )
    }
}

fn option_row(
    ix: usize,
    label: &str,
    description: Option<&str>,
    picked: bool,
    multi_select: bool,
    busy: bool,
    cx: &mut Context<ThreadView>,
) -> AnyElement {
    let colors = cx.theme().colors.clone();
    let mark = match multi_select {
        true => Checkbox::new(("question-check", ix))
            .checked(picked)
            .size(CheckboxSize::Small)
            .into_any_element(),
        false => div()
            .flex_none()
            .size(px(14.))
            .rounded_full()
            .border_1()
            .border_color(match picked {
                true => colors.accent,
                false => colors.muted.opacity(0.5),
            })
            .flex()
            .items_center()
            .justify_center()
            .when(picked, |this| {
                this.child(div().size(px(6.)).rounded_full().bg(colors.accent))
            })
            .into_any_element(),
    };
    div()
        .id(("question-option", ix))
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(8.))
        .when(picked, |this| this.bg(colors.hover))
        .when(!busy, |this| {
            this.cursor_pointer()
                .hover(|style| style.bg(colors.hover))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_option(ix, cx)))
        })
        .child(div().pt(px(3.)).child(mark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    Text::new(label.to_owned())
                        .size(TextSize::Small)
                        .weight(FontWeight::MEDIUM),
                )
                .children(description.map(|description| {
                    Text::new(description.to_owned())
                        .size(TextSize::XSmall)
                        .color(Color::Muted)
                })),
        )
        .into_any_element()
}
