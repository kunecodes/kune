use std::time::Duration;

use protocol::{ItemKind, ThreadEvent, ThreadId};
use tokio::time::Instant;

use super::HarnessOutput;

// An MCP server that takes this long to start is named in the log by default.
const SLOW_SERVER: Duration = Duration::from_secs(1);
// A wait for the model worth a line in the log by default; shorter ones are debug.
const SLOW: Duration = Duration::from_secs(5);

// What a protocol saw that only the log cares about.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Mark {
    // The agent is up. Claude Code only says so after a message, its MCP servers included.
    Ready,
    // One of the MCP servers Codex starts once it's up, which its first turn waits for.
    Server {
        name: String,
        took: Duration,
        error: Option<String>,
    },
    // The model started answering.
    Responding,
    // The CLI is retrying a failed API call, and why.
    Retrying(String),
}

// Where a session's time goes, so a slow answer can be told apart: the agent starting, or the
// model (its API call, retries included).
pub(super) struct Timing {
    name: &'static str,
    thread_id: ThreadId,
    started: Instant,
    ready: Option<Instant>,
    // The model has answered, so a server starting late held nothing up.
    answered: bool,
    // The message whose answer hasn't started yet.
    message: Option<Instant>,
    // When the model was last given something to answer: a message, or a tool's result.
    asked: Option<Instant>,
    retries: u32,
}

#[derive(PartialEq, Eq, Debug)]
struct Wait {
    // For the model, from when both it and the agent had what they needed.
    model: Duration,
    // Since the message, for the turn's first answer.
    message: Option<Duration>,
    retries: u32,
}

impl Timing {
    pub(super) fn new(name: &'static str, thread_id: ThreadId) -> Self {
        Self {
            name,
            thread_id,
            started: Instant::now(),
            ready: None,
            answered: false,
            message: None,
            asked: None,
            retries: 0,
        }
    }

    pub(super) fn message(&mut self) {
        self.message_at(Instant::now());
    }

    pub(super) fn note(&mut self, marks: &[Mark], outputs: &[HarnessOutput]) {
        let now = Instant::now();
        let (name, thread_id) = (self.name, self.thread_id);
        for mark in marks {
            match mark {
                Mark::Ready => {
                    if let Some(took) = self.ready_at(now) {
                        let after_message = self.message.map(|at| ms(now - at));
                        tracing::info!(%thread_id, took_ms = ms(took), after_message_ms = after_message, "{name} is ready");
                    }
                }
                Mark::Server {
                    name: server,
                    took,
                    error,
                } => {
                    self.server_at(now);
                    let took_ms = ms(*took);
                    if error.is_some() || *took >= SLOW_SERVER {
                        tracing::info!(%thread_id, server, took_ms, error, "{name} waited for an MCP server to start");
                    } else {
                        tracing::debug!(%thread_id, server, took_ms, "{name} started an MCP server");
                    }
                }
                Mark::Retrying(error) => {
                    self.retries += 1;
                    tracing::warn!(%thread_id, error, "{name} is retrying the API");
                }
                Mark::Responding => {
                    let Some(wait) = self.responding_at(now) else {
                        continue;
                    };
                    let (model_ms, retries) = (ms(wait.model), wait.retries);
                    match wait.message.map(ms) {
                        Some(after_message_ms) => {
                            tracing::info!(%thread_id, after_message_ms, model_ms, retries, "{name} started answering")
                        }
                        None if wait.model >= SLOW => {
                            tracing::info!(%thread_id, model_ms, retries, "{name} was slow to go on after a tool")
                        }
                        None => {
                            tracing::debug!(%thread_id, model_ms, retries, "{name} went on after a tool")
                        }
                    }
                }
            }
        }
        for output in outputs {
            self.output_at(output, now);
        }
    }

    fn message_at(&mut self, now: Instant) {
        self.message = Some(now);
        self.asked = Some(now);
        self.retries = 0;
    }

    // `None` once it has been ready before: Claude Code says so every turn.
    fn ready_at(&mut self, now: Instant) -> Option<Duration> {
        if self.ready.is_some() {
            return None;
        }
        self.ready = Some(now);
        Some(now - self.started)
    }

    fn server_at(&mut self, now: Instant) {
        if !self.answered {
            self.ready = Some(now);
        }
    }

    fn responding_at(&mut self, now: Instant) -> Option<Wait> {
        self.answered = true;
        let asked = self.asked.take()?;
        let from = self.ready.map_or(asked, |ready| ready.max(asked));
        Some(Wait {
            model: now - from,
            message: self.message.take().map(|at| now - at),
            retries: std::mem::take(&mut self.retries),
        })
    }

    fn output_at(&mut self, output: &HarnessOutput, now: Instant) {
        match output {
            HarnessOutput::Event(ThreadEvent::ItemCompleted(item))
                if matches!(item.kind, ItemKind::ToolCall(_)) =>
            {
                self.asked = Some(now);
            }
            HarnessOutput::GeneratedImage { .. } => self.asked = Some(now),
            HarnessOutput::Event(ThreadEvent::TurnCompleted { .. }) => {
                self.asked = None;
                self.message = None;
            }
            _ => {}
        }
    }
}

fn ms(duration: Duration) -> u64 {
    duration.as_millis() as u64
}
