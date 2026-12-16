use protocol::{Effort, ModelInfo};
use serde_json::Value;

// The models `model/list` offers this account, in its order, and its default.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Catalog {
    pub(super) models: Vec<ModelInfo>,
    pub(super) default: Option<String>,
}

impl Catalog {
    pub(super) fn parse(pages: &[Value]) -> Self {
        let mut catalog = Catalog::default();
        let entries = (pages.iter()).flat_map(|page| page["data"].as_array().into_iter().flatten());
        for entry in entries {
            if entry["hidden"].as_bool() == Some(true) {
                continue;
            }
            let Some(model) = model(entry) else {
                continue;
            };
            if entry["isDefault"].as_bool() == Some(true) && catalog.default.is_none() {
                catalog.default = Some(model.id.clone());
            }
            catalog.models.push(model);
        }
        catalog
    }
}

fn model(entry: &Value) -> Option<ModelInfo> {
    let id = (entry["model"].as_str())
        .or(entry["id"].as_str())
        .filter(|id| !id.is_empty())?;
    let text = |key: &str| {
        (entry[key].as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    // Lowest first; efforts Kune has no level for (`ultra`, `persistent`) are left out.
    let mut efforts: Vec<Effort> = (entry["supportedReasoningEfforts"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|effort| effort["reasoningEffort"].as_str().and_then(effort_from))
        .collect();
    efforts.sort();
    efforts.dedup();
    let speeds = entry["additionalSpeedTiers"].as_array();
    Some(ModelInfo {
        id: id.to_owned(),
        label: short_label(&text("displayName").unwrap_or_else(|| id.to_owned())),
        description: text("description"),
        default_effort: entry["defaultReasoningEffort"]
            .as_str()
            .and_then(effort_from),
        efforts,
        fast_mode: (speeds.into_iter().flatten()).any(|speed| speed == "fast"),
    })
}

// "GPT-6.3-Astra" or "gpt-6-luna" → "6.3 Astra", "6 Luna": the picker already shows OpenAI's mark.
fn short_label(name: &str) -> String {
    let rest = match name.get(..4) {
        Some(prefix)
            if prefix.eq_ignore_ascii_case("gpt-") || prefix.eq_ignore_ascii_case("gpt ") =>
        {
            &name[4..]
        }
        _ => return name.to_owned(),
    };
    let words: Vec<String> = (rest.split(['-', ' ']))
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect();
    if words.is_empty() {
        return name.to_owned();
    }
    words.join(" ")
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
    use serde_json::json;

    use super::*;

    fn efforts(names: &[&str]) -> Value {
        names
            .iter()
            .map(|name| json!({ "reasoningEffort": name, "description": "" }))
            .collect()
    }

    #[test]
    fn reads_the_models() {
        let first = json!({
            "data": [
                {
                    "id": "gpt-6.3-astra",
                    "model": "gpt-6.3-astra",
                    "displayName": "GPT-6.3-Astra",
                    "description": "Our most capable and intuitive model.",
                    "hidden": false,
                    "supportedReasoningEfforts": efforts(&["low", "medium", "high", "xhigh", "max", "ultra", "persistent"]),
                    "defaultReasoningEffort": "medium",
                    "additionalSpeedTiers": ["fast"],
                    "isDefault": true,
                },
                {
                    "id": "secret",
                    "model": "secret",
                    "displayName": "Secret",
                    "hidden": true,
                    "isDefault": false,
                },
            ],
            "nextCursor": "next",
        });
        let second = json!({
            "data": [{
                "id": "gpt-6-luna",
                "model": "gpt-6-luna",
                "displayName": "",
                "supportedReasoningEfforts": efforts(&["max", "low"]),
                "defaultReasoningEffort": "ultra",
                "additionalSpeedTiers": [],
                "isDefault": false,
            }],
            "nextCursor": null,
        });
        let catalog = Catalog::parse(&[first, second]);
        assert_eq!(catalog.default.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(
            catalog.models,
            [
                ModelInfo {
                    id: "gpt-6.3-astra".into(),
                    label: "6.3 Astra".into(),
                    description: Some("Our most capable and intuitive model.".into()),
                    efforts: vec![
                        Effort::Low,
                        Effort::Medium,
                        Effort::High,
                        Effort::XHigh,
                        Effort::Max
                    ],
                    fast_mode: true,
                    default_effort: Some(Effort::Medium),
                },
                ModelInfo {
                    id: "gpt-6-luna".into(),
                    label: "6 Luna".into(),
                    description: None,
                    efforts: vec![Effort::Low, Effort::Max],
                    fast_mode: false,
                    default_effort: None,
                },
            ]
        );
        assert_eq!(Catalog::parse(&[json!({})]), Catalog::default());
    }

    #[test]
    fn shortens_gpt_labels() {
        assert_eq!(short_label("GPT-6.1 Terra"), "6.1 Terra");
        assert_eq!(short_label("GPT-6-Sol"), "6 Sol");
        assert_eq!(short_label("GPT-"), "GPT-");
        assert_eq!(short_label("o4-mini"), "o4-mini");
    }
}
