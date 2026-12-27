use std::collections::BTreeSet;

use gpui::{
    App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Stateful, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use protocol::{Approval, ApprovalId, Question};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Checkbox, CheckboxSize, Color, IconName, InputSize,
    ShelfCard, Text, TextInput, TextInputEvent, TextSize,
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
                let alone = question.options.is_empty();
                let input = cx.new(|cx| {
                    let input = TextInput::new(window, cx).size(InputSize::Medium);
                    match alone {
                        true => input.placeholder("Your answer"),
                        // As the last of the options.
                        false => (input.bordered(false).padding_x(px(0.)).filled(false))
                            .placeholder("Something else"),
                    }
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

    pub fn card(&self, busy: bool, cx: &mut Context<ThreadView>) -> ShelfCard {
        let step = self.step;
        let question = &self.questions[step];
        let count = self.questions.len();
        let multi_select = question.multi_select;
        let options: Vec<_> = (question.options.iter().enumerate())
            .map(|(ix, option)| {
                let picked = self.picks[step].contains(&ix);
                let label = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(Text::new(option.label.clone()))
                    .children((option.description.clone()).map(|description| {
                        div().line_height(px(16.)).child(
                            Text::new(description)
                                .size(TextSize::Small)
                                .color(Color::Muted),
                        )
                    }));
                option_row(ix, picked, multi_select, busy, cx)
                    .when(!busy, |row| {
                        row.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.pick_option(ix, cx)))
                    })
                    .child(label)
            })
            .collect();
        let other = self.others[step].clone();
        let answers = match options.is_empty() {
            true => div().pt(px(6.)).child(other),
            false => {
                let written = !self.other(step, cx).is_empty();
                let input = other.focus_handle(cx);
                let row = option_row(options.len(), written, multi_select, busy, cx)
                    .debug_selector(|| "question-other".into())
                    .cursor_text()
                    .on_click(move |_, window, cx| window.focus(&input, cx))
                    .child(
                        // As tall as an option's text: the input is taller, and would sit lower.
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(20.))
                            .flex()
                            .items_center()
                            .child(div().w_full().child(other)),
                    );
                div()
                    .pt(px(7.))
                    .pb(px(3.))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .children(options)
                    .child(row)
            }
        };
        let answered = self.answered(cx);
        let next = match self.is_last() {
            true => "Submit",
            false => "Next",
        };
        let button = |id: &'static str, label: &'static str, variant| {
            Button::new(id)
                .debug_selector(move || id.into())
                .label(label)
                .size(ButtonSize::Small)
                .variant(variant)
        };
        ShelfCard::new(IconName::Question, question.question.clone())
            .when(count > 1, |card| {
                card.note(format!("{} of {count}", step + 1))
            })
            .child(answers)
            .action(
                button("question-skip", "Skip", ButtonVariant::Ghost)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.skip_questions(cx))),
            )
            .when(step > 0, |card| {
                card.action(
                    button("question-back", "Back", ButtonVariant::Ghost)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.previous_question(cx))),
                )
            })
            .action(
                button("question-next", next, ButtonVariant::Accent)
                    .disabled(busy || !answered)
                    .on_click(cx.listener(|this, _, window, cx| this.next_question(window, cx))),
            )
    }
}

fn option_row(ix: usize, picked: bool, multi_select: bool, busy: bool, cx: &App) -> Stateful<Div> {
    let colors = &cx.theme().colors;
    let hover = colors.hover;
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
        .debug_selector(move || format!("question-option-{ix}"))
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(10.))
        .py(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(match picked {
            true => colors.accent.opacity(0.55),
            false => colors.border,
        })
        .when(picked, |row| row.bg(colors.surface))
        .when(!busy, |row| row.hover(move |style| style.bg(hover)))
        .child(div().pt(px(3.)).child(mark))
}
