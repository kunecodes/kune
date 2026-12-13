use protocol::{
    ContentBlock, EndReason, HarnessId, HarnessInfo, Item, ItemKind, ItemStatus, SessionId,
    ThreadDelta, ThreadEvent, Timestamp, TurnId, TurnOutcome, Usage,
};
use tokio::sync::mpsc;

use super::{Harness, HarnessError, HarnessInput, HarnessOutput, HarnessSession, StartOptions};

pub struct FakeHarness {
    reply: String,
}

impl FakeHarness {
    pub const NAME: &str = "Fake";
    pub const DEFAULT_REPLY: &str = "Done.";

    pub fn id() -> HarnessId {
        HarnessId::new("fake")
    }

    pub fn new() -> Self {
        Self::with_reply(Self::DEFAULT_REPLY)
    }

    pub fn with_reply(reply: impl Into<String>) -> Self {
        Self {
            reply: reply.into(),
        }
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

    fn start(&self, options: StartOptions) -> Result<HarnessSession, HarnessError> {
        let (session, io) = HarnessSession::pair();
        let script = Script {
            session_id: options.session_id,
            reply: self.reply.clone(),
            output: io.output,
        };
        tokio::spawn(script.run(io.input));
        Ok(session)
    }
}

/// The host stopped listening.
struct Gone;

struct Script {
    session_id: SessionId,
    reply: String,
    output: mpsc::Sender<HarnessOutput>,
}

impl Script {
    async fn run(self, mut input: mpsc::Receiver<HarnessInput>) {
        while let Some(input) = input.recv().await {
            let result = match input {
                HarnessInput::UserMessage(content) => self.turn(content).await,
                HarnessInput::Stop => {
                    let _ = self.send(HarnessOutput::Exited(EndReason::Stopped)).await;
                    return;
                }
                HarnessInput::Interrupt | HarnessInput::ResolveApproval { .. } => Ok(()),
            };
            if result.is_err() {
                return;
            }
        }
    }

    async fn turn(&self, content: Vec<ContentBlock>) -> Result<(), Gone> {
        let turn_id = TurnId::generate();
        self.event(ThreadEvent::TurnStarted {
            turn_id,
            session_id: self.session_id,
            at: Timestamp::now(),
        })
        .await?;
        let message = self.item(
            turn_id,
            ItemStatus::Completed,
            ItemKind::UserMessage { content },
        );
        self.event(ThreadEvent::ItemCompleted(message)).await?;

        let started = self.item(
            turn_id,
            ItemStatus::InProgress,
            ItemKind::AssistantMessage {
                text: String::new(),
            },
        );
        self.event(ThreadEvent::ItemStarted(started.clone()))
            .await?;
        for word in self.reply.split_inclusive(' ') {
            let delta = ThreadDelta::Text {
                item_id: started.id,
                text: word.to_owned(),
            };
            self.send(HarnessOutput::Delta(delta)).await?;
        }
        let completed = Item {
            status: ItemStatus::Completed,
            kind: ItemKind::AssistantMessage {
                text: self.reply.clone(),
            },
            ..started
        };
        self.event(ThreadEvent::ItemCompleted(completed)).await?;

        self.event(ThreadEvent::TurnCompleted {
            turn_id,
            outcome: TurnOutcome::Completed,
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
                ..Usage::default()
            },
            at: Timestamp::now(),
        })
        .await
    }

    fn item(&self, turn_id: TurnId, status: ItemStatus, kind: ItemKind) -> Item {
        Item::new(self.session_id, Some(turn_id), status, kind)
    }

    async fn event(&self, event: ThreadEvent) -> Result<(), Gone> {
        self.send(HarnessOutput::Event(event)).await
    }

    async fn send(&self, output: HarnessOutput) -> Result<(), Gone> {
        self.output.send(output).await.map_err(|_| Gone)
    }
}

#[cfg(test)]
mod tests {
    use protocol::{Seq, ThreadId, ThreadState};

    use super::*;

    fn start(harness: &FakeHarness) -> (StartOptions, HarnessSession) {
        let options = StartOptions {
            session_id: SessionId::generate(),
            thread_id: ThreadId::generate(),
            cwd: std::env::temp_dir(),
            resume: None,
            model: None,
        };
        let session = harness.start(options.clone()).unwrap();
        (options, session)
    }

    fn text(text: &str) -> Vec<ContentBlock> {
        vec![ContentBlock::Text { text: text.into() }]
    }

    async fn play_turn(session: &mut HarnessSession, state: &mut ThreadState) {
        loop {
            match session.output.recv().await.expect("session ended") {
                HarnessOutput::Event(event) => {
                    let done = matches!(event, ThreadEvent::TurnCompleted { .. });
                    state.apply(state.seq.next(), &event).unwrap();
                    if done {
                        return;
                    }
                }
                HarnessOutput::Delta(delta) => {
                    assert!(state.apply_delta(&delta));
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn a_message_plays_a_turn_that_reduces_into_thread_state() {
        let harness = FakeHarness::with_reply("Hello there friend");
        let (options, mut session) = start(&harness);
        let mut state = ThreadState::new(options.thread_id);

        session
            .input
            .send(HarnessInput::UserMessage(text("hi")))
            .await
            .unwrap();
        play_turn(&mut session, &mut state).await;

        assert_eq!(state.seq, Seq(5));
        assert_eq!(state.active_turn, None);
        assert_eq!(state.usage.input_tokens, 1);
        let kinds: Vec<_> = state.items.iter().map(|i| &i.kind).collect();
        assert_eq!(
            kinds,
            [
                &ItemKind::UserMessage {
                    content: text("hi")
                },
                &ItemKind::AssistantMessage {
                    text: "Hello there friend".into()
                },
            ]
        );
        assert!(
            state.items.iter().all(|i| {
                i.session_id == options.session_id && i.status == ItemStatus::Completed
            })
        );

        session
            .input
            .send(HarnessInput::UserMessage(text("again")))
            .await
            .unwrap();
        play_turn(&mut session, &mut state).await;
        assert_eq!(state.items.len(), 4);
        assert_eq!(state.usage.input_tokens, 2);
    }

    #[tokio::test]
    async fn stop_exits_as_stopped() {
        let (_, mut session) = start(&FakeHarness::new());
        session.input.send(HarnessInput::Interrupt).await.unwrap();
        session.input.send(HarnessInput::Stop).await.unwrap();
        assert_eq!(
            session.output.recv().await,
            Some(HarnessOutput::Exited(EndReason::Stopped))
        );
        assert_eq!(session.output.recv().await, None);
    }

    #[tokio::test]
    async fn dropping_the_input_ends_the_session() {
        let (_, HarnessSession { input, mut output }) = start(&FakeHarness::new());
        drop(input);
        assert_eq!(output.recv().await, None);
    }

    #[test]
    fn info() {
        let info = FakeHarness::new().info();
        assert_eq!(info.id, FakeHarness::id());
        assert!(info.available);
    }
}
