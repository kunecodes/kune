use protocol::{Access, Effort, ModelInfo, RunConfig};
use serde_json::{Map, Value};

const EFFORTS: &[Effort] = &[
    Effort::Low,
    Effort::Medium,
    Effort::High,
    Effort::XHigh,
    Effort::Max,
];

pub(super) const DEFAULT_MODEL: &str = "claude-opus-5-5";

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
        opus(
            DEFAULT_MODEL,
            "Opus 5.5",
            "Best for everyday, complex tasks",
        ),
        model(
            "claude-fable-5-2",
            "Fable 5.2",
            "Most intelligent model for building agents",
            EFFORTS,
        ),
        model(
            "claude-sonnet-5-5",
            "Sonnet 5.5",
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

// The permission mode, then the rest. Fast mode goes in as inline `--settings`, layered over
// the user's own; anything else unset is left out so theirs stands.
pub(super) fn config_args(config: &RunConfig) -> Vec<String> {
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
    if config.fast_mode {
        let mut settings = Map::new();
        settings.insert("fastMode".into(), true.into());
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
            config_args(&RunConfig::default()),
            ["--permission-mode", "manual"]
        );
        let config = RunConfig {
            model: Some("claude-opus-5-5".into()),
            effort: Some(Effort::XHigh),
            fast_mode: true,
            access: Some(Access::FullAccess),
        };
        assert_eq!(
            config_args(&config),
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
    fn only_opus_offers_fast_mode() {
        let models = catalog();
        assert_eq!(models[0].id, DEFAULT_MODEL);
        for model in &models {
            assert_eq!(model.fast_mode, model.id.starts_with("claude-opus-"));
        }
    }
}
