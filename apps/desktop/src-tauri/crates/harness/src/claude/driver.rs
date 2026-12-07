use std::{collections::HashMap, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use kune_proto::{AgentEvent, Attachment, DoneStatus, PermissionMode};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
    time::Instant,
};

use crate::{
    Input, RunEvent,
    claude::normalize::{normalize, permission_id, with_answers},
};

// How long an interrupted turn gets to report its end before the process is killed.
const INTERRUPT_SETTLE: Duration = Duration::from_secs(5);
const DENIED: &str = "The user denied this";
const DISMISSED: &str = "The user dismissed the questions";
// Approving its call is approving the plan, which ends plan mode.
const EXIT_PLAN: &str = "ExitPlanMode";
// The API takes images up to 5 MB once base64-encoded.
const MAX_IMAGE_BYTES: usize = 3_750_000;

#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    // Output closed with no turn open.
    Idle,
    // Output closed mid-turn.
    Crashed,
    // An interrupted turn never reported its end, or output closed before it did.
    Interrupted,
}

// Speaks the CLI's stream-json protocol: prompts and control messages go in, frames come out.
pub struct Driver<W> {
    stdin: Option<W>,
    events: mpsc::UnboundedSender<RunEvent>,
    requests: u64,
    turn_open: bool,
    interrupt_deadline: Option<Instant>,
    // Open permission requests by id, with the tool and the input an allow sends back.
    pending: HashMap<String, (String, Value)>,
}

impl<W: AsyncWrite + Unpin> Driver<W> {
    pub fn new(stdin: W, events: mpsc::UnboundedSender<RunEvent>) -> Self {
        Self {
            stdin: Some(stdin),
            events,
            requests: 0,
            turn_open: false,
            interrupt_deadline: None,
            pending: HashMap::new(),
        }
    }

