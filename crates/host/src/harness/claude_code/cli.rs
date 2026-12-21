use std::{
    path::{Path, PathBuf},
    process::{Output, Stdio},
    sync::Arc,
    time::Duration,
};

use protocol::HarnessAccount;
use serde_json::Value;
use tokio::{
    io::AsyncWriteExt,
    process::{ChildStdin, Command},
};

use crate::harness::{
    CodeSubmitter, HarnessError, HarnessFuture, SignIn,
    cli::{self, Printed, http_get, parse_version, sign_in_page, signed_in},
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const RELEASES_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const RELEASES_URL: &str = "https://downloads.claude.ai/claude-code-releases";
const CODE_PROMPT: &str = "Paste code here if prompted";
const INVALID_CODE: &str = "That isn't the whole code. Copy all of it from the page and try again.";

pub(super) fn command(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        // Set when Kune itself runs inside Claude Code.
        .env_remove("CLAUDECODE");
    #[cfg(windows)]
    command.creation_flags(super::CREATE_NO_WINDOW);
    command
}

async fn run(mut command: Command, timeout: Duration) -> Result<Output, HarnessError> {
    match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(failed(format!("Couldn't run Claude Code: {error}"))),
        Err(_) => Err(failed("Claude Code didn't answer in time.")),
    }
}

fn failed(message: impl Into<String>) -> HarnessError {
    HarnessError::Failed(message.into())
}

fn complaint(output: &Output) -> String {
    cli::complaint("Claude Code", output)
}

pub(super) async fn version(binary: &Path) -> Option<String> {
    let mut command = command(binary);
    command.arg("--version");
    let output = run(command, PROBE_TIMEOUT).await.ok()?;
    parse_version(&String::from_utf8_lossy(&output.stdout))
}

pub(super) async fn account(binary: &Path) -> Result<HarnessAccount, String> {
    let mut command = command(binary);
    command.args(["auth", "status", "--json"]);
    let output = run(command, PROBE_TIMEOUT)
        .await
        .map_err(|error| error.to_string())?;
    // Signed out, it may exit non-zero but still print its JSON.
    match parse_account(&String::from_utf8_lossy(&output.stdout)) {
        Some(account) => Ok(account),
        None if output.status.success() => Err("Couldn't read who's signed in.".into()),
        None => Err(format!(
            "Couldn't check who's signed in: {}",
            complaint(&output)
        )),
    }
}

pub(super) async fn sign_out(binary: PathBuf) -> Result<(), HarnessError> {
    let mut command = command(&binary);
    command.args(["auth", "logout"]);
    let output = run(command, PROBE_TIMEOUT).await?;
    match output.status.success() {
        true => Ok(()),
        false => Err(failed(complaint(&output))),
    }
}

// Through the package manager when one installed it.
pub(super) async fn update(binary: PathBuf) -> Result<(), HarnessError> {
    let mut command = command(&binary);
    command.arg("update");
    let output = run(command, UPDATE_TIMEOUT).await?;
    match output.status.success() {
        true => Ok(()),
        false => Err(failed(complaint(&output))),
    }
}

pub(super) async fn latest_version(base: String) -> Result<Option<String>, HarnessError> {
    let fetch = move || {
        let body = http_get(&format!("{base}/{}", release_channel()), RELEASES_TIMEOUT)?;
        Ok(parse_version(&body))
    };
    tokio::task::spawn_blocking(fetch)
        .await
        .map_err(|_| failed("The host is stopping."))?
}

pub(super) fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".claude")))
}

// The channel `claude update` follows: `autoUpdatesChannel` in Claude's own settings.
fn release_channel() -> &'static str {
    let channel = config_dir()
        .and_then(|dir| std::fs::read_to_string(dir.join("settings.json")).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|json| json.get("autoUpdatesChannel")?.as_str().map(str::to_owned));
    match channel.as_deref() {
        Some("stable") => "stable",
        _ => "latest",
    }
}

// As in a terminal, the CLI opens the browser on a page that hands the login back to its own
// localhost listener. The URL it prints is for when the browser didn't open: that page shows a
// code to paste on stdin.
pub(super) async fn sign_in(binary: PathBuf) -> Result<SignIn, HarnessError> {
    let mut command = command(&binary);
    command.args(["auth", "login"]).stdin(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| failed(format!("Couldn't run Claude Code: {error}")))?;
    let Some(stdin) = child.stdin.take() else {
        return Err(failed("Couldn't talk to Claude Code."));
    };
    let printed = Printed::collect(&mut child);
    let url = sign_in_page(&mut child, &printed, "Claude Code").await?;

    let stdin = Arc::new(tokio::sync::Mutex::new(stdin));
    let code: CodeSubmitter = {
        let printed = printed.clone();
        Arc::new(
            move |code: String| -> HarnessFuture<Result<(), HarnessError>> {
                Box::pin(submit(stdin.clone(), printed.clone(), code))
            },
        )
    };
    Ok(SignIn {
        url: Some(url),
        code: Some(code),
        done: Box::pin(signed_in(child, printed, CODE_PROMPT)),
    })
}

