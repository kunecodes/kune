//! A harness that plays scripted turns, for tests.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use protocol::{
    Approval, ApprovalDecision, ApprovalId, ContentBlock, EndReason, HarnessId, HarnessInfo, Item,
    ItemId, ItemKind, ItemStatus, SessionId, ThreadDelta, ThreadEvent, Timestamp, ToolCall,
    ToolKind, TurnId, TurnOutcome, Usage,
};
use tokio::sync::mpsc;

use super::{Harness, HarnessError, HarnessInput, HarnessOutput, HarnessSession, StartOptions};

/// What the fake does within a turn, in order.
#[derive(Clone, Debug)]
pub enum FakeStep {
    /// An assistant message, streamed as one `Text` delta per word.
    Text(String),
    /// A tool call whose output arrives as one `ToolOutput` delta.
    ToolCall {
        name: String,
        input: serde_json::Value,
        output: String,
    },
    /// Requests an approval and waits for the decision. An interrupt denies it and ends the
    /// turn as `Interrupted`.
    Approval { title: String },
    /// Waits until interrupted (the turn ends as `Interrupted`) or stopped.
    Hang,
    /// Reports the harness's own session ID as `SessionInfo`.
    SessionId(String),
    /// The process dies with this exit code.
    Crash { code: i32 },
}

/// Each user message plays the next scripted turn, or a one-line reply once the script runs out.
/// Every turn starts with `TurnStarted` and the user's message, and ends with `TurnCompleted`
/// (usage: 1 input token, 1 output token) unless it was interrupted, crashed or stopped.
pub struct FakeHarness {
    state: Arc<Mutex<FakeState>>,
}

#[derive(Default)]
struct FakeState {
    turns: VecDeque<Vec<FakeStep>>,
    starts: Vec<StartOptions>,
    inputs: Vec<HarnessInput>,
}

impl FakeHarness {
    pub const NAME: &str = "Fake";
    pub const DEFAULT_REPLY: &str = "Done.";

    pub fn id() -> HarnessId {
        HarnessId::new("fake")
    }

    pub fn new() -> Self {
        Self {
            state: Arc::default(),
        }
    }

    /// Adds a turn to the end of the script, shared by every session.
    pub fn push_turn(&self, steps: impl IntoIterator<Item = FakeStep>) {
        let mut state = self.state.lock().unwrap();
        state.turns.push_back(steps.into_iter().collect());
    }

    /// Every `start` call so far.
    pub fn starts(&self) -> Vec<StartOptions> {
        self.state.lock().unwrap().starts.clone()
    }

    /// Every input received so far, across sessions.
    pub fn inputs(&self) -> Vec<HarnessInput> {
        self.state.lock().unwrap().inputs.clone()
    }
}

impl Default for FakeHarness {
    fn default() -> Self {
        Self::new()
    }
}

impl Harness for FakeHarness {
    fn info(&self) -> HarnessInfo {
        HarnessInfo {
            id: Self::id(),
            name: Self::NAME.to_owned(),
            available: true,
            version: Some("0.0.0".into()),
        }
    }

    fn start(&self, opts: StartOptions) -> Result<HarnessSession, HarnessError> {
        self.state.lock().unwrap().starts.push(opts.clone());
        let (input_tx, input_rx) = mpsc::channel(16);
        let (output_tx, output_rx) = mpsc::channel(256);
        let session = Session {
            id: opts.session_id,
            state: self.state.clone(),
            input: input_rx,
            output: output_tx,
        };
        tokio::spawn(session.run());
        Ok(HarnessSession {
            input: input_tx,
            output: output_rx,
        })
    }
}

/// The receiver is gone or the session ended.
struct Ended;

enum Wait {
    Resolved(ApprovalDecision),
    Interrupted,
}

struct Session {
    id: SessionId,
    state: Arc<Mutex<FakeState>>,
    input: mpsc::Receiver<HarnessInput>,
    output: mpsc::Sender<HarnessOutput>,
}

impl Session {
    async fn run(mut self) {
        while let Some(input) = self.recv().await {
            let result = match input {
                HarnessInput::UserMessage(content) => self.turn(content).await,
                HarnessInput::Stop => Err(self.exit(EndReason::Stopped).await),
                HarnessInput::Interrupt | HarnessInput::ResolveApproval { .. } => Ok(()),
            };
            if result.is_err() {
                return;
            }
        }
    }

    async fn recv(&mut self) -> Option<HarnessInput> {
        let input = self.input.recv().await?;
        self.state.lock().unwrap().inputs.push(input.clone());
        Some(input)
    }

