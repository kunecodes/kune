use std::{path::Path, process::Stdio, time::Duration};

use protocol::{Timestamp, UsageLimit};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::cli;
use crate::harness::HarnessError;

const TIMEOUT: Duration = Duration::from_secs(20);
const EXIT_TIMEOUT: Duration = Duration::from_secs(2);

// A session that never gets a message, so it costs nothing. The user's hooks and MCP servers
// stay out of it.
const ARGS: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--tools",
    "",
    "--strict-mcp-config",
    "--no-session-persistence",
    "--settings",
    r#"{"disableAllHooks":true}"#,
];

#[derive(Deserialize)]
struct Limit {
    // `session`, `weekly_all` or `weekly_scoped`.
    kind: String,
    group: String,
    percent: f64,
    percent_precise: Option<f64>,
    resets_at: Option<String>,
    scope: Option<Scope>,
}

#[derive(Deserialize)]
struct Scope {
    model: Option<Model>,
}

#[derive(Deserialize)]
struct Model {
    display_name: Option<String>,
}

pub(super) async fn read(binary: &Path) -> Result<Vec<UsageLimit>, HarnessError> {
    match tokio::time::timeout(TIMEOUT, ask(binary)).await {
        Ok(result) => result,
        Err(_) => Err(failed("Claude Code didn't answer in time.")),
    }
}

// `get_usage` is undocumented; without `skip_behaviors` it also goes through the user's sessions.
async fn ask(binary: &Path) -> Result<Vec<UsageLimit>, HarnessError> {
    let request = json!({
        "type": "control_request",
        "request_id": "usage",
        "request": { "subtype": "get_usage", "skip_behaviors": true },
    });
    let run = |error| failed(format!("Couldn't run Claude Code: {error}"));
    let mut child = cli::command(binary)
        .args(ARGS)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(run)?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(failed("Couldn't talk to Claude Code."));
    };
    (stdin.write_all(format!("{request}\n").as_bytes()).await).map_err(run)?;
    stdin.flush().await.map_err(run)?;

    let mut lines = BufReader::new(stdout).lines();
    let mut answer = None;
    while let Ok(Some(line)) = lines.next_line().await {
        if let Ok(message) = serde_json::from_str::<Value>(&line)
            && message["type"] == "control_response"
        {
            answer = Some(message);
            break;
        }
    }
    drop(stdin);
    let _ = tokio::time::timeout(EXIT_TIMEOUT, child.wait()).await;
    match answer {
        Some(answer) => parse(&answer["response"]),
        None => Err(failed("Claude Code stopped before answering.")),
    }
}

// Without a subscription there are no limits.
fn parse(response: &Value) -> Result<Vec<UsageLimit>, HarnessError> {
    if response["subtype"] != "success" {
        let error = response["error"].as_str();
        return Err(failed(error.unwrap_or("Claude Code refused the request.")));
    }
    let usage = &response["response"];
    if usage["rate_limits_available"] == false {
        return Ok(Vec::new());
    }
    let Some(limits) = usage["rate_limits"]["limits"].as_array() else {
        return Err(failed("Couldn't read Claude's usage."));
    };
    Ok(limits.iter().filter_map(limit).collect())
}

fn limit(json: &Value) -> Option<UsageLimit> {
    let limit = Limit::deserialize(json).ok()?;
    let window_minutes = match limit.group.as_str() {
        "session" => 5 * 60,
        "weekly" => 7 * 24 * 60,
        _ => return None,
    };
    let scope = (limit.scope)
        .and_then(|scope| scope.model)
        .and_then(|model| model.display_name);
    let resets_at = (limit.resets_at)
        .and_then(|at| at.parse::<jiff::Timestamp>().ok())
        .map(|at| Timestamp(at.as_millisecond()));
    let percent = limit.percent_precise.unwrap_or(limit.percent);
    Some(UsageLimit {
        id: match &scope {
            Some(scope) => format!("{}:{scope}", limit.kind),
            None => limit.kind,
        },
        used: (percent.max(0.) * 10.).round() as u32,
        window_minutes: Some(window_minutes),
        scope,
        resets_at,
        forecast: None,
    })
}

fn failed(message: impl Into<String>) -> HarnessError {
    HarnessError::Failed(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_limits() {
        let response = json!({
            "subtype": "success",
            "request_id": "usage",
            "response": {
                "subscription_type": "max",
                "rate_limits_available": true,
                "rate_limits": { "limits": [
                    { "kind": "session", "group": "session", "percent": 40, "severity": "normal", "resets_at": "2026-12-21T03:20:00+00:00", "scope": null, "is_active": false, "percent_precise": 39.3 },
                    { "kind": "weekly_scoped", "group": "weekly", "percent": 20, "severity": "normal", "resets_at": null, "scope": { "model": { "id": null, "display_name": "Fable" }, "surface": null }, "is_active": false },
                    { "kind": "daily", "group": "daily", "percent": 1, "resets_at": null, "scope": null },
                ] },
            },
        });
        assert_eq!(
            parse(&response).unwrap(),
            [
                UsageLimit {
                    id: "session".into(),
                    used: 393,
                    window_minutes: Some(300),
                    scope: None,
                    resets_at: Some(Timestamp(1_797_823_200_000)),
                    forecast: None,
                },
                UsageLimit {
                    id: "weekly_scoped:Fable".into(),
                    used: 200,
                    window_minutes: Some(10_080),
                    scope: Some("Fable".into()),
                    resets_at: None,
                    forecast: None,
                },
            ]
        );
    }

    #[test]
    fn an_api_key_has_no_limits_and_a_refusal_is_an_error() {
        let api_key = json!({
            "subtype": "success",
            "response": { "rate_limits_available": false, "rate_limits": null },
        });
        assert_eq!(parse(&api_key).unwrap(), []);
        let refused = json!({ "subtype": "error", "error": "Unsupported control request" });
        let error = parse(&refused).unwrap_err().to_string();
        assert_eq!(error, "Unsupported control request");
        let changed = json!({ "subtype": "success", "response": {} });
        assert!(parse(&changed).is_err());
    }

    #[tokio::test]
    #[ignore = "asks this machine's claude"]
    async fn the_real_cli_answers() {
        let binary = which::which("claude").expect("claude on PATH");
        let limits = read(&binary).await.unwrap();
        assert!(limits.iter().any(|limit| limit.id == "session"));
        assert!(limits.iter().all(|limit| limit.used <= UsageLimit::FULL));
    }
}
