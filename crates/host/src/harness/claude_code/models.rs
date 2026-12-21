use protocol::{Access, Effort, ModelInfo, RunConfig};
use serde_json::{Map, Value, json};

use crate::harness::AutoCompact;

const EFFORTS: &[Effort] = &[
    Effort::Low,
    Effort::Medium,
    Effort::High,
    Effort::XHigh,
    Effort::Max,
];

pub(super) const DEFAULT_MODEL: &str = "claude-opus-5-6";

fn model(id: &str, label: &str, description: &str, efforts: &[Effort]) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        label: label.into(),
        description: Some(description.into()),
        efforts: efforts.to_vec(),
        fast_mode: false,
        default_effort: None,
    }
}

// Opus models take fast mode (Claude's `fastMode` setting).
fn opus(id: &str, label: &str, description: &str) -> ModelInfo {
    ModelInfo {
        fast_mode: true,
        ..model(id, label, description, EFFORTS)
    }
}

// Curated: the default first, then newest to oldest per family.
pub(super) fn catalog() -> Vec<ModelInfo> {
    vec![
        // Its fast mode is on Google Cloud only, not yet on the Claude Platform.
        model(
            DEFAULT_MODEL,
            "Opus 5.6",
            "Best for everyday, complex tasks",
            EFFORTS,
        ),
        ModelInfo {
            fast_mode: true,
            ..model(
                "claude-fable-5-2",
                "Fable 5.2",
                "Most intelligent model for building agents",
                EFFORTS,
            )
        },
        model(
            "claude-sonnet-5-6",
            "Sonnet 5.6",
            "Most efficient for simpler tasks",
            EFFORTS,
        ),
        model(
            "claude-haiku-5-5",
            "Haiku 5.5",
            "Fastest for quick answers",
            EFFORTS,
        ),
        model(
            "claude-fable-5-1",
            "Fable 5.1",
            "Previous generation Fable",
            EFFORTS,
        ),
        opus("claude-opus-5-5", "Opus 5.5", "Previous generation Opus"),
        model(
            "claude-sonnet-5-5",
            "Sonnet 5.5",
            "Previous generation Sonnet",
            EFFORTS,
        ),
        opus("claude-opus-5", "Opus 5", "Previous generation Opus"),
        model(
            "claude-sonnet-5",
            "Sonnet 5",
            "Previous generation Sonnet",
            EFFORTS,
        ),
        model(
            "claude-haiku-4-5",
            "Haiku 4.5",
            "Previous generation Haiku",
            &[],
        ),
    ]
}

// Claude only says it at a turn's end, which then outranks this. `None` for a model not in the
// catalog. `model` is as Claude names it, maybe with a date.
pub(super) fn context_window(model: &str) -> Option<u64> {
    let known = catalog().into_iter().any(|known| {
        (model.strip_prefix(known.id.as_str()))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("-20"))
    });
    known.then_some(if model.starts_with("claude-haiku-4-5") {
        200_000
    } else {
        1_000_000
    })
}

// `plan` and `dontAsk` aren't offered.
pub(super) const ACCESS: &[Access] = &[
    Access::Supervised,
    Access::AcceptEdits,
    Access::Auto,
    Access::FullAccess,
];

// Always set, so a user's default mode (e.g. `bypassPermissions`) can't skip Kune's
// approvals. `manual` is what Claude reports back as `default`.
pub(super) fn permission_mode(access: Option<Access>) -> &'static str {
    match access {
        Some(Access::AcceptEdits) => "acceptEdits",
        Some(Access::Auto) => "auto",
        Some(Access::FullAccess) => "bypassPermissions",
        Some(Access::Supervised | Access::Unknown) | None => "manual",
    }
}

// Claude compacts this far short of the window it's given.
const COMPACT_RESERVE: u32 = 33_000;
// The windows Claude takes.
const COMPACT_WINDOWS: (u32, u32) = (100_000, 1_000_000);