    async fn turn(&mut self, content: Vec<ContentBlock>) -> Result<(), Ended> {
        let steps = self
            .state
            .lock()
            .unwrap()
            .turns
            .pop_front()
            .unwrap_or_else(|| vec![FakeStep::Text(FakeHarness::DEFAULT_REPLY.into())]);
        let turn_id = TurnId::generate();
        self.event(ThreadEvent::TurnStarted {
            turn_id,
            session_id: self.id,
            at: Timestamp::now(),
        })
        .await?;
        let message = self.item(
            turn_id,
            ItemStatus::Completed,
            ItemKind::UserMessage { content },
        );
        self.event(ThreadEvent::ItemCompleted(message)).await?;

        for step in steps {
            match step {
                FakeStep::Text(text) => self.text(turn_id, text).await?,
                FakeStep::ToolCall {
                    name,
                    input,
                    output,
                } => self.tool_call(turn_id, name, input, output).await?,
                FakeStep::Approval { title } => {
                    if !self.approval(title).await? {
                        return self.complete(turn_id, TurnOutcome::Interrupted).await;
                    }
                }
                FakeStep::Hang => {
                    self.wait(None).await?;
                    return self.complete(turn_id, TurnOutcome::Interrupted).await;
                }
                FakeStep::SessionId(id) => {
                    let info = HarnessOutput::SessionInfo {
                        harness_session_id: Some(id),
                        model: None,
                    };
                    self.send(info).await?
                }
                FakeStep::Crash { code } => {
                    let reason = EndReason::Crashed {
                        code: Some(code),
                        message: None,
                    };
                    return Err(self.exit(reason).await);
                }
            }
        }
        self.complete(turn_id, TurnOutcome::Completed).await
    }

    async fn text(&mut self, turn_id: TurnId, text: String) -> Result<(), Ended> {
        let started = self.item(
            turn_id,
            ItemStatus::InProgress,
            ItemKind::AssistantMessage {
                text: String::new(),
            },
        );
        let item_id = started.id;
        self.event(ThreadEvent::ItemStarted(started.clone()))
            .await?;
        for word in text.split_inclusive(' ') {
            let delta = ThreadDelta::Text {
                item_id,
                text: word.to_owned(),
            };
            self.send(HarnessOutput::Delta(delta)).await?;
        }
        let completed = Item {
            status: ItemStatus::Completed,
            kind: ItemKind::AssistantMessage { text },
            ..started
        };
        self.event(ThreadEvent::ItemCompleted(completed)).await
    }

    async fn tool_call(
        &mut self,
        turn_id: TurnId,
        name: String,
        input: serde_json::Value,
        output: String,
    ) -> Result<(), Ended> {
        let call = ToolCall {
            title: name.clone(),
            name,
            tool: ToolKind::Other,
            input,
            output: None,
        };
        let started = self.item(
            turn_id,
            ItemStatus::InProgress,
            ItemKind::ToolCall(call.clone()),
        );
        let item_id = started.id;
        self.event(ThreadEvent::ItemStarted(started.clone()))
            .await?;
        let delta = ThreadDelta::ToolOutput {
            item_id,
            chunk: output.clone(),
        };
        self.send(HarnessOutput::Delta(delta)).await?;
        let completed = Item {
            status: ItemStatus::Completed,
            kind: ItemKind::ToolCall(ToolCall {
                output: Some(output),
                ..call
            }),
            ..started
        };
        self.event(ThreadEvent::ItemCompleted(completed)).await
    }

    /// Returns `false` if the turn was interrupted instead.
    async fn approval(&mut self, title: String) -> Result<bool, Ended> {
        let approval_id = ApprovalId::generate();
        let approval = Approval {
            id: approval_id,
            session_id: self.id,
            item_id: None,
            title,
            detail: None,
            requested_at: Timestamp::now(),
        };
        self.event(ThreadEvent::ApprovalRequested(approval)).await?;
        let (decision, resolved) = match self.wait(Some(approval_id)).await? {
            Wait::Resolved(decision) => (decision, true),
            Wait::Interrupted => (ApprovalDecision::Deny, false),
        };
        self.event(ThreadEvent::ApprovalResolved {
            approval_id,
            decision,
            at: Timestamp::now(),
        })
        .await?;
        Ok(resolved)
    }

    /// Waits for an interrupt, or for the decision on `approval`. A stop exits the session.
    async fn wait(&mut self, approval: Option<ApprovalId>) -> Result<Wait, Ended> {
        loop {
            match self.recv().await.ok_or(Ended)? {
                HarnessInput::Interrupt => return Ok(Wait::Interrupted),
                HarnessInput::Stop => return Err(self.exit(EndReason::Stopped).await),
                HarnessInput::ResolveApproval {
                    approval_id,
                    decision,
                } if Some(approval_id) == approval => return Ok(Wait::Resolved(decision)),
                HarnessInput::ResolveApproval { .. } | HarnessInput::UserMessage(_) => {}
            }
        }
    }