    pub async fn run(
        mut self,
        stdout: impl AsyncBufRead + Unpin,
        mut input: mpsc::UnboundedReceiver<Input>,
    ) -> Ended {
        self.control(json!({ "subtype": "initialize" })).await;
        let mut lines = stdout.lines();
        let mut listening = true;
        loop {
            let deadline = self.interrupt_deadline;
            tokio::select! {
                next = input.recv(), if listening => match next {
                    Some(next) => self.input(next).await,
                    // Closing stdin lets the CLI finish and exit; its output then ends the loop.
                    None => {
                        listening = false;
                        self.stdin = None;
                    }
                },
                line = lines.next_line() => match line {
                    Ok(Some(line)) => self.frame(&line),
                    _ => break,
                },
                _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                    return Ended::Interrupted;
                }
            }
        }
        match (self.turn_open, self.interrupt_deadline) {
            (false, _) => Ended::Idle,
            (true, None) => Ended::Crashed,
            (true, Some(_)) => Ended::Interrupted,
        }
    }

    async fn input(&mut self, input: Input) {
        match input {
            Input::Prompt { text, attachments } => {
                let content = content(text, &attachments).await;
                self.write(json!({
                    "type": "user",
                    "message": { "role": "user", "content": content },
                    "parent_tool_use_id": null,
                }))
                .await;
                self.turn_open = true;
            }
            Input::Interrupt => {
                if self.turn_open && self.interrupt_deadline.is_none() {
                    self.control(json!({ "subtype": "interrupt" })).await;
                    self.interrupt_deadline = Some(Instant::now() + INTERRUPT_SETTLE);
                }
            }
            Input::PermissionMode(mode) => {
                self.control(json!({ "subtype": "set_permission_mode", "mode": mode.as_str() }))
                    .await;
            }
            Input::Permission { id, allow } => {
                let Some((tool, tool_input)) = self.pending.remove(&id) else {
                    return;
                };
                let leaves_plan = allow && tool == EXIT_PLAN;
                let response = match (allow, leaves_plan) {
                    (true, true) => json!({
                        "behavior": "allow",
                        "updatedInput": tool_input,
                        "updatedPermissions": [{
                            "type": "setMode",
                            "mode": PermissionMode::Default.as_str(),
                            "destination": "session",
                        }],
                    }),
                    (true, false) => json!({ "behavior": "allow", "updatedInput": tool_input }),
                    (false, _) => json!({ "behavior": "deny", "message": DENIED }),
                };
                self.respond(&id, response).await;
                self.emit(AgentEvent::PermissionResolved { id, allowed: allow });
                if leaves_plan {
                    self.emit(AgentEvent::PermissionMode {
                        mode: PermissionMode::Default,
                    });
                }
            }
            Input::Answers { id, answers } => {
                let Some((_, tool_input)) = self.pending.remove(&id) else {
                    return;
                };
                let response = match &answers {
                    Some(answers) => json!({
                        "behavior": "allow",
                        "updatedInput": with_answers(&tool_input, answers),
                    }),
                    None => json!({ "behavior": "deny", "message": DISMISSED }),
                };
                self.respond(&id, response).await;
                self.emit(AgentEvent::QuestionsAnswered { id, answers });
            }
        }
    }

    fn frame(&mut self, line: &str) {
        let Ok(frame) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if let Some(id) = permission_id(&frame) {
            let request = &frame["request"];
            let tool = request["tool_name"].as_str().unwrap_or_default().to_owned();
            self.pending
                .insert(id.to_owned(), (tool, request["input"].clone()));
        }
        let interrupted = self.interrupt_deadline.is_some();
        for event in normalize(&frame) {
            let event = match event {
                // An interrupted turn's result reports an error; stopping isn't one.
                RunEvent::Agent(AgentEvent::Error { .. }) if interrupted => continue,
                RunEvent::Agent(AgentEvent::Done { .. }) if interrupted => AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                }
                .into(),
                event => event,
            };
            let _ = self.events.send(event);
        }
        if frame["type"] == "result" {
            self.turn_open = false;
            self.interrupt_deadline = None;
            self.pending.clear();
        }
    }

    fn emit(&self, event: AgentEvent) {
        let _ = self.events.send(event.into());
    }

    async fn control(&mut self, request: Value) {
        self.requests += 1;
        let request_id = format!("kune-{}", self.requests);
        self.write(json!({
            "type": "control_request",
            "request_id": request_id,
            "request": request,
        }))
        .await;
    }

    async fn respond(&mut self, request_id: &str, response: Value) {
        self.write(json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": request_id, "response": response },
        }))
        .await;
    }

    async fn write(&mut self, message: Value) {
        let Some(pipe) = self.stdin.as_mut() else {
            return;
        };
        let mut line = message.to_string();
        line.push('\n');
        if pipe.write_all(line.as_bytes()).await.is_err() || pipe.flush().await.is_err() {
            self.stdin = None;
        }
    }
}

