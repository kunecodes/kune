use std::{
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use protocol::HarnessAccount;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader, Lines},
    process::{ChildStdin, ChildStdout, Command},
};

use crate::harness::cli::{last_lines, parse_version};

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
// What's kept of stderr: the app-server logs at INFO whatever `RUST_LOG` says.
const STDERR_TAIL: usize = 8 * 1024;
// JSON-RPC's "method not found", for server requests a probe doesn't handle.
const METHOD_NOT_FOUND: i64 = -32601;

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
        },
    })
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

pub(super) async fn account(binary: &Path) -> Result<HarnessAccount, String> {
    let result = request(binary, "account/read", json!({ "refreshToken": false }))
        .await
        .map_err(|error| format!("Couldn't check who's signed in: {error}"))?;
    parse_account(&result).ok_or_else(|| "Couldn't read who's signed in.".into())
}

// One request on an app-server of its own: the handshake, the request, then it's killed.
pub(super) async fn request(binary: &Path, method: &str, params: Value) -> Result<Value, String> {
    let mut command = command(binary);
    command.arg("app-server").stdin(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("Couldn't run Codex: {error}"))?;
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err("Couldn't talk to Codex.".into());
    };
    let stderr_tail = Arc::new(Mutex::new(String::new()));
    tokio::spawn(keep_tail(stderr, stderr_tail.clone()));
    let mut lines = BufReader::new(stdout).lines();
    let exchange = async {
        let initialize = json!({ "id": 0, "method": "initialize", "params": initialize_params() });
        send(&mut stdin, &initialize).await?;
        reply(&mut lines, &mut stdin, 0).await?;
        send(&mut stdin, &json!({ "method": "initialized" })).await?;
        let request = json!({ "id": 1, "method": method, "params": params });
        send(&mut stdin, &request).await?;
        reply(&mut lines, &mut stdin, 1).await
    };
    let result = match tokio::time::timeout(PROBE_TIMEOUT, exchange).await {
        Ok(result) => result,
        Err(_) => Err("Codex didn't answer in time.".into()),
    };
    let _ = child.start_kill();
    result.map_err(|error| match error {
        Failure::Rpc(message) => message,
        Failure::Closed => {
            let tail = last_lines(&stderr_tail.lock().unwrap_or_else(|e| e.into_inner()));
            match tail.is_empty() {
                true => "Codex stopped before answering.".into(),
                false => tail,
            }
        }
    })
}

enum Failure {
    Rpc(String),
    Closed,
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Failure::Rpc(message.into())
    }
}

async fn send(stdin: &mut ChildStdin, message: &Value) -> Result<(), Failure> {
    let line = format!("{message}\n");
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|_| Failure::Closed)?;
    stdin.flush().await.map_err(|_| Failure::Closed)
}

// Skips notifications and refuses server requests until the reply to `id`.
async fn reply(
    lines: &mut Lines<BufReader<ChildStdout>>,
    stdin: &mut ChildStdin,
    id: i64,
) -> Result<Value, Failure> {
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(message_id) = message.get("id") else {
            continue;
        };
        if message.get("method").is_some() {
            let refusal = json!({
                "id": message_id,
                "error": { "code": METHOD_NOT_FOUND, "message": "Kune doesn't handle this here" },
            });
            send(stdin, &refusal).await?;
            continue;
        }
        if message_id.as_i64() != Some(id) {
            continue;
        }
        if let Some(error) = message.get("error") {
            let text = error.get("message").and_then(Value::as_str);
            return Err(Failure::Rpc(
                text.unwrap_or("Codex refused the request.").into(),
            ));
        }
        return Ok(message.get("result").cloned().unwrap_or(Value::Null));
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
    #[ignore = "runs this machine's codex"]
    async fn the_real_cli_answers() {
        let binary = which::which("codex").expect("codex on PATH");
        assert!(version(&binary).await.is_some());
        account(&binary).await.unwrap();
    }
}
