use futures::{StreamExt, channel::mpsc};
use gpui::{Context, EventEmitter, Task};
use protocol::{
    ClientMessage, FileRoot, HostPath, Seq, Stream, TerminalData, TerminalId, TerminalSize,
};

use crate::{Client, ClientError};

// A big paste goes in pieces, so a slow connection still gets other messages through.
const MAX_INPUT: usize = 128 * 1024;

// A shell on the host, from `Client::open_terminal`. It survives reconnects, and is closed once
// the last handle is dropped.
pub struct Terminal {
    id: TerminalId,
    client: Client,
    root: Option<FileRoot>,
    // Where it starts, instead of at the root.
    folder: Option<HostPath>,
    size: TerminalSize,
    state: State,
    // The output so far ends here.
    since: Option<Seq>,
    // Typed before the shell was there.
    queued: Vec<u8>,
    outgoing: mpsc::UnboundedSender<ClientMessage>,
    _send: Task<()>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Opening,
    Open,
    Ended,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TerminalEvent {
    // `reset`: forget what was there, this is all that's left of it. `replay`: a client has had
    // it before and answered what it asks (`ESC [ 6 n` and the like), so don't answer again.
    Output {
        bytes: Vec<u8>,
        reset: bool,
        replay: bool,
    },
    // The shell is in this folder now.
    Folder {
        path: HostPath,
    },
    // Without a code the host lost it, by restarting for example.
    Exited {
        code: Option<u32>,
    },
    Failed {
        error: ClientError,
    },
}

impl EventEmitter<TerminalEvent> for Terminal {}

impl Terminal {
    pub(crate) fn new(
        id: TerminalId,
        client: Client,
        root: Option<FileRoot>,
        folder: Option<HostPath>,
        size: TerminalSize,
        cx: &mut Context<Self>,
    ) -> Self {
        // One at a time: input has to arrive in the order it was typed.
        let (outgoing, mut messages) = mpsc::unbounded();
        let send = cx.spawn({
            let client = client.clone();
            async move |_, _| {
                while let Some(message) = messages.next().await {
                    if let Some(outbox) = client.outbox() {
                        outbox.send(message).await.ok();
                    }
                }
            }
        });
        Self {
            id,
            client,
            root,
            folder,
            size,
            state: State::Opening,
            since: None,
            queued: Vec::new(),
            outgoing,
            _send: send,
        }
    }

    pub fn is_opening(&self) -> bool {
        self.state == State::Opening
    }

    pub fn input(&mut self, bytes: Vec<u8>) {
        match self.state {
            State::Opening => self.queued.extend(bytes),
            State::Open => {
                for chunk in bytes.chunks(MAX_INPUT) {
                    self.send(ClientMessage::TerminalInput {
                        terminal_id: self.id,
                        data: TerminalData(chunk.to_vec()),
                    });
                }
            }
            State::Ended => {}
        }
    }

    pub fn resize(&mut self, size: TerminalSize) {
        if self.size == size {
            return;
        }
        self.size = size;
        if self.state == State::Open {
            self.send_size();
        }
    }

    fn send_size(&self) {
        self.send(ClientMessage::ResizeTerminal {
            terminal_id: self.id,
            size: self.size,
        });
    }

    fn send(&self, message: ClientMessage) {
        self.outgoing.unbounded_send(message).ok();
    }

    fn stream(&self) -> Stream {
        Stream::Terminal {
            terminal_id: self.id,
        }
    }

    // After every `Welcome`, and at once when there's a connection already.
    pub(crate) fn connected(&mut self, cx: &mut Context<Self>) {
        match self.state {
            State::Opening => self.open(cx),
            State::Open => {
                self.subscribe();
                self.send_size();
            }
            State::Ended => {}
        }
    }

    fn subscribe(&self) {
        self.send(ClientMessage::Subscribe {
            stream: self.stream(),
            since: self.since,
        });
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let (id, size, client) = (self.id, self.size, self.client.clone());
        let opened = client.request_terminal(id, self.root, self.folder.clone(), size, cx);
        cx.spawn(async move |this, cx| {
            let result = opened.await;
            let shown = this.update(cx, |this, cx| this.opened(size, result.clone(), cx));
            // Dropped before it was there, so nothing has closed it.
            if shown.is_err() && result.is_ok() {
                cx.update(|cx| client.close_terminal(id, cx));
            }
        })
        .detach();
    }

    fn opened(
        &mut self,
        size: TerminalSize,
        result: Result<(), ClientError>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                self.state = State::Open;
                self.subscribe();
                if self.size != size {
                    self.send_size();
                }
                let queued = std::mem::take(&mut self.queued);
                self.input(queued);
            }
            // The next connection tries again.
            Err(ClientError::Disconnected) => {}
            Err(error) => {
                self.state = State::Ended;
                cx.emit(TerminalEvent::Failed { error });
            }
        }
        cx.notify();
    }

    pub(crate) fn output(
        &mut self,
        seq: Seq,
        bytes: Vec<u8>,
        reset: bool,
        replay: bool,
        cx: &mut Context<Self>,
    ) {
        self.since = Some(seq);
        cx.emit(TerminalEvent::Output {
            bytes,
            reset,
            replay,
        });
    }

    pub(crate) fn exited(&mut self, code: Option<u32>, cx: &mut Context<Self>) {
        self.state = State::Ended;
        cx.emit(TerminalEvent::Exited { code });
        cx.notify();
    }

    // While it's still opening, `open` closes it instead: the host could get to a close first.
    pub(crate) fn release(&mut self, cx: &mut gpui::App) {
        self.client.forget_terminal(self.id);
        if self.state != State::Opening {
            self.client.unsubscribe(self.stream(), cx);
            self.client.close_terminal(self.id, cx);
        }
    }
}
