use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use protocol::HarnessAccount;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

use super::{models::Catalog, wire};
use crate::harness::{
    HarnessError, SignIn,
    cli::{self, Printed, parse_version, sign_in_page, signed_in},
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
// What the CLI prints once it has shown the sign-in page.
const WAITING: &str = "Waiting for the sign-in to finish...";

// It would otherwise replace itself while it runs.
pub(super) fn command(binary: &Path) -> Command {
    let mut command = cli::command(binary);
    command
        .arg("--no-auto-update")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

// In a project of the user's. Adding it to Kune is what trusts it: otherwise Grok loads neither its
// skills nor its `AGENTS.md`. Nothing is saved, so Grok on its own still asks.
pub(super) fn command_in(binary: &Path, project: &Path) -> Command {
    let mut command = command(binary);
    command.current_dir(project).env("GROK_FOLDER_TRUST", "0");
    command
}

pub(super) async fn version(binary: &Path) -> Option<String> {
    let printed = (run(command(binary), &["--version"], PROBE_TIMEOUT).await).ok()?;
    parse_version(&printed)
}

async fn run(
    mut command: Command,
    args: &[&str],
    timeout: Duration,
) -> Result<String, HarnessError> {
    command.args(args);
    let output = match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(failed(format!("Couldn't run Grok: {error}"))),
        Err(_) => return Err(failed("Grok didn't answer in time.")),
    };
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(failed(cli::complaint("Grok", &output))),
    }
}

pub(super) async fn read_json(binary: &Path, args: &[&str]) -> Result<Value, HarnessError> {
    read_from(command(binary), args).await
}

pub(super) async fn read_from(command: Command, args: &[&str]) -> Result<Value, HarnessError> {
    let printed = run(command, args, PROBE_TIMEOUT).await?;
    serde_json::from_str(printed.trim()).map_err(|_| failed("Couldn't read what Grok answered."))
}

fn failed(message: impl Into<String>) -> HarnessError {
    HarnessError::Failed(message.into())
}

pub(super) async fn sign_out(binary: PathBuf) -> Result<(), HarnessError> {
    run(command(&binary), &["logout"], PROBE_TIMEOUT)
        .await
        .map(drop)
}

pub(super) async fn update(binary: PathBuf) -> Result<(), HarnessError> {
    run(command(&binary), &["update"], UPDATE_TIMEOUT)
        .await
        .map(drop)
}

pub(super) async fn latest_version(binary: PathBuf) -> Result<Option<String>, HarnessError> {
    let answer = read_json(&binary, &["update", "--check", "--json"]).await?;
    Ok(answer["latestVersion"].as_str().and_then(parse_version))
}

// The CLI waits until the page it shows is through; there's no code to bring back.
pub(super) async fn sign_in(binary: PathBuf) -> Result<SignIn, HarnessError> {
    let mut child = command(&binary)
        .arg("login")
        .spawn()
        .map_err(|error| failed(format!("Couldn't run Grok: {error}")))?;
    let printed = Printed::collect(&mut child);
    let url = sign_in_page(&mut child, &printed, "Grok").await?;
    Ok(SignIn {
        url: Some(url),
        code: None,
        done: Box::pin(signed_in(child, printed, WAITING)),
    })
}

pub(super) async fn account(binary: &Path) -> Result<HarnessAccount, HarnessError> {
    let answer = read_json(binary, &["whoami", "--format", "json"]).await?;
    parse_account(&answer).ok_or_else(|| failed("Couldn't read who's signed in."))
}

fn parse_account(answer: &Value) -> Option<HarnessAccount> {
    let signed_in = answer["isAuthenticated"].as_bool()?;
    let email = (answer["userInfo"]["email"].as_str())
        .filter(|email| signed_in && !email.is_empty())
        .map(str::to_owned);
    Some(HarnessAccount {
        signed_in,
        email,
        ..HarnessAccount::default()
    })
}

// The models as a session would offer them, from an agent of its own that never opens one.
// Signed out there are none to list.
pub(super) async fn models(binary: &Path) -> Result<Catalog, String> {
    match tokio::time::timeout(PROBE_TIMEOUT, list_models(binary)).await {
        Ok(listed) => listed,
        Err(_) => Err("Grok didn't answer in time.".into()),
    }
}

async fn list_models(binary: &Path) -> Result<Catalog, String> {
    let mut command = command(binary);
    let mut child = command
        .args(["agent", "--no-leader", "stdio"])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Couldn't run Grok: {error}"))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("Couldn't talk to Grok.".into());
    };
    let mut lines = BufReader::new(stdout).lines();
    let mut ask = async |id: i64, method: &str, params: Value| -> Result<Value, String> {
        let line = format!("{}\n", wire::request(id, method, params));
        (stdin.write_all(line.as_bytes()).await).map_err(|error| error.to_string())?;
        stdin.flush().await.map_err(|error| error.to_string())?;
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("method").is_some() || message["id"] != id {
                continue;
            }
            return match message.get("error") {
                Some(error) => Err(wire::error_text(error)),
                None => Ok(message["result"].clone()),
            };
        }
        Err("Grok stopped before answering.".into())
    };
    let initialized = ask(0, "initialize", wire::initialize_params()).await?;
    let method = wire::sign_in_method(&initialized).ok_or("Grok isn't signed in.")?;
    ask(1, "authenticate", wire::authenticate_params(&method)).await?;
    let listed = ask(2, "_x.ai/models/list", json!({})).await?;
    let _ = child.start_kill();
    let catalog = Catalog::parse(&listed["result"]);
    match catalog.models.is_empty() {
        true => Err("Grok listed no models.".into()),
        false => Ok(catalog),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_account() {
        let signed_in = json!({
            "status": "authenticated",
            "isAuthenticated": true,
            "userInfo": { "email": "a@b.c", "userId": 1 },
        });
        let account = parse_account(&signed_in).unwrap();
        assert!(account.signed_in);
        assert_eq!(account.email.as_deref(), Some("a@b.c"));
        let signed_out = json!({ "isAuthenticated": false, "userInfo": null });
        assert!(!parse_account(&signed_out).unwrap().signed_in);
        assert_eq!(parse_account(&json!({})), None);
    }

    #[tokio::test]
    #[ignore = "runs this machine's grok"]
    async fn the_real_cli_answers() {
        let binary = which::which("grok").expect("grok on PATH");
        let latest = latest_version(binary.clone());
        let (latest, version, account, models) =
            tokio::join!(latest, version(&binary), account(&binary), models(&binary));
        assert!(latest.unwrap().is_some());
        assert!(version.is_some());
        assert!(account.unwrap().signed_in);
        assert!(models.unwrap().default.is_some());
    }
}
