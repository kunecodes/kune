use std::sync::{Arc, RwLock};

use protocol::{Access, HarnessId, HarnessInfo, HarnessStatus, ModelInfo};

use super::ollama;
use crate::harness::HarnessError;

// Claude Code's opening prompt and tools take about 20k tokens. With 32k it compacts after every
// file it reads, until it gives up.
const MIN_CONTEXT: u64 = 48_000;

// Not Auto: its checks run on Anthropic's servers.
const ACCESS: &[Access] = &[Access::Supervised, Access::AcceptEdits, Access::FullAccess];

// Empty, so one the user has set for Claude Code itself doesn't send the session elsewhere.
const OTHER_PROVIDERS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_GATEWAY",
];

// Another provider's models behind Anthropic's API, for Claude Code to run on.
#[derive(Clone)]
pub(super) struct Endpoint {
    id: HarnessId,
    name: &'static str,
    url: String,
    token: &'static str,
    // As it last answered; kept while it's down, so its threads still have their models.
    served: Arc<RwLock<Served>>,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub(super) struct Served {
    pub(super) version: Option<String>,
    pub(super) models: Vec<Model>,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Model {
    pub(super) info: ModelInfo,
    // Known up front only for one that runs in the cloud.
    pub(super) context: Option<u64>,
}

impl Endpoint {
    // `host` is what `OLLAMA_HOST` says.
    pub(super) fn ollama(host: Option<&str>) -> Self {
        Self {
            id: HarnessId::OLLAMA,
            name: "Ollama",
            url: ollama::url(host),
            // Needed, but not looked at.
            token: "ollama",
            served: Arc::default(),
        }
    }

    pub(super) fn name(&self) -> &'static str {
        self.name
    }

    fn served(&self) -> Served {
        (self.served.read().unwrap_or_else(|e| e.into_inner())).clone()
    }

    pub(super) fn info(&self, claude_installed: bool) -> HarnessInfo {
        let served = self.served();
        HarnessInfo {
            id: self.id.clone(),
            name: self.name.to_owned(),
            available: claude_installed && !served.models.is_empty(),
            version: served.version,
            models: served.models.into_iter().map(|model| model.info).collect(),
            default_model: None,
            access: ACCESS.to_vec(),
            status: HarnessStatus::default(),
            skills: true,
        }
    }

    // `true` when what it serves changed.
    pub(super) async fn refresh(&self) -> Result<bool, HarnessError> {
        let found = ollama::served(self.url.clone()).await?;
        let mut served = self.served.write().unwrap_or_else(|e| e.into_inner());
        let changed = *served != found;
        *served = found;
        Ok(changed)
    }

    pub(super) async fn check(&self, claude_installed: bool) -> Result<(), HarnessError> {
        self.refresh().await?;
        let name = self.name;
        if !claude_installed {
            return Err(HarnessError::Failed(format!(
                "{name}'s models run in Claude Code, which isn't installed."
            )));
        }
        if self.served().models.is_empty() {
            return Err(HarnessError::Failed(format!(
                "{name} has no models that can use tools."
            )));
        }
        Ok(())
    }

    // How much context the model gets, which for a local one means loading it.
    pub(super) async fn context(&self, model: &str) -> Result<Option<u64>, HarnessError> {
        let known = (self.served().models.into_iter())
            .find(|served| served.info.id == model)
            .and_then(|served| served.context);
        let context = match known {
            Some(context) => Some(context),
            None => ollama::load(self.url.clone(), model.to_owned()).await?,
        };
        match context {
            Some(context) if context < MIN_CONTEXT => Err(HarnessError::Failed(format!(
                "{name} gives {model} a context of {context} tokens, too few for an agent. Set \
                 the context length in {name}'s settings to 64k or more.",
                name = self.name,
            ))),
            context => Ok(context),
        }
    }

    // As `ollama launch claude` sets them.
    pub(super) fn env(&self, model: &str, context: Option<u64>) -> Vec<(&'static str, String)> {
        let mut env: Vec<(&str, String)> = (OTHER_PROVIDERS.iter())
            .map(|name| (*name, String::new()))
            .collect();
        env.extend([
            ("ANTHROPIC_BASE_URL", self.url.clone()),
            ("ANTHROPIC_AUTH_TOKEN", self.token.to_owned()),
            // Keeps an endpoint or key in Claude's own settings from outranking these.
            ("CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST", "1".into()),
            ("ENABLE_CLAUDEAI_MCP_SERVERS", "false".into()),
            // Both change between requests, and the model would read the whole prompt anew.
            ("CLAUDE_CODE_ATTRIBUTION_HEADER", "0".into()),
            ("CLAUDE_CODE_TOTAL_TOKENS_REMINDER", "off".into()),
            ("DISABLE_ERROR_REPORTING", "1".into()),
        ]);
        // What Claude Code runs on its own model of choice.
        env.extend(
            [
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                "CLAUDE_CODE_SUBAGENT_MODEL",
            ]
            .map(|name| (name, model.to_owned())),
        );
        if let Some(context) = context {
            // Unlike the auto-compact window, it may be under 100k.
            env.push(("CLAUDE_CODE_MAX_CONTEXT_TOKENS", context.to_string()));
        }
        env
    }
}
