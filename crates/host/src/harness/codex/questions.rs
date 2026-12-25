use protocol::{Question, QuestionOption, ToolCall, ToolKind};
use serde_json::{Value, json};

// Codex asks in an agent message with `questions` (`delivery: "async"`). Its turn doesn't wait
// for them: an answer goes into the turn while it runs, else starts the next one.
pub(super) fn asked(item: &Value) -> Vec<Question> {
    (item["questions"].as_array().into_iter().flatten())
        .filter_map(|asked| {
            let title = asked["title"].as_str()?.trim();
            let options = (asked["options"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .filter(|label| !label.trim().is_empty())
                .map(|label| QuestionOption {
                    label: label.to_owned(),
                    description: None,
                })
                .collect();
            (!title.is_empty()).then(|| Question {
                question: title.to_owned(),
                header: None,
                options,
                multi_select: false,
            })
        })
        .collect()
}

// Shaped like Claude Code's `AskUserQuestion`, which the timeline shows with its answers.
pub(super) fn call(questions: &[Question]) -> ToolCall {
    let asked: Vec<Value> = (questions.iter())
        .map(|question| {
            let options: Vec<Value> = (question.options.iter())
                .map(|option| json!({ "label": option.label }))
                .collect();
            json!({ "question": question.question, "options": options })
        })
        .collect();
    ToolCall {
        name: "questions".into(),
        title: (questions.first())
            .map(|question| question.question.clone())
            .unwrap_or_default(),
        tool: ToolKind::Question,
        input: json!({ "questions": asked }),
        output: None,
    }
}

// What Codex gets from `answers` (keyed by question): a lone question's answer as it is, else
// each answered question followed by its answer. `None` if nothing was answered.
pub(super) fn reply(questions: &[Question], answers: &Value) -> Option<String> {
    let answered: Vec<(&str, &str)> = (questions.iter())
        .filter_map(|question| {
            let answer = answers.get(&question.question)?.as_str()?;
            Some((question.question.as_str(), answer))
        })
        .collect();
    match answered.as_slice() {
        [] => None,
        [(_, answer)] if questions.len() == 1 => Some((*answer).to_owned()),
        _ => Some(
            (answered.iter())
                .map(|(question, answer)| format!("{question}\n{answer}"))
                .collect::<Vec<_>>()
                .join("\n\n"),
        ),
    }
}
