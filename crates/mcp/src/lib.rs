mod jsonrpc;
mod server;
mod tools;

use std::{future::Future, pin::Pin, time::Duration};

use protocol::{DeviceId, HarnessId, HostState, SessionId, Thread, ThreadId, ThreadState};

pub use server::{Endpoint, Grant, Listener, Server, bind};

// What the agents' MCP config calls the server, so its tools are `mcp__kune__whoami` and so on.
pub const NAME: &str = "kune";

// How long one of Kune's tools may take: the longest the host waits for the user to approve,
// with room to answer. The agents' MCP config raises their tool timeout to it where it's lower.
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(600);

pub type McpFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

// What the tools ask of the host they run on. Errors are `String`s the agent reads.
pub trait Backend: Send + Sync + 'static {
    fn device(&self) -> Device;

    // `None` once the host is stopping.
    fn state(&self) -> McpFuture<Option<HostState>>;

    // The thread's events as they stand, streaming text included. `None` for a thread the host
    // doesn't have, or once it's stopping.
    fn thread(&self, thread_id: ThreadId) -> McpFuture<Option<ThreadState>>;

    // A new thread in the caller's project, started by `origin`'s agent, with `prompt` sent.
    // The host decides whether the user must approve it first.
    fn start_thread(&self, origin: Origin, new: NewThread) -> McpFuture<Result<Thread, String>>;

    // Sends `text` to another thread as the next message; like `start_thread`, maybe approved
    // first.
    fn send_message(
        &self,
        origin: Origin,
        thread_id: ThreadId,
        text: String,
    ) -> McpFuture<Result<(), String>>;

    // Resolves once the thread's turn is over (not while it waits for the user), or after
    // `timeout`.
    fn settle(&self, thread_id: ThreadId, timeout: Duration) -> McpFuture<()>;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
}

// Who a grant speaks for: the session an agent runs in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Origin {
    pub thread_id: ThreadId,
    pub session_id: SessionId,
}

// What `start_thread` asks for; `harness` is one the host has, `model` one of its models.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NewThread {
    pub harness: HarnessId,
    pub model: Option<String>,
    pub title: Option<String>,
    pub prompt: String,
    pub worktree: bool,
}

#[cfg(test)]
mod tests;
