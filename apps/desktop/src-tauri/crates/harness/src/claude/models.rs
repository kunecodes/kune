use std::{process::Stdio, time::Duration};

use kune_proto::{Model, ModelChoice};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::{HarnessError, claude::NAME, process};

const TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_ID: &str = "kune-models";
// The CLI lists this pseudo-model first; it stands for whatever the account defaults to.
const DEFAULT: &str = "default";

// The CLI reports its models in the `initialize` response, before any prompt is sent.
pub async fn list() -> Result<Vec<Model>, HarnessError> {
    let exe = process::find_on_path(NAME).ok_or(HarnessError::NotInstalled(NAME))?;
    let mut child = process::command(&exe)
        .args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
        ])
        .current_dir(std::env::temp_dir())
        .env_remove("CLAUDECODE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| HarnessError::Spawn(NAME, e))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");

    let request = json!({
        "type": "control_request",
        "request_id": REQUEST_ID,
        "request": { "subtype": "initialize" },
    });
    let failed = |message: String| HarnessError::Models(NAME, message);
    stdin
        .write_all(format!("{request}\n").as_bytes())
        .await
        .map_err(|e| failed(e.to_string()))?;
    stdin.flush().await.map_err(|e| failed(e.to_string()))?;

    let response = tokio::time::timeout(TIMEOUT, async {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if frame["type"] == "control_response" && frame["response"]["request_id"] == REQUEST_ID
            {
                return Some(frame);
            }
        }
        None
    })
    .await;

    // Closing stdin lets the CLI exit on its own; it's killed if it lingers.
    drop(stdin);
    tokio::spawn(async move {
        let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    });

    match response {
        Ok(Some(frame)) if frame["response"]["subtype"] == "success" => {
            Ok(parse(&frame["response"]["response"]["models"]))
        }
        Ok(Some(frame)) => Err(failed(
            frame["response"]["error"]
                .as_str()
                .unwrap_or("the CLI refused")
                .to_owned(),
        )),
        Ok(None) => Err(failed("the CLI exited without answering".into())),
        Err(_) => Err(failed("the CLI didn't answer in time".into())),
    }
}

fn parse(models: &Value) -> Vec<Model> {
    let models = models.as_array().map(Vec::as_slice).unwrap_or_default();
    let default = models
        .iter()
        .find(|model| model["value"] == DEFAULT)
        .and_then(|model| model["resolvedModel"].as_str());
    let mut defaulted = false;
    models
        .iter()
        .filter(|model| model["value"] != DEFAULT)
        .filter_map(|model| {
            let legacy = model["overflow"].as_bool().unwrap_or(false);
            let is_default = !defaulted
                && !legacy
                && default.is_some()
                && model["resolvedModel"].as_str() == default;
            defaulted |= is_default;
            let efforts = if model["supportsEffort"].as_bool().unwrap_or(false) {
                model["supportedEffortLevels"]
                    .as_array()
                    .map(|levels| {
                        levels
                            .iter()
                            .filter_map(|level| level.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Some(Model {
                id: model["value"].as_str()?.to_owned(),
                name: model["displayName"].as_str()?.to_owned(),
                description: model["description"].as_str().unwrap_or("").to_owned(),
                efforts,
                default: is_default,
                fast: model["supportsFastMode"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

// Each part is left out while unset, so the user's own Claude settings stand.
pub fn args(choice: &ModelChoice) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(model) = choice.model.as_deref().filter(|model| !model.is_empty()) {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = choice.effort.as_deref().filter(|effort| !effort.is_empty()) {
        args.extend(["--effort".into(), effort.into()]);
    }
    if choice.fast {
        args.extend(["--settings".into(), json!({ "fastMode": true }).to_string()]);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_pseudo_model_marks_the_model_it_resolves_to() {
        let models = parse(&json!([
            { "value": "default", "resolvedModel": "claude-opus-5-5", "displayName": "Default (recommended)" },
            { "value": "claude-opus-5-5", "resolvedModel": "claude-opus-5-5", "displayName": "Opus 5.5 (pinned)",
              "overflow": true },
            { "value": "opus", "resolvedModel": "claude-opus-5-5", "displayName": "Opus 5.5",
              "description": "Complex work", "supportsEffort": true, "supportedEffortLevels": ["low", "high"],
              "supportsFastMode": true },
            { "value": "claude-haiku-4-5", "resolvedModel": "claude-haiku-4-5", "displayName": "Haiku 4.5",
              "overflow": true, "supportedEffortLevels": ["low"] },
        ]));

        let summary: Vec<_> = models
            .iter()
            .map(|m| (m.id.as_str(), m.default, m.fast, m.efforts.len()))
            .collect();
        assert_eq!(
            summary,
            [
                ("claude-opus-5-5", false, false, 0),
                ("opus", true, true, 2),
                ("claude-haiku-4-5", false, false, 0),
            ]
        );
    }

    #[test]
    fn the_choice_becomes_flags() {
        assert!(args(&ModelChoice::default()).is_empty());
        let choice = ModelChoice {
            model: Some("opus".into()),
            effort: Some("xhigh".into()),
            fast: true,
        };
        assert_eq!(
            args(&choice),
            [
                "--model",
                "opus",
                "--effort",
                "xhigh",
                "--settings",
                r#"{"fastMode":true}"#
            ]
        );
    }
}
