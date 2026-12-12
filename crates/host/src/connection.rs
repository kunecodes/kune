use std::collections::HashSet;

use protocol::{HostMessage, Stream};
use tokio::sync::mpsc;

/// One connected client: where its messages go and which streams it follows.
pub struct Connection {
    outbox: mpsc::UnboundedSender<HostMessage>,
    subscriptions: HashSet<Stream>,
}

impl Connection {
    pub fn new(outbox: mpsc::UnboundedSender<HostMessage>) -> Self {
        Self {
            outbox,
            subscriptions: HashSet::new(),
        }
    }

    /// Returns `false` once the client is gone.
    pub fn send(&self, message: HostMessage) -> bool {
        self.outbox.send(message).is_ok()
    }

    pub fn subscribe(&mut self, stream: Stream) {
        self.subscriptions.insert(stream);
    }

    pub fn unsubscribe(&mut self, stream: Stream) {
        self.subscriptions.remove(&stream);
    }

    pub fn is_subscribed(&self, stream: &Stream) -> bool {
        self.subscriptions.contains(stream)
    }
}
