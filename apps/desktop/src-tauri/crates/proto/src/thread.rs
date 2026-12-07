use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ModelChoice, PermissionMode};

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub id: String,
    pub project_path: String,
    pub harness: String,
    pub title: Option<String>,
    pub created_at: i64,
    pub last_seq: u64,
    pub last_at: i64,
    pub pinned: bool,
    pub archived: bool,
    pub choice: ModelChoice,
    pub permission_mode: PermissionMode,
}
