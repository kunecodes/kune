use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use protocol::{HarnessAccount, Skill};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::MutexGuard,
};

use super::{models::Catalog, skills, wire};
use crate::harness::{
    HarnessError, SignIn,
    cli::{self, Printed, http_get, last_lines, parse_version, sign_in_page, signed_in},
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const RELEASES_TIMEOUT: Duration = Duration::from_secs(10);
// The latest release, as npm has it; Homebrew's cask can lag behind.
pub(super) const RELEASES_URL: &str = "https://registry.npmjs.org/@openai/codex/latest";
// A guard against a cursor that never ends.
const MAX_MODEL_PAGES: usize = 10;
// What's kept of stderr: the app-server logs at INFO whatever `RUST_LOG` says.
const STDERR_TAIL: usize = 8 * 1024;
// Tries at starting a probe whose app-server exits before it's up.
const START_ATTEMPTS: u32 = 3;
const START_BACKOFF: Duration = Duration::from_millis(250);

static STARTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) fn command(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(crate::harness::cli::CREATE_NO_WINDOW);
    command
}

pub(super) fn initialize_params() -> Value {
    json!({
        "clientInfo": {
            "name": "kune",
            "title": "Kune",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "capabilities": {
            "experimentalApi": true,
            "requestAttestation": false,
            // Unread, and costly: the whole turn's diff on every change, a patch's output.
            "optOutNotificationMethods": ["turn/diff/updated", "item/fileChange/outputDelta"],
        },
    })
}

// App-servers starting together race to open Codex's SQLite under `$CODEX_HOME` and the loser
// exits, so they start one at a time: each holds this until it has answered `initialize`.
pub(super) async fn starting() -> MutexGuard<'static, ()> {
    STARTING.lock().await
}

pub(super) async fn version(binary: &Path) -> Option<String> {
    let mut command = command(binary);
    command.arg("--version");
    let output = tokio::time::timeout(PROBE_TIMEOUT, command.output())
        .await
        .ok()?
        .ok()?;
    parse_version(&String::from_utf8_lossy(&output.stdout))
}

async fn run(binary: &Path, args: &[&str], timeout: Duration) -> Result<(), HarnessError> {
    let mut command = command(binary);
    command.args(args);
    let output = match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(failed(format!("Couldn't run Codex: {error}"))),
        Err(_) => return Err(failed("Codex didn't answer in time.")),
    };
    match output.status.success() {
        true => Ok(()),
        false => Err(failed(cli::complaint("Codex", &output))),
    }
}

fn failed(message: impl Into<String>) -> HarnessError {
    HarnessError::Failed(message.into())
}

pub(super) async fn sign_out(binary: PathBuf) -> Result<(), HarnessError> {
    run(&binary, &["logout"], PROBE_TIMEOUT).await
}

// Through npm, Homebrew or the standalone installer, whichever installed it.
pub(super) async fn update(binary: PathBuf) -> Result<(), HarnessError> {
    run(&binary, &["update"], UPDATE_TIMEOUT).await
}

pub(super) async fn latest_version(url: String) -> Result<Option<String>, HarnessError> {
    let fetch = move || {
        let body = http_get(&url, RELEASES_TIMEOUT)?;
        let json: Value = serde_json::from_str(&body).map_err(|error| failed(error.to_string()))?;
        Ok(json["version"].as_str().and_then(parse_version))
    };
    tokio::task::spawn_blocking(fetch)
        .await
        .map_err(|_| failed("The host is stopping."))?
}

// `codex login` opens the browser on a page that hands the login back to its own localhost
// listener, printing the page's URL for when the browser didn't open.
pub(super) async fn sign_in(binary: PathBuf) -> Result<SignIn, HarnessError> {
    let mut child = command(&binary)
        .arg("login")
        .spawn()
        .map_err(|error| failed(format!("Couldn't run Codex: {error}")))?;
    let printed = Printed::collect(&mut child);
    let url = sign_in_page(&mut child, &printed, "Codex").await?;
    Ok(SignIn {
        done: Box::pin({
            let url = url.clone();
            async move { signed_in(child, printed, &url).await }
        }),
        url: Some(url),
        code: None,
    })
}

pub(super) async fn account(probe: &mut Probe) -> Result<HarnessAccount, String> {
    let result = (probe
        .request("account/read", json!({ "refreshToken": false }))
        .await)
        .map_err(|error| format!("Couldn't check who's signed in: {error}"))?;
    parse_account(&result).ok_or_else(|| "Couldn't read who's signed in.".into())
}

// Every page of `model/list`, hidden models left out.
pub(super) async fn models(probe: &mut Probe) -> Result<Catalog, String> {
    let mut pages = Vec::new();
    let mut cursor = Value::Null;
    for _ in 0..MAX_MODEL_PAGES {
        let params = json!({ "cursor": cursor, "includeHidden": false });
        let page = probe.request("model/list", params).await?;
        cursor = page["nextCursor"].clone();
        pages.push(page);
        if !cursor.is_string() {
            break;
        }
    }
    Ok(Catalog::parse(&pages))
}

