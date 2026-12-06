mod driver;
mod models;
mod normalize;

use std::process::{ExitStatus, Stdio};

use kune_proto::{AgentEvent, DoneStatus};
use tokio::{
    io::{AsyncRead, AsyncReadExt, BufReader},
    sync::mpsc,
};

use crate::{
    Harness, HarnessError, ModelsFuture, Session, StartRequest,
    claude::driver::{Driver, Ended},
    process,
};

const NAME: &str = "claude";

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
