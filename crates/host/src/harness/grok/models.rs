use protocol::{Effort, ModelInfo};
use serde_json::Value;

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Catalog {
    pub(super) models: Vec<ModelInfo>,
    pub(super) default: Option<String>,
}

impl Catalog {
    // From `models/list`, or the `models` a session opens with. Only xAI's own: the CLI also
    // offers other companies' models, which are billed by the token on top of the plan.
    pub(super) fn parse(listed: &Value) -> Self {
        let models: Vec<ModelInfo> = entries(listed).filter_map(model).collect();
        let default = (listed["currentModelId"].as_str())
            .filter(|current| models.iter().any(|model| model.id == *current))
            .map(str::to_owned)
            .or_else(|| models.first().map(|model| model.id.clone()));
        Self { models, default }
    }
}

fn entries(listed: &Value) -> impl Iterator<Item = &Value> {
    listed["availableModels"].as_array().into_iter().flatten()
}

pub(super) fn in_plan(id: &str) -> bool {
    id.starts_with("grok-") || id.starts_with("composer-")
}

// How a session's model may be set up.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Offer {
    pub(super) efforts: Vec<String>,
    pub(super) fast: bool,
    pub(super) window: Option<u64>,
}

pub(super) fn offer(listed: &Value, id: &str) -> Offer {
    let Some(entry) = entries(listed).find(|entry| entry["modelId"] == id) else {
        return Offer::default();
    };
    Offer {
        efforts: efforts(entry).map(str::to_owned).collect(),
        fast: has_fast(entry),
        window: entry["_meta"]["totalContextTokens"].as_u64(),
    }
}

fn efforts(entry: &Value) -> impl Iterator<Item = &str> {
    let meta = &entry["_meta"];
    (meta["reasoningEfforts"].as_array().into_iter().flatten())
        .filter(|_| meta["supportsReasoningEffort"] == true)
        .filter_map(|effort| effort["value"].as_str())
}

fn has_fast(entry: &Value) -> bool {
    let options = entry["_meta"]["modelOptions"].as_array();
    (options.into_iter().flatten()).any(|option| option["id"] == "fast")
}

fn model(entry: &Value) -> Option<ModelInfo> {
    let id = entry["modelId"].as_str().filter(|id| in_plan(id))?;
    let text = |key: &str| {
        (entry[key].as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let mut levels: Vec<Effort> = efforts(entry).filter_map(effort_from).collect();
    levels.sort();
    levels.dedup();
    let default_effort = (entry["_meta"]["reasoningEfforts"].as_array().into_iter())
        .flatten()
        .find(|effort| effort["default"] == true)
        .and_then(|effort| effort["value"].as_str())
        .and_then(effort_from)
        .filter(|effort| levels.contains(effort));
    Some(ModelInfo {
        id: id.to_owned(),
        label: text("name").unwrap_or_else(|| id.to_owned()),
        description: text("description"),
        efforts: levels,
        fast_mode: has_fast(entry),
        default_effort,
    })
}

fn effort_from(value: &str) -> Option<Effort> {
    Some(match value {
        "low" => Effort::Low,
        "medium" => Effort::Medium,
        "high" => Effort::High,
        "xhigh" => Effort::XHigh,
        "max" => Effort::Max,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded() -> Value {
        let line = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/grok/plain.jsonl"
        ));
        let opened = (line.lines())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|line| line["result"]["models"].is_object())
            .unwrap();
        opened["result"]["models"].clone()
    }

    #[test]
    fn lists_only_the_models_in_the_plan() {
        let catalog = Catalog::parse(&recorded());
        assert_eq!(catalog.default.as_deref(), Some("grok-4.7"));
        let names: Vec<(&str, &str)> = (catalog.models.iter())
            .map(|model| (model.id.as_str(), model.label.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("grok-4.7", "Grok 4.7"),
                ("grok-4.6", "Grok 4.6"),
                ("composer-2.5", "Composer 2.5"),
                ("grok-4.5", "Grok 4.5"),
            ]
        );
        let grok = &catalog.models[0];
        assert_eq!(
            grok.efforts,
            [Effort::Low, Effort::Medium, Effort::High, Effort::XHigh]
        );
        assert_eq!(grok.default_effort, Some(Effort::High));
        assert!(grok.fast_mode);
        assert_eq!(catalog.models[2].efforts, []);
        assert_eq!(Catalog::parse(&Value::Null), Catalog::default());
    }

    #[test]
    fn says_how_a_model_may_be_set_up() {
        let listed = recorded();
        let composer = offer(&listed, "composer-2.5");
        assert_eq!(composer.efforts, [] as [String; 0]);
        assert!(composer.fast);
        assert_eq!(composer.window, Some(200_000));
        assert_eq!(
            offer(&listed, "grok-4.5").efforts,
            ["low", "medium", "high"]
        );
        assert_eq!(offer(&listed, "gone"), Offer::default());
    }
}
