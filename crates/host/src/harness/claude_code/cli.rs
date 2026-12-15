use std::{
    path::{Path, PathBuf},
    process::{Output, Stdio},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use protocol::HarnessAccount;
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{ChildStdin, Command},
};

use crate::harness::{CodeSubmitter, HarnessError, HarnessFuture, SignIn};

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const SIGN_IN_START_TIMEOUT: Duration = Duration::from_secs(30);
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const RELEASES_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const RELEASES_URL: &str = "https://downloads.claude.ai/claude-code-releases";
const CODE_PROMPT: &str = "Paste code here if prompted";
const INVALID_CODE: &str = "That isn't the whole code. Copy all of it from the page and try again.";

pub(super) fn find(path: Option<&Path>) -> Option<PathBuf> {
    which::which(path.unwrap_or(Path::new("claude"))).ok()
}

fn command(binary: &Path) -> Command {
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

// The last lines it printed, else its exit status.
fn complaint(output: &Output) -> String {
    let stderr = last_lines(&String::from_utf8_lossy(&output.stderr));
    if !stderr.is_empty() {
        return stderr;
    }
    let stdout = last_lines(&String::from_utf8_lossy(&output.stdout));
    if !stdout.is_empty() {
        return stdout;
    }
    format!("Claude Code exited with {}.", output.status)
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
    tokio::task::spawn_blocking(move || fetch_latest(&base))
        .await
        .map_err(|_| failed("The host is stopping."))?
}

// ring is deprecated for its lack of post-quantum key exchange, which a public version
// number doesn't need; aws-lc-rs needs CMake and NASM to build on Windows.
#[allow(deprecated)]
fn fetch_latest(base: &str) -> Result<Option<String>, HarnessError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(RELEASES_TIMEOUT))
        .tls_config(tls)
        .build()
        .into();
    let url = format!("{base}/{}", release_channel());
    let mut response = agent
        .get(&url)
        .call()
        .map_err(|error| failed(error.to_string()))?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| failed(error.to_string()))?;
    Ok(parse_version(&body))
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
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(failed("Couldn't talk to Claude Code."));
    };
    let output = Arc::new(Mutex::new(String::new()));
    tokio::spawn(collect(stdout, output.clone()));
    tokio::spawn(collect(stderr, output.clone()));

    let deadline = tokio::time::Instant::now() + SIGN_IN_START_TIMEOUT;
    let url = loop {
        if let Some(url) = sign_in_url(&lock(&output)) {
            break url;
        }
        if let Ok(Some(_)) = child.try_wait() {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let message = last_lines(&lock(&output));
            return Err(failed(if message.is_empty() {
                "Claude Code stopped before showing a sign-in page.".into()
            } else {
                message
            }));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(failed("Claude Code didn't show a sign-in page."));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };

    let stdin = Arc::new(tokio::sync::Mutex::new(stdin));
    let code: CodeSubmitter = {
        let output = output.clone();
        Arc::new(
            move |code: String| -> HarnessFuture<Result<(), HarnessError>> {
                Box::pin(submit(stdin.clone(), output.clone(), code))
            },
        )
    };
    let done = Box::pin(async move {
        let status = match tokio::time::timeout(SIGN_IN_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => return Err(failed(error.to_string())),
            Err(_) => return Err(failed("The sign-in timed out.")),
        };
        // Lets the readers take in the last of what it printed.
        tokio::time::sleep(Duration::from_millis(50)).await;
        if status.success() {
            return Ok(());
        }
        let output = lock(&output).clone();
        let after = (output.rsplit_once(CODE_PROMPT)).map_or(output.as_str(), |(_, rest)| rest);
        let message = last_lines(after);
        Err(failed(if message.is_empty() {
            "The sign-in failed. Try again.".into()
        } else {
            message
        }))
    });
    Ok(SignIn {
        url: Some(url),
        code: Some(code),
        done,
    })
}

// The page's code is `code#state`. The CLI answers a bad one at once and keeps waiting.
async fn submit(
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    output: Arc<Mutex<String>>,
    code: String,
) -> Result<(), HarnessError> {
    let code = code.trim();
    if (code.split_once('#')).is_none_or(|(code, state)| code.is_empty() || state.is_empty()) {
        return Err(HarnessError::InvalidCode(INVALID_CODE.into()));
    }
    let seen = lock(&output).len();
    let mut stdin = stdin.lock().await;
    stdin
        .write_all(format!("{code}\n").as_bytes())
        .await
        .map_err(|_| failed("This sign-in has ended. Start again."))?;
    let _ = stdin.flush().await;
    drop(stdin);
    tokio::time::sleep(Duration::from_millis(300)).await;
    if (lock(&output).get(seen..)).is_some_and(|new| new.contains("Invalid code")) {
        return Err(HarnessError::InvalidCode(INVALID_CODE.into()));
    }
    Ok(())
}

async fn collect(mut reader: impl AsyncRead + Unpin, output: Arc<Mutex<String>>) {
    let mut buf = [0u8; 4096];
    while let Ok(n) = reader.read(&mut buf).await {
        if n == 0 {
            break;
        }
        lock(&output).push_str(&String::from_utf8_lossy(&buf[..n]));
    }
}

fn lock(output: &Mutex<String>) -> MutexGuard<'_, String> {
    output.lock().unwrap_or_else(|e| e.into_inner())
}

// Only a URL followed by whitespace, so one still arriving isn't taken half-written.
fn sign_in_url(output: &str) -> Option<String> {
    let text = strip_ansi(output);
    let start = text.find("https://")?;
    let rest = &text[start..];
    let end = rest.find(char::is_whitespace)?;
    Some(rest[..end].to_owned())
}

pub(super) fn parse_version(text: &str) -> Option<String> {
    (text.split_whitespace())
        .map(|word| word.trim_start_matches('v'))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))
        .map(str::to_owned)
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

fn last_lines(text: &str) -> String {
    let text = strip_ansi(text);
    let lines: Vec<&str> = (text.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines[lines.len().saturating_sub(4)..].join(" ")
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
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

    #[test]
    fn reads_versions() {
        assert_eq!(
            parse_version("2.1.347 (Claude Code)").as_deref(),
            Some("2.1.347")
        );
        assert_eq!(parse_version("2.1.347\n").as_deref(), Some("2.1.347"));
        assert_eq!(parse_version("claude v1.0.3").as_deref(), Some("1.0.3"));
        assert_eq!(parse_version("<html>"), None);
    }

    #[test]
    fn finds_the_whole_sign_in_url() {
        let printed = "If the browser didn't open, visit: \u{1b}[1mhttps://claude.com/oauth?x=1";
        assert_eq!(sign_in_url(printed), None);
        let printed = format!("{printed}\u{1b}[0m\n{CODE_PROMPT} > ");
        assert_eq!(
            sign_in_url(&printed).as_deref(),
            Some("https://claude.com/oauth?x=1")
        );
    }

    #[tokio::test]
    #[ignore = "asks Anthropic's servers and this machine's claude"]
    async fn the_real_cli_and_releases_answer() {
        let latest = latest_version(RELEASES_URL.into()).await.unwrap();
        assert!(latest.is_some_and(|v| v.contains('.')));
        let binary = find(None).expect("claude on PATH");
        assert!(version(&binary).await.is_some());
        account(&binary).await.unwrap();
    }

    #[test]
    fn keeps_the_last_lines() {
        let text = "\u{1b}[31mone\u{1b}[0m\n\ntwo\nthree\nfour\n  five  \n";
        assert_eq!(last_lines(text), "two three four five");
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}ok"), "ok");
    }
}