    async fn complete(&mut self, turn_id: TurnId, outcome: TurnOutcome) -> Result<(), Ended> {
        self.event(ThreadEvent::TurnCompleted {
            turn_id,
            outcome,
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
                ..Usage::default()
            },
            at: Timestamp::now(),
        })
        .await
    }

    async fn exit(&mut self, reason: EndReason) -> Ended {
        let _ = self.send(HarnessOutput::Exited(reason)).await;
        Ended
    }

    fn item(&self, turn_id: TurnId, status: ItemStatus, kind: ItemKind) -> Item {
        Item {
            id: ItemId::generate(),
            session_id: self.id,
            turn_id: Some(turn_id),
            status,
            created_at: Timestamp::now(),
            kind,
        }
    }

    async fn event(&self, event: ThreadEvent) -> Result<(), Ended> {
        self.send(HarnessOutput::Event(event)).await
    }

    async fn send(&self, output: HarnessOutput) -> Result<(), Ended> {
        self.output.send(output).await.map_err(|_| Ended)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use protocol::ThreadId;

    use super::*;

    fn start(fake: &FakeHarness) -> HarnessSession {
        fake.start(StartOptions {
            session_id: SessionId::generate(),
            thread_id: ThreadId::generate(),
            cwd: PathBuf::from("/"),
            resume: None,
            model: None,
        })
        .unwrap()
    }

    fn user(text: &str) -> HarnessInput {
        HarnessInput::UserMessage(vec![ContentBlock::Text { text: text.into() }])
    }

    async fn collect_turn(session: &mut HarnessSession) -> Vec<HarnessOutput> {
        let mut outputs = Vec::new();
        while let Some(output) = session.output.recv().await {
            let done = matches!(
                output,
                HarnessOutput::Event(ThreadEvent::TurnCompleted { .. }) | HarnessOutput::Exited(_)
            );
            outputs.push(output);
            if done {
                break;
            }
        }
        outputs
    }

    #[tokio::test]
    async fn plays_a_scripted_turn() {
        let fake = FakeHarness::new();
        fake.push_turn([
            FakeStep::SessionId("abc".into()),
            FakeStep::Text("hello there".into()),
        ]);
        let mut session = start(&fake);
        session.input.send(user("hi")).await.unwrap();
        let outputs = collect_turn(&mut session).await;

        let kinds: Vec<&str> = outputs
            .iter()
            .map(|o| match o {
                HarnessOutput::Event(ThreadEvent::TurnStarted { .. }) => "turn_started",
                HarnessOutput::Event(ThreadEvent::ItemStarted(_)) => "item_started",
                HarnessOutput::Event(ThreadEvent::ItemCompleted(_)) => "item_completed",
                HarnessOutput::Event(ThreadEvent::TurnCompleted { .. }) => "turn_completed",
                HarnessOutput::Delta(_) => "delta",
                HarnessOutput::SessionInfo { .. } => "session_id",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "turn_started",
                "item_completed",
                "session_id",
                "item_started",
                "delta",
                "delta",
                "item_completed",
                "turn_completed"
            ]
        );
        assert_eq!(fake.starts().len(), 1);
    }

    #[tokio::test]
    async fn waits_for_approval_and_interrupts() {
        let fake = FakeHarness::new();
        fake.push_turn([FakeStep::Approval {
            title: "Run it?".into(),
        }]);
        fake.push_turn([FakeStep::Hang]);
        let mut session = start(&fake);

        session.input.send(user("go")).await.unwrap();
        let approval_id = loop {
            if let Some(HarnessOutput::Event(ThreadEvent::ApprovalRequested(approval))) =
                session.output.recv().await
            {
                break approval.id;
            }
        };
        session
            .input
            .send(HarnessInput::ResolveApproval {
                approval_id,
                decision: ApprovalDecision::Allow,
            })
            .await
            .unwrap();
        let outputs = collect_turn(&mut session).await;
        assert!(matches!(
            outputs.last(),
            Some(HarnessOutput::Event(ThreadEvent::TurnCompleted {
                outcome: TurnOutcome::Completed,
                ..
            }))
        ));

        session.input.send(user("wait")).await.unwrap();
        session.input.send(HarnessInput::Interrupt).await.unwrap();
        let outputs = collect_turn(&mut session).await;
        assert!(matches!(
            outputs.last(),
            Some(HarnessOutput::Event(ThreadEvent::TurnCompleted {
                outcome: TurnOutcome::Interrupted,
                ..
            }))
        ));

        session.input.send(HarnessInput::Stop).await.unwrap();
        assert_eq!(
            session.output.recv().await,
            Some(HarnessOutput::Exited(EndReason::Stopped))
        );
        assert_eq!(session.output.recv().await, None);
    }
}