pub(super) async fn skills(probe: &mut Probe, root: &Path) -> Result<Vec<Skill>, String> {
    let params = json!({ "cwds": [root.to_string_lossy()] });
    let result = (probe.request("skills/list", params).await)
        .map_err(|error| format!("Couldn't list Codex's skills: {error}"))?;
    Ok(skills::parse(&result))
}

// An app-server of its own for a few requests, killed when dropped. Each step has
// `PROBE_TIMEOUT`.
pub(super) struct Probe {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    stderr: Arc<Mutex<String>>,
    next_id: i64,
    // Notifications read while waiting for a reply, for `notification`.
    notifications: VecDeque<Value>,
}

impl Probe {
    // Tried again if the app-server exits before it's up, as it does when it loses the race
    // for Codex's SQLite to one that isn't ours.
    pub(super) async fn start(binary: &Path) -> Result<Self, String> {
        let _starting = starting().await;
        let mut attempt = 1;
        loop {
            match Self::start_once(binary).await {
                Err((message, true)) if attempt < START_ATTEMPTS => {
                    tracing::debug!(
                        message,
                        attempt,
                        "codex exited while starting; trying again"
                    );
                    tokio::time::sleep(START_BACKOFF * attempt).await;
                    attempt += 1;
                }
                result => return result.map_err(|(message, _)| message),
            }
        }
    }

    // The error, and whether the app-server exited.
    async fn start_once(binary: &Path) -> Result<Self, (String, bool)> {
        let mut command = command(binary);
        command.arg("app-server").stdin(Stdio::piped());
        let mut child =
            (command.spawn()).map_err(|error| (format!("Couldn't run Codex: {error}"), false))?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(("Couldn't talk to Codex.".into(), false));
        };
        let tail = Arc::new(Mutex::new(String::new()));
        tokio::spawn(keep_tail(stderr, tail.clone()));
        let mut probe = Self {
            child,
            stdin,
            lines: BufReader::new(stdout).lines(),
            stderr: tail,
            next_id: 0,
            notifications: VecDeque::new(),
        };
        let mut handshake = probe.call("initialize", initialize_params()).await;
        if handshake.is_ok() {
            let initialized = send(&mut probe.stdin, &wire::notification("initialized")).await;
            handshake = initialized.map(|()| Value::Null);
        }
        match handshake {
            Ok(_) => Ok(probe),
            Err(error) => {
                let exited = matches!(error, Failure::Closed);
                Err((probe.failure(error), exited))
            }
        }
    }

    pub(super) async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call(method, params)
            .await
            .map_err(|error| self.failure(error))
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        let id = self.next_id;
        self.next_id += 1;
        let exchange = async {
            send(&mut self.stdin, &wire::request(id, method, params)).await?;
            loop {
                match next(&mut self.lines, &mut self.stdin).await? {
                    Incoming::Reply(reply_id, result) if reply_id == id => return result,
                    Incoming::Reply(..) => {}
                    Incoming::Notification(message) => self.notifications.push_back(message),
                }
            }
        };
        (tokio::time::timeout(PROBE_TIMEOUT, exchange).await).unwrap_or(Err(Failure::TimedOut))
    }

    // The next notification, however long it takes: the caller bounds the wait.
    pub(super) async fn notification(&mut self) -> Result<Value, String> {
        if let Some(message) = self.notifications.pop_front() {
            return Ok(message);
        }
        loop {
            match next(&mut self.lines, &mut self.stdin).await {
                Ok(Incoming::Notification(message)) => return Ok(message),
                Ok(Incoming::Reply(..)) => {}
                Err(error) => return Err(self.failure(error)),
            }
        }
    }

    fn failure(&self, error: Failure) -> String {
        match error {
            Failure::Rpc(message) => message,
            Failure::TimedOut => "Codex didn't answer in time.".into(),
            Failure::Closed => {
                let tail = last_lines(&self.stderr.lock().unwrap_or_else(|e| e.into_inner()));
                match tail.is_empty() {
                    true => "Codex stopped before answering.".into(),
                    false => tail,
                }
            }
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

enum Failure {
    Rpc(String),
    Closed,
    TimedOut,
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Failure::Rpc(message.into())
    }
}

async fn send(stdin: &mut ChildStdin, message: &str) -> Result<(), Failure> {
    let line = format!("{message}\n");
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|_| Failure::Closed)?;
    stdin.flush().await.map_err(|_| Failure::Closed)
}

enum Incoming {
    Reply(i64, Result<Value, Failure>),
    Notification(Value),
}

