use protocol::{
    ContentBlock, EndReason, HarnessId, HarnessInfo, Item, ItemKind, ItemStatus, SessionId,
    ThreadDelta, ThreadEvent, Timestamp, TurnId, TurnOutcome, Usage,
};
use tokio::sync::mpsc;

use super::{Harness, HarnessError, HarnessInput, HarnessOutput, HarnessSession, StartOptions};

pub struct FakeHarness {
    reply: String,
    hold: bool,
    ignore_stop: bool,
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
            hold: false,
            ignore_stop: false,
        }
    }

    // Turns stream the reply, then stay open until interrupted.
    pub fn holding(mut self) -> Self {
        self.hold = true;
        self
    }

    // Sessions only end when the host drops them.
    pub fn ignoring_stop(mut self) -> Self {
        self.ignore_stop = true;
        self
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
            hold: self.hold,
            ignore_stop: self.ignore_stop,
            input: io.input,
            output: io.output,
        };
        tokio::spawn(script.run());
        Ok(session)
    }
}

enum End {
    // The host stopped listening, or dropped the input.
    Gone,
    Stopped,
}

struct Script {
    session_id: SessionId,
    reply: String,
    hold: bool,
    ignore_stop: bool,
    input: mpsc::Receiver<HarnessInput>,
    output: mpsc::Sender<HarnessOutput>,
}

impl Script {
    async fn run(mut self) {
        let end = loop {
            let result = match self.input.recv().await {
                Some(HarnessInput::UserMessage(content)) => self.turn(content).await,
                Some(HarnessInput::Stop) if !self.ignore_stop => Err(End::Stopped),
                Some(_) => Ok(()),
                None => Err(End::Gone),
            };
            if let Err(end) = result {
                break end;
            }
        };
        if let End::Stopped = end {
            let _ = self.send(HarnessOutput::Exited(EndReason::Stopped)).await;
        }
    }

    async fn turn(&mut self, content: Vec<ContentBlock>) -> Result<(), End> {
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
        let (status, outcome) = if self.hold {
            self.wait_for_interrupt().await?;
            (ItemStatus::Interrupted, TurnOutcome::Interrupted)
        } else {
            (ItemStatus::Completed, TurnOutcome::Completed)
        };
        let completed = Item {
            status,
            kind: ItemKind::AssistantMessage {
                text: self.reply.clone(),
            },
            ..started
        };
        self.event(ThreadEvent::ItemCompleted(completed)).await?;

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

    async fn wait_for_interrupt(&mut self) -> Result<(), End> {
        loop {
            match self.input.recv().await {
                Some(HarnessInput::Interrupt) => return Ok(()),
                Some(HarnessInput::Stop) if !self.ignore_stop => return Err(End::Stopped),
                Some(_) => {}
                None => return Err(End::Gone),
            }
        }
    }

    fn item(&self, turn_id: TurnId, status: ItemStatus, kind: ItemKind) -> Item {
        Item::new(self.session_id, Some(turn_id), status, kind)
    }

    async fn event(&self, event: ThreadEvent) -> Result<(), End> {
        self.send(HarnessOutput::Event(event)).await
    }

    async fn send(&self, output: HarnessOutput) -> Result<(), End> {
        self.output.send(output).await.map_err(|_| End::Gone)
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
    async fn a_holding_turn_waits_for_an_interrupt() {
        let harness = FakeHarness::with_reply("Working on it").holding();
        let (options, mut session) = start(&harness);
        let mut state = ThreadState::new(options.thread_id);
        session
            .input
            .send(HarnessInput::UserMessage(text("hi")))
            .await
            .unwrap();
        while state.items.len() < 2
            || state.items[1].kind
                != (ItemKind::AssistantMessage {
                    text: "Working on it".into(),
                })
        {
            match session.output.recv().await.unwrap() {
                HarnessOutput::Event(event) => state.apply(state.seq.next(), &event).unwrap(),
                HarnessOutput::Delta(delta) => assert!(state.apply_delta(&delta)),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(state.active_turn.is_some());

        session.input.send(HarnessInput::Interrupt).await.unwrap();
        play_turn(&mut session, &mut state).await;
        assert_eq!(state.items[1].status, ItemStatus::Interrupted);
        assert_eq!(state.active_turn, None);

        session
            .input
            .send(HarnessInput::UserMessage(text("again")))
            .await
            .unwrap();
        session.input.send(HarnessInput::Stop).await.unwrap();
        let mut outputs = Vec::new();
        while let Some(output) = session.output.recv().await {
            outputs.push(output);
        }
        assert_eq!(
            outputs.last(),
            Some(&HarnessOutput::Exited(EndReason::Stopped))
        );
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
