use serde::{Deserialize, Serialize};
use ts_rs::TS;

// What's known about an agent CLI on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HarnessInfo {
    pub id: String,
    // Where the CLI was found; `None` when it isn't installed.
    pub path: Option<String>,
    pub version: Option<String>,
    // Newest release on the CLI's update channel; `None` when it couldn't be checked.
    pub latest: Option<String>,
    pub update_available: bool,
    // Whether the CLI can update itself.
    pub updatable: bool,
}