// The next reply or notification; server requests are refused on the way.
async fn next(
    lines: &mut Lines<BufReader<ChildStdout>>,
    stdin: &mut ChildStdin,
) -> Result<Incoming, Failure> {
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(message_id) = message.get("id") else {
            if message.get("method").is_some() {
                return Ok(Incoming::Notification(message));
            }
            continue;
        };
        if message.get("method").is_some() {
            let refusal = wire::error_response(
                message_id,
                wire::METHOD_NOT_FOUND,
                "Kune doesn't handle this here",
            );
            send(stdin, &refusal).await?;
            continue;
        }
        let Some(id) = message_id.as_i64() else {
            continue;
        };
        let result = match message.get("error") {
            Some(error) => {
                let text = error.get("message").and_then(Value::as_str);
                Err(Failure::Rpc(
                    text.unwrap_or("Codex refused the request.").into(),
                ))
            }
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        return Ok(Incoming::Reply(id, result));
    }
    Err(Failure::Closed)
}

async fn keep_tail(mut reader: impl AsyncRead + Unpin, tail: Arc<Mutex<String>>) {
    let mut buf = [0u8; 4096];
    while let Ok(n) = reader.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
        tail.push_str(&String::from_utf8_lossy(&buf[..n]));
        if tail.len() > STDERR_TAIL {
            let mut cut = tail.len() - STDERR_TAIL;
            while !tail.is_char_boundary(cut) {
                cut += 1;
            }
            tail.drain(..cut);
        }
    }
}

// `account/read`'s result. No account is signed out, unless the provider needs no sign-in.
fn parse_account(result: &Value) -> Option<HarnessAccount> {
    let account = result.get("account")?;
    if account.is_null() {
        let needs_sign_in = (result.get("requiresOpenaiAuth"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        return Some(HarnessAccount {
            signed_in: !needs_sign_in,
            ..HarnessAccount::default()
        });
    }
    let field = |key: &str| {
        (account.get(key))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let kind = field("type")?;
    let method = match kind.as_str() {
        "chatgpt" => "ChatGPT account",
        "apiKey" => "API key",
        "amazonBedrock" => "Amazon Bedrock",
        "gcp" => "Google Cloud",
        other => other,
    };
    Some(HarnessAccount {
        signed_in: true,
        email: field("email"),
        method: Some(method.to_owned()),
        plan: field("planType").and_then(|plan| plan_label(&plan)),
        organization: field("workspaceName"),
    })
}

fn plan_label(plan: &str) -> Option<String> {
    let label = match plan {
        "unknown" => return None,
        "free" => "Free",
        "go" => "Go",
        "plus" => "Plus",
        "pro" => "Pro",
        "prolite" => "Pro Lite",
        "promax" => "Pro Max",
        "team" => "Team",
        "business" => "Business",
        "enterprise" => "Enterprise",
        "edu" => "Edu",
        "edu_plus" => "Edu Plus",
        "edu_pro" => "Edu Pro",
        other => return Some(capitalize(&other.replace('_', " "))),
    };
    Some(label.to_owned())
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
        let chatgpt = json!({
            "account": {
                "type": "chatgpt",
                "email": "a@b.c",
                "planType": "prolite",
                "workspaceName": null,
            },
            "userId": "user-1",
            "requiresOpenaiAuth": true,
        });
        assert_eq!(
            parse_account(&chatgpt),
            Some(HarnessAccount {
                signed_in: true,
                email: Some("a@b.c".into()),
                method: Some("ChatGPT account".into()),
                plan: Some("Pro Lite".into()),
                organization: None,
            })
        );

        let team = json!({
            "account": { "type": "chatgpt", "email": "a@b.c", "planType": "self_serve_business_prolite", "workspaceName": "Acme" },
        });
        let team = parse_account(&team).unwrap();
        assert_eq!(team.organization.as_deref(), Some("Acme"));
        assert_eq!(team.plan.as_deref(), Some("Self serve business prolite"));

        let api_key = parse_account(&json!({ "account": { "type": "apiKey" } })).unwrap();
        assert_eq!(api_key.method.as_deref(), Some("API key"));
        assert_eq!(api_key.email, None);

        let signed_out = json!({ "account": null, "requiresOpenaiAuth": true });
        assert!(!parse_account(&signed_out).unwrap().signed_in);
        let own_provider = json!({ "account": null, "requiresOpenaiAuth": false });
        assert!(parse_account(&own_provider).unwrap().signed_in);

        assert_eq!(parse_account(&json!({})), None);
        assert_eq!(parse_account(&json!({ "account": {} })), None);
    }

    #[tokio::test]
    #[ignore = "asks npm and runs this machine's codex"]
    async fn the_real_cli_answers() {
        let latest = latest_version(RELEASES_URL.into()).await.unwrap();
        assert!(latest.is_some_and(|v| v.contains('.')));
        let binary = which::which("codex").expect("codex on PATH");
        assert!(version(&binary).await.is_some());
        let mut probe = Probe::start(&binary).await.unwrap();
        account(&mut probe).await.unwrap();
        let catalog = models(&mut probe).await.unwrap();
        assert!(!catalog.models.is_empty());
        assert!(catalog.default.is_some());
    }
}