// The page's code is `code#state`. The CLI answers a bad one at once and keeps waiting.
async fn submit(
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    printed: Printed,
    code: String,
) -> Result<(), HarnessError> {
    let code = code.trim();
    if (code.split_once('#')).is_none_or(|(code, state)| code.is_empty() || state.is_empty()) {
        return Err(HarnessError::InvalidCode(INVALID_CODE.into()));
    }
    let seen = printed.text().len();
    let mut stdin = stdin.lock().await;
    stdin
        .write_all(format!("{code}\n").as_bytes())
        .await
        .map_err(|_| failed("This sign-in has ended. Start again."))?;
    let _ = stdin.flush().await;
    drop(stdin);
    tokio::time::sleep(Duration::from_millis(300)).await;
    if (printed.text().get(seen..)).is_some_and(|new| new.contains("Invalid code")) {
        return Err(HarnessError::InvalidCode(INVALID_CODE.into()));
    }
    Ok(())
}

fn parse_account(text: &str) -> Option<HarnessAccount> {
    let json: Value = serde_json::from_str(text.get(text.find('{')?..)?.trim()).ok()?;
    let field = |key: &str| {
        (json.get(key))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    };
    let email = field("email").map(str::to_owned);
    // Personal accounts come with an organization named after the email.
    let organization = field("orgName")
        .filter(|org| {
            email
                .as_ref()
                .is_none_or(|email| *org != format!("{email}'s Organization"))
        })
        .map(str::to_owned);
    let method = match field("apiProvider") {
        Some(provider) if provider != "firstParty" => Some(provider_label(provider)),
        _ => field("authMethod").map(method_label),
    };
    Some(HarnessAccount {
        signed_in: json.get("loggedIn")?.as_bool()?,
        email,
        method,
        plan: plan_label(field("subscriptionType"), field("planTier")),
        organization,
    })
}

fn method_label(method: &str) -> String {
    match method {
        "claude.ai" => "Claude account".into(),
        "console" => "Anthropic Console".into(),
        "api_key" | "apiKey" => "API key".into(),
        other => other.into(),
    }
}

fn provider_label(provider: &str) -> String {
    match provider {
        "bedrock" => "Amazon Bedrock".into(),
        "vertex" => "Google Vertex AI".into(),
        "foundry" => "Microsoft Foundry".into(),
        other => other.into(),
    }
}

// `max` with a `max_20x` tier is "Max 20×".
fn plan_label(subscription: Option<&str>, tier: Option<&str>) -> Option<String> {
    let multiple = tier
        .and_then(|tier| tier.rsplit_once('_'))
        .and_then(|(_, multiple)| multiple.strip_suffix('x'))
        .filter(|multiple| multiple.parse::<u32>().is_ok());
    let name = capitalize(&subscription?.replace('_', " "));
    Some(match multiple {
        Some(multiple) => format!("{name} {multiple}×"),
        None => name,
    })
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_account() {
        let account = parse_account(
            r#"{
                "loggedIn": true,
                "authMethod": "claude.ai",
                "apiProvider": "firstParty",
                "email": "a@b.c",
                "orgName": "a@b.c's Organization",
                "subscriptionType": "max",
                "planTier": "max_5x"
            }"#,
        )
        .unwrap();
        assert_eq!(
            account,
            HarnessAccount {
                signed_in: true,
                email: Some("a@b.c".into()),
                method: Some("Claude account".into()),
                plan: Some("Max 5×".into()),
                organization: None,
            }
        );

        let team = parse_account(
            r#"warning first
            {"loggedIn": true, "email": "a@b.c", "orgName": "Acme", "subscriptionType": "team"}"#,
        )
        .unwrap();
        assert_eq!(team.organization.as_deref(), Some("Acme"));
        assert_eq!(team.plan.as_deref(), Some("Team"));

        let bedrock = parse_account(r#"{"loggedIn": true, "apiProvider": "bedrock"}"#).unwrap();
        assert_eq!(bedrock.method.as_deref(), Some("Amazon Bedrock"));

        assert!(!parse_account(r#"{"loggedIn": false}"#).unwrap().signed_in);
        assert!(parse_account("not json").is_none());
        assert!(parse_account(r#"{"email": "a@b.c"}"#).is_none());
    }

    #[tokio::test]
    #[ignore = "asks Anthropic's servers and this machine's claude"]
    async fn the_real_cli_and_releases_answer() {
        let latest = latest_version(RELEASES_URL.into()).await.unwrap();
        assert!(latest.is_some_and(|v| v.contains('.')));
        let binary = which::which("claude").expect("claude on PATH");
        assert!(version(&binary).await.is_some());
        account(&binary).await.unwrap();
    }
}
