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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_questions_and_writes_the_reply() {
        let item = json!({
            "type": "agentMessage",
            "questions": [
                { "title": "Which color?", "options": ["Red", "Blue"] },
                { "title": "Project name?", "options": null },
                { "title": " " },
            ],
        });
        let questions = asked(&item);
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].options[1].label, "Blue");
        assert!(questions[1].options.is_empty());
        assert!(asked(&json!({ "type": "agentMessage", "questions": null })).is_empty());

        let call = call(&questions);
        assert_eq!(call.title, "Which color?");
        assert_eq!(call.input["questions"][0]["options"][0]["label"], "Red");
        assert_eq!(call.input["questions"][1]["options"], json!([]));

        let both = json!({ "Which color?": "Blue", "Project name?": "Kune" });
        assert_eq!(
            reply(&questions, &both).as_deref(),
            Some("Which color?\nBlue\n\nProject name?\nKune")
        );
        let one = json!({ "Project name?": "Kune" });
        assert_eq!(
            reply(&questions, &one).as_deref(),
            Some("Project name?\nKune")
        );
        assert_eq!(reply(&questions, &json!({})), None);
        assert_eq!(
            reply(&questions[..1], &json!({ "Which color?": "Red" })).as_deref(),
            Some("Red")
        );
    }
}