// The permission mode, then the rest. Fast mode and compaction go in as inline `--settings`,
// layered over the user's own; anything else unset is left out so theirs stands.
pub(super) fn config_args(config: &RunConfig, auto_compact: AutoCompact) -> Vec<String> {
    let mut args = vec![
        "--permission-mode".into(),
        permission_mode(config.access).into(),
    ];
    if let Some(model) = config.model.as_deref().filter(|m| !m.is_empty()) {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = config.effort.filter(|e| *e != Effort::Unknown) {
        args.extend(["--effort".into(), effort.as_str().into()]);
    }
    let mut settings = Map::new();
    if config.fast_mode {
        settings.insert("fastMode".into(), true.into());
    }
    match auto_compact {
        AutoCompact::HarnessDefault => {}
        AutoCompact::At(tokens) => {
            let (min, max) = COMPACT_WINDOWS;
            let window = tokens.saturating_add(COMPACT_RESERVE).clamp(min, max);
            settings.insert("autoCompactEnabled".into(), true.into());
            settings.insert("autoCompactWindow".into(), window.into());
            // Outranks the setting, so one the user has set would win.
            let env = json!({ "CLAUDE_CODE_AUTO_COMPACT_WINDOW": window.to_string() });
            settings.insert("env".into(), env);
        }
        AutoCompact::Never => {
            settings.insert("autoCompactEnabled".into(), false.into());
        }
    }
    if !settings.is_empty() {
        args.extend(["--settings".into(), Value::Object(settings).to_string()]);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_config_becomes_flags() {
        assert_eq!(
            config_args(&RunConfig::default(), AutoCompact::HarnessDefault),
            ["--permission-mode", "manual"]
        );
        let config = RunConfig {
            model: Some("claude-opus-5-5".into()),
            effort: Some(Effort::XHigh),
            fast_mode: true,
            access: Some(Access::FullAccess),
        };
        assert_eq!(
            config_args(&config, AutoCompact::HarnessDefault),
            [
                "--permission-mode",
                "bypassPermissions",
                "--model",
                "claude-opus-5-5",
                "--effort",
                "xhigh",
                "--settings",
                r#"{"fastMode":true}"#
            ]
        );
    }

    #[test]
    fn compaction_shares_the_settings_with_fast_mode() {
        let settings = |fast_mode, auto_compact| -> Value {
            let config = RunConfig {
                fast_mode,
                ..RunConfig::default()
            };
            let args = config_args(&config, auto_compact);
            assert_eq!(args.iter().filter(|arg| *arg == "--settings").count(), 1);
            serde_json::from_str(args.last().unwrap()).unwrap()
        };
        assert_eq!(
            settings(true, AutoCompact::At(300_000)),
            json!({
                "fastMode": true,
                "autoCompactEnabled": true,
                "autoCompactWindow": 333_000,
                "env": { "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "333000" },
            })
        );
        assert_eq!(
            settings(false, AutoCompact::Never),
            json!({ "autoCompactEnabled": false })
        );
        let window = |tokens| settings(false, AutoCompact::At(tokens))["autoCompactWindow"].clone();
        assert_eq!(window(1), 100_000);
        assert_eq!(window(u32::MAX), 1_000_000);
    }

    #[test]
    fn windows_are_known_for_the_catalog_only() {
        assert!(catalog().iter().all(|m| context_window(&m.id).is_some()));
        assert_eq!(context_window(DEFAULT_MODEL), Some(1_000_000));
        assert_eq!(context_window("claude-haiku-4-5-20251001"), Some(200_000));
        assert_eq!(context_window("claude-opus-5-60"), None);
        assert_eq!(context_window("someone-elses"), None);
    }

    #[test]
    fn opus_and_the_newest_fable_offer_fast_mode() {
        let models = catalog();
        assert_eq!(models[0].id, DEFAULT_MODEL);
        for model in &models {
            let fast = match model.id.as_str() {
                "claude-opus-5-6" => false,
                "claude-fable-5-2" => true,
                id => id.starts_with("claude-opus-"),
            };
            assert_eq!(model.fast_mode, fast, "{}", model.id);
        }
    }
}
