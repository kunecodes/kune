mod driver;
mod models;
mod normalize;

use std::{
    path::PathBuf,
    process::{ExitStatus, Stdio},
    time::Duration,
};

use kune_proto::{AgentEvent, DoneStatus, HarnessInfo};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncReadExt, BufReader},
    sync::mpsc,
};

use crate::{
    Harness, HarnessError, InfoFuture, ModelsFuture, Session, StartRequest, UpdateFuture,
    claude::driver::{Driver, Ended},
    process, release,
};

const NAME: &str = "claude";
const PACKAGE: &str = "@anthropic-ai/claude-code";
const VERSION_TIMEOUT: Duration = Duration::from_secs(15);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub struct Claude;

impl Harness for Claude {
    fn id(&self) -> &'static str {
        NAME
    }

    fn start(&self, request: StartRequest) -> Result<Session, HarnessError> {
        let exe = process::find_on_path(NAME).ok_or(HarnessError::NotInstalled(NAME))?;
        let mut cmd = process::command(&exe);
        cmd.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-mode",
            request.permission_mode.as_str(),
            // Routes permission checks to us as `can_use_tool` control requests.
            "--permission-prompt-tool",
            "stdio",
            "--thinking-display",
            "summarized",
        ])
        .current_dir(&request.cwd)
        .env_remove("CLAUDECODE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        if let Some(session) = &request.resume {
            cmd.args(["--resume", session]);
        }
        cmd.args(models::args(&request.choice));

        let mut child = cmd.spawn().map_err(|e| HarnessError::Spawn(NAME, e))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = tokio::spawn(read_all(child.stderr.take().expect("piped stderr")));

        let (events_tx, events) = mpsc::unbounded_channel();
        let (input, input_rx) = mpsc::unbounded_channel();

        tokio::spawn(async move {
            let ended = Driver::new(stdin, events_tx.clone())
                .run(BufReader::new(stdout), input_rx)
                .await;
            if ended == Ended::Interrupted {
                let _ = child.start_kill();
            }
            let exit = child.wait().await.ok();

            let status = match ended {
                Ended::Idle => return,
                Ended::Interrupted => DoneStatus::Interrupted,
                Ended::Crashed => {
                    let stderr = stderr.await.unwrap_or_default();
                    let message = crash_message(exit, &stderr);
                    let _ = events_tx.send(AgentEvent::Error { message }.into());
                    DoneStatus::Failed
                }
            };
            let _ = events_tx.send(AgentEvent::Done { status }.into());
        });

        Ok(Session { events, input })
    }

    fn models(&self) -> ModelsFuture {
        Box::pin(models::list())
    }

    fn info(&self) -> InfoFuture {
        Box::pin(async {
            let Some(exe) = process::find_on_path(NAME) else {
                return HarnessInfo {
                    id: NAME.to_owned(),
                    path: None,
                    version: None,
                    latest: None,
                    update_available: false,
                    updatable: false,
                };
            };
            let installed = async {
                process::output(&exe, &["--version"], VERSION_TIMEOUT)
                    .await
                    .ok()
                    .and_then(|text| process::version(&text))
            };
            let (version, latest) =
                tokio::join!(installed, release::npm_version(PACKAGE, update_channel()));
            let update_available = matches!(
                (&version, &latest),
                (Some(version), Some(latest)) if release::is_newer(latest, version)
            );
            HarnessInfo {
                id: NAME.to_owned(),
                path: Some(exe.display().to_string()),
                version,
                latest,
                update_available,
                updatable: true,
            }
        })
    }

    // `claude update` checks for a newer release and installs it the way the CLI was installed.
    fn update(&self) -> UpdateFuture {
        Box::pin(async {
            let exe = process::find_on_path(NAME).ok_or(HarnessError::NotInstalled(NAME))?;
            process::output(&exe, &["update"], UPDATE_TIMEOUT)
                .await
                .map_err(|e| HarnessError::Update(NAME, e))
        })
    }
}

// `claude update` installs from the `autoUpdatesChannel` its settings name, so checks follow it too.
fn update_channel() -> &'static str {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".claude")));
    let stable = dir
        .and_then(|dir| std::fs::read_to_string(dir.join("settings.json")).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .is_some_and(|settings| settings["autoUpdatesChannel"] == "stable");
    if stable { "stable" } else { "latest" }
}

fn crash_message(exit: Option<ExitStatus>, stderr: &str) -> String {
    let code = exit
        .and_then(|status| status.code())
        .map_or("unknown".to_owned(), |code| code.to_string());
    let mut message = format!("claude exited unexpectedly (exit code {code})");
    if !stderr.trim().is_empty() {
        message.push('\n');
        message.push_str(stderr.trim());
    }
    message
}

async fn read_all(mut pipe: impl AsyncRead + Unpin) -> String {
    let mut text = String::new();
    let _ = pipe.read_to_string(&mut text).await;
    text
}
