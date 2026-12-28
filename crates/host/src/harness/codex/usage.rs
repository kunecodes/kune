use protocol::{Timestamp, UsageLimit};
use serde_json::{Value, json};

use super::cli::Probe;

// The limit for Codex as a whole; others are for one model.
const MAIN_LIMIT: &str = "codex";

pub(super) async fn read(probe: &mut Probe) -> Result<Vec<UsageLimit>, String> {
    let result = probe.request("account/rateLimits/read", json!(null)).await;
    result.map(|result| parse(&result))
}

// `rateLimits` is only the main one, from before there were others.
fn parse(result: &Value) -> Vec<UsageLimit> {
    let mut limits: Vec<UsageLimit> = match result["rateLimitsByLimitId"].as_object() {
        Some(by_id) if !by_id.is_empty() => by_id.values().flat_map(windows).collect(),
        _ => windows(&result["rateLimits"]).collect(),
    };
    limits.sort_by(|a, b| (&a.scope, a.window_minutes).cmp(&(&b.scope, b.window_minutes)));
    limits
}

// Which windows there are, and which is `primary`, depends on the plan.
fn windows(snapshot: &Value) -> impl Iterator<Item = UsageLimit> {
    let id = snapshot["limitId"].as_str().unwrap_or(MAIN_LIMIT);
    let scope = (id != MAIN_LIMIT).then(|| snapshot["limitName"].as_str().unwrap_or(id));
    ["primary", "secondary"].into_iter().filter_map(move |key| {
        let window = &snapshot[key];
        let used = window["usedPercent"].as_u64()?.min(100) as u32;
        let minutes = (window["windowDurationMins"].as_u64()).and_then(|m| u32::try_from(m).ok());
        Some(UsageLimit {
            id: match minutes {
                Some(minutes) => format!("{id}:{minutes}"),
                None => format!("{id}:{key}"),
            },
            used: used * 10,
            window_minutes: minutes,
            scope: scope.map(str::to_owned),
            resets_at: window["resetsAt"].as_i64().map(|at| Timestamp(at * 1000)),
            forecast: None,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(id: &str, used: u32, minutes: u32, scope: Option<&str>) -> UsageLimit {
        UsageLimit {
            id: id.into(),
            used,
            window_minutes: Some(minutes),
            scope: scope.map(Into::into),
            resets_at: Some(Timestamp(1_798_325_457_000)),
            forecast: None,
        }
    }

    #[test]
    fn reads_every_limit_with_its_windows() {
        let window = |used: u32, minutes: u32| json!({ "usedPercent": used, "windowDurationMins": minutes, "resetsAt": 1798325457 });
        let main = json!({
            "limitId": "codex", "limitName": null,
            "primary": window(2, 10_080), "secondary": window(31, 300),
        });
        let spark = json!({
            "limitId": "codex_spark", "limitName": "Spark",
            "primary": window(50, 300), "secondary": null,
        });
        let result = json!({
            "rateLimits": main,
            "rateLimitsByLimitId": { "codex_spark": spark, "codex": main },
        });
        assert_eq!(
            parse(&result),
            [
                limit("codex:300", 310, 300, None),
                limit("codex:10080", 20, 10_080, None),
                limit("codex_spark:300", 500, 300, Some("Spark")),
            ]
        );
        let old = json!({ "rateLimits": main, "rateLimitsByLimitId": null });
        assert_eq!(parse(&old).len(), 2);
        let none = json!({ "rateLimits": { "primary": null, "secondary": null } });
        assert_eq!(parse(&none), []);
    }

    #[tokio::test]
    #[ignore = "asks this machine's codex"]
    async fn the_real_cli_answers() {
        let binary = which::which("codex").expect("codex on PATH");
        let mut probe = Probe::start(&binary).await.unwrap();
        assert!(!read(&mut probe).await.unwrap().is_empty());
    }
}
