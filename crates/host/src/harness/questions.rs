use protocol::Question;
use serde_json::{Value, json};

// Keyed by question, as Claude Code takes them and the timeline shows them; several picks
// joined as Claude joins them. Unanswered questions are left out.
pub(super) fn answer_map(questions: &[Question], answers: Vec<Vec<String>>) -> Value {
    let map: serde_json::Map<String, Value> = (questions.iter())
        .zip(answers)
        .filter_map(|(question, picked)| {
            let picked: Vec<String> = (picked.into_iter())
                .map(|answer| answer.trim().to_owned())
                .filter(|answer| !answer.is_empty())
                .collect();
            (!picked.is_empty()).then(|| (question.question.clone(), json!(picked.join(", "))))
        })
        .collect();
    Value::Object(map)
}