// Images it can see go in as image blocks; anything else, or an image too big to send, by path.
async fn content(text: String, attachments: &[Attachment]) -> Value {
    if attachments.is_empty() {
        return Value::String(text);
    }
    let mut images = Vec::new();
    let mut files = Vec::new();
    for attachment in attachments {
        let image = match &attachment.mime {
            Some(mime) => tokio::fs::read(&attachment.path)
                .await
                .ok()
                .filter(|bytes| bytes.len() <= MAX_IMAGE_BYTES)
                .map(|bytes| {
                    json!({
                        "type": "image",
                        "source": { "type": "base64", "media_type": mime, "data": STANDARD.encode(bytes) },
                    })
                }),
            None => None,
        };
        match image {
            Some(image) => images.push(image),
            None => files.push(format!("- {}", attachment.path)),
        }
    }
    let mut text = text;
    if !files.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str("Attached files:\n");
        text.push_str(&files.join("\n"));
    }
    let mut blocks = images;
    if !text.is_empty() {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    Value::Array(blocks)
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{BufReader, DuplexStream, Lines, duplex},
        task::JoinHandle,
    };

    use super::*;

    // The CLI's side of a driven session.
    struct Cli {
        stdout: Option<DuplexStream>,
        stdin: Lines<BufReader<DuplexStream>>,
        input: mpsc::UnboundedSender<Input>,
        events: mpsc::UnboundedReceiver<RunEvent>,
        run: JoinHandle<Ended>,
    }

    impl Cli {
        async fn start() -> Self {
            let (stdout, driver_stdout) = duplex(1 << 16);
            let (driver_stdin, stdin) = duplex(1 << 16);
            let (events_tx, events) = mpsc::unbounded_channel();
            let (input, input_rx) = mpsc::unbounded_channel();
            let run = tokio::spawn(
                Driver::new(driver_stdin, events_tx).run(BufReader::new(driver_stdout), input_rx),
            );
            let mut cli = Self {
                stdout: Some(stdout),
                stdin: BufReader::new(stdin).lines(),
                input,
                events,
                run,
            };
            assert_eq!(cli.read().await["request"]["subtype"], "initialize");
            cli
        }

        async fn read(&mut self) -> Value {
            let line = self.stdin.next_line().await.unwrap().unwrap();
            serde_json::from_str(&line).unwrap()
        }

        async fn emit(&mut self, frame: Value) {
            let pipe = self.stdout.as_mut().unwrap();
            pipe.write_all(format!("{frame}\n").as_bytes())
                .await
                .unwrap();
        }

        async fn event(&mut self) -> AgentEvent {
            match self.events.recv().await.unwrap() {
                RunEvent::Agent(event) => event,
                RunEvent::Session(id) => panic!("unexpected session {id}"),
            }
        }

        async fn prompt(&mut self, text: &str) {
            self.input
                .send(Input::Prompt {
                    text: text.into(),
                    attachments: Vec::new(),
                })
                .unwrap();
            assert_eq!(self.read().await["message"]["content"], text);
        }

        async fn ask(&mut self, id: &str, tool: &str, input: Value) {
            self.emit(json!({
                "type": "control_request",
                "request_id": id,
                "request": { "subtype": "can_use_tool", "tool_name": tool, "input": input },
            }))
            .await;
        }

        async fn end(mut self) -> Ended {
            self.stdout = None;
            self.run.await.unwrap()
        }
    }

    #[tokio::test]
    async fn permissions_are_answered_with_the_tool_input() {
        let mut cli = Cli::start().await;
        cli.prompt("list files").await;

        cli.ask("r1", "Bash", json!({ "command": "ls" })).await;
        assert!(
            matches!(cli.event().await, AgentEvent::PermissionRequest { id, .. } if id == "r1")
        );
        cli.input
            .send(Input::Permission {
                id: "r1".into(),
                allow: true,
            })
            .unwrap();
        let reply = cli.read().await["response"].take();
        assert_eq!(reply["request_id"], "r1");
        assert_eq!(
            reply["response"],
            json!({ "behavior": "allow", "updatedInput": { "command": "ls" } })
        );
        assert!(matches!(
            cli.event().await,
            AgentEvent::PermissionResolved { allowed: true, .. }
        ));

        cli.ask("r2", "Bash", json!({ "command": "rm -r build" }))
            .await;
        cli.event().await;
        cli.input
            .send(Input::Permission {
                id: "r2".into(),
                allow: false,
            })
            .unwrap();
        assert_eq!(cli.read().await["response"]["response"]["behavior"], "deny");
        assert!(matches!(
            cli.event().await,
            AgentEvent::PermissionResolved { allowed: false, .. }
        ));
    }

    #[tokio::test]
    async fn the_mode_switches_live_and_an_approved_plan_ends_plan_mode() {
        let mut cli = Cli::start().await;
        cli.input
            .send(Input::PermissionMode(PermissionMode::Plan))
            .unwrap();
        assert_eq!(
            cli.read().await["request"],
            json!({ "subtype": "set_permission_mode", "mode": "plan" })
        );

        cli.prompt("plan it").await;
        cli.ask("r1", EXIT_PLAN, json!({ "plan": "1. do it" }))
            .await;
        cli.event().await;
        cli.input
            .send(Input::Permission {
                id: "r1".into(),
                allow: true,
            })
            .unwrap();
        let reply = cli.read().await["response"]["response"].take();
        assert_eq!(reply["updatedPermissions"][0]["mode"], "default");
        cli.event().await;
        assert!(matches!(
            cli.event().await,
            AgentEvent::PermissionMode {
                mode: PermissionMode::Default
            }
        ));
    }

    #[tokio::test]
    async fn questions_are_answered_by_question_text() {
        let mut cli = Cli::start().await;
        cli.prompt("set it up").await;

        let questions = json!({ "questions": [
            { "header": "DB", "question": "Which db?", "options": [{ "label": "SQLite", "description": "local" }, "Postgres"] },
            { "question": "Extras?", "options": ["Auth", "Logs"], "multiSelect": true },
        ] });
        cli.ask("r1", "AskUserQuestion", questions.clone()).await;
        let AgentEvent::Questions {
            id,
            questions: asked,
        } = cli.event().await
        else {
            panic!("expected questions");
        };
        assert_eq!(id, "r1");
        assert_eq!(
            (
                asked[0].options[0].description.as_str(),
                asked[0].options[1].label.as_str()
            ),
            ("local", "Postgres")
        );
        assert!(asked[1].multi_select);

        let answers = vec!["SQLite".to_owned(), "Auth, Logs".to_owned()];
        cli.input
            .send(Input::Answers {
                id,
                answers: Some(answers),
            })
            .unwrap();
        let updated = cli.read().await["response"]["response"]["updatedInput"].take();
        assert_eq!(
            updated["answers"],
            json!({ "Which db?": "SQLite", "Extras?": "Auth, Logs" })
        );
        assert_eq!(updated["questions"], questions["questions"]);
        assert!(matches!(
            cli.event().await,
            AgentEvent::QuestionsAnswered {
                answers: Some(_),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn images_go_inline_and_other_files_by_path() {
        let dir = std::env::temp_dir().join(format!("kune-driver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("shot.png");
        std::fs::write(&image, [1u8, 2, 3]).unwrap();
        let image = image.to_string_lossy().into_owned();
        let missing = dir.join("gone.png").to_string_lossy().into_owned();

        let mut cli = Cli::start().await;
        cli.input
            .send(Input::Prompt {
                text: "look".into(),
                attachments: vec![
                    Attachment::from_path(image),
                    Attachment::from_path("/repo/notes.md"),
                    Attachment::from_path(missing.clone()),
                ],
            })
            .unwrap();
        let content = cli.read().await["message"]["content"].take();
        assert_eq!(
            content[0]["source"],
            json!({ "type": "base64", "media_type": "image/png", "data": "AQID" })
        );
        assert_eq!(
            content[1]["text"],
            format!("look\n\nAttached files:\n- /repo/notes.md\n- {missing}")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_interrupted_turn_ends_stopped_not_failed() {
        let mut cli = Cli::start().await;
        cli.prompt("long task").await;

        cli.input.send(Input::Interrupt).unwrap();
        assert_eq!(cli.read().await["request"]["subtype"], "interrupt");
        cli.emit(json!({ "type": "result", "is_error": true, "result": "aborted" }))
            .await;
        assert!(matches!(
            cli.event().await,
            AgentEvent::Done {
                status: DoneStatus::Interrupted
            }
        ));

        assert_eq!(cli.end().await, Ended::Idle);
    }

    #[tokio::test(start_paused = true)]
    async fn how_a_run_ends_depends_on_the_open_turn() {
        let mut stalled = Cli::start().await;
        stalled.prompt("hang").await;
        stalled.input.send(Input::Interrupt).unwrap();
        assert_eq!(stalled.run.await.unwrap(), Ended::Interrupted);

        let mut crashed = Cli::start().await;
        crashed.prompt("crash").await;
        assert_eq!(crashed.end().await, Ended::Crashed);
    }
}
