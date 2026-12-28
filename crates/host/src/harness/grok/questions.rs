use protocol::{Question, QuestionOption};
use serde_json::{Map, Value, json};

pub(super) fn asked(params: &Value) -> Vec<Question> {
    let text = |value: &Value| {
        (value.as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    (params["questions"].as_array().into_iter().flatten())
        .filter_map(|asked| {
            let options = (asked["options"].as_array().into_iter().flatten())
                .filter_map(|option| {
                    Some(QuestionOption {
                        label: text(&option["label"])?,
                        description: text(&option["description"]),
                    })
                })
                .collect();
            Some(Question {
                question: text(&asked["question"])?,
                header: text(&asked["header"]),
                options,
                multi_select: asked["multiSelect"] == true,
            })
        })
        .collect()
}

// The picks by question, as Grok wants them; unanswered questions are left out. `None` answers
// skip them all, after which Grok goes on.
pub(super) fn response(questions: &[Question], answers: Option<Vec<Vec<String>>>) -> Value {
    let Some(answers) = answers else {
        return json!({ "outcome": "cancelled" });
    };
    let answers: Map<String, Value> = (questions.iter().zip(answers))
        .filter_map(|(question, picked)| {
            let picked: Vec<String> = (picked.into_iter())
                .map(|answer| answer.trim().to_owned())
                .filter(|answer| !answer.is_empty())
                .collect();
            (!picked.is_empty()).then(|| (question.question.clone(), json!(picked)))
        })
        .collect();
    match answers.is_empty() {
        true => json!({ "outcome": "cancelled" }),
        false => json!({ "outcome": "accepted", "answers": answers }),
    }
}
