use std::path::Path;

use protocol::{Timestamp, UsageLimit};
use serde_json::Value;

use super::cli;
use crate::harness::HarnessError;

const HOUR: u32 = 60;
const DAY: u32 = 24 * HOUR;

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct PlanUsage {
    pub(super) plan: Option<String>,
    pub(super) limits: Vec<UsageLimit>,
}

pub(super) async fn read(binary: &Path) -> Result<PlanUsage, HarnessError> {
    let answer = cli::read_json(binary, &["usage", "--json"]).await?;
    Ok(parse(&answer))
}

// One limit for the whole plan. What's paid on top of it has none.
fn parse(answer: &Value) -> PlanUsage {
    let plan = (answer["plan"].as_str())
        .filter(|plan| !plan.is_empty())
        .map(str::to_owned);
    let limit = answer["usedPercent"].as_f64().map(|used| {
        let period = answer["period"].as_str();
        UsageLimit {
            id: format!("grok:{}", period.unwrap_or("plan")),
            used: (used.clamp(0., 100.) * 10.).round() as u32,
            window_minutes: match period {
                Some("daily") => Some(DAY),
                Some("weekly") => Some(7 * DAY),
                Some("monthly") => Some(30 * DAY),
                _ => None,
            },
            scope: None,
            resets_at: resets_at(&answer["resetsAt"]),
            forecast: None,
        }
    });
    PlanUsage {
        plan,
        limits: limit.into_iter().collect(),
    }
}

fn resets_at(value: &Value) -> Option<Timestamp> {
    let at: jiff::Timestamp = value.as_str()?.parse().ok()?;
    Some(Timestamp(at.as_millisecond()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_the_plans_limit() {
        let answer = json!({
            "status": "ok",
            "plan": "Premium",
            "period": "weekly",
            "usedPercent": 12.34,
            "resetsAt": "2027-01-01T00:00:00Z",
            "payAsYouGo": { "enabled": true },
        });
        let usage = parse(&answer);
        assert_eq!(usage.plan.as_deref(), Some("Premium"));
        assert_eq!(
            usage.limits,
            [UsageLimit {
                id: "grok:weekly".into(),
                used: 123,
                window_minutes: Some(10_080),
                scope: None,
                resets_at: Some(Timestamp(1_798_761_600_000)),
                forecast: None,
            }]
        );
        assert_eq!(parse(&json!({ "status": "none" })), PlanUsage::default());
    }

    #[tokio::test]
    #[ignore = "asks this machine's grok"]
    async fn the_real_cli_answers() {
        let binary = which::which("grok").expect("grok on PATH");
        let usage = read(&binary).await.unwrap();
        assert!(!usage.limits.is_empty());
        assert!(usage.limits[0].resets_at.is_some());
    }
}
