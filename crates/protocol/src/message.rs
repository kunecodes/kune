use serde::{Deserialize, Serialize};

use crate::{
    command::{Command, Reply},
    error::ProtocolError,
    event::{HostEvent, ThreadDelta, ThreadEvent},
    ids::{DeviceId, RequestId, Seq, ThreadId},
    model::{FileRoot, GitHead},
    state::{HostState, ThreadState},
    version::ProtocolVersion,
};

/// The first message on a connection must be `Hello`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello {
        version: ProtocolVersion,
        device_id: DeviceId,
        client_name: String,
        client_version: String,
    },
    Request {
        id: RequestId,
        command: Command,
    },
    /// The host stream is a `HostSnapshot`, then live `HostEvent`s; `since` is ignored. For a
    /// thread, `since: Some(n)` replays the events after `n` if the host still has them;
    /// otherwise, and for `None`, a snapshot comes first. Live events follow either way.
    Subscribe {
        stream: Stream,
        since: Option<Seq>,
    },
    Unsubscribe {
        stream: Stream,
    },
    Ping,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    Welcome {
        version: ProtocolVersion,
        host_id: DeviceId,
        host_name: String,
        host_version: String,
    },
    /// Sent instead of `Welcome`; the host closes the connection after it.
    Rejected {
        error: ProtocolError,
    },
    Response {
        id: RequestId,
        #[serde(with = "result")]
        result: Result<Reply, ProtocolError>,
    },
    /// Can arrive again mid-stream, e.g. when the client fell behind; it replaces everything.
    HostSnapshot {
        state: HostState,
    },
    HostEvent {
        event: HostEvent,
    },
    ThreadSnapshot {
        thread_id: ThreadId,
        state: ThreadState,
    },
    ThreadEvent {
        thread_id: ThreadId,
        seq: Seq,
        event: ThreadEvent,
    },
    ThreadDelta {
        thread_id: ThreadId,
        delta: ThreadDelta,
    },
    // Added in 0.19. Entries that changed under a watched root, relative to it. `rescan`: the
    // host lost track, so anything shown may be stale.
    FilesChanged {
        root: FileRoot,
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        rescan: bool,
    },
    // Added in 0.26. `None` when the root isn't in a git repository.
    GitHead {
        root: FileRoot,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<GitHead>,
    },
    Pong,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Stream {
    Host,
    Thread {
        thread_id: ThreadId,
    },
    // Added in 0.19. `FilesChanged` while a root's files change; nothing comes first.
    Files {
        root: FileRoot,
    },
    // Added in 0.26. `GitHead` at once, then whenever it changes.
    Git {
        root: FileRoot,
    },
    #[serde(other)]
    Unknown,
}

/// `{"ok": reply}` or `{"error": error}`, rather than serde's default `{"Ok": …}`/`{"Err": …}`.
mod result {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::{command::Reply, error::ProtocolError};

    #[derive(Serialize)]
    #[serde(rename_all = "snake_case")]
    enum Ref<'a> {
        Ok(&'a Reply),
        Error(&'a ProtocolError),
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Owned {
        Ok(Reply),
        Error(ProtocolError),
    }

    pub fn serialize<S: Serializer>(
        result: &Result<Reply, ProtocolError>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match result {
            Ok(reply) => Ref::Ok(reply),
            Err(error) => Ref::Error(error),
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Result<Reply, ProtocolError>, D::Error> {
        Ok(match Owned::deserialize(deserializer)? {
            Owned::Ok(reply) => Ok(reply),
            Owned::Error(error) => Err(error),
        })
    }
}
