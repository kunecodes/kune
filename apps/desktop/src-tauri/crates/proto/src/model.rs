use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    // Lowest first; empty when the model has no effort setting.
    pub efforts: Vec<String>,
    // What the agent runs when the thread picks no model.
    pub default: bool,
    pub fast: bool,
}

// What a thread runs on. `None` leaves the choice to the agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub fast: bool,
}
