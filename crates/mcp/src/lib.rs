mod jsonrpc;
mod server;
mod tools;

use std::{future::Future, pin::Pin};

use protocol::{DeviceId, HostState, SessionId, ThreadId, ThreadState};

pub use server::{Endpoint, Grant, Listener, Server, bind};

// What the agents' MCP config calls the server, so its tools are `mcp__kune__whoami` and so on.
pub const NAME: &str = "kune";

pub type McpFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

// What the tools ask of the host they run on.
pub trait Backend: Send + Sync + 'static {
    fn device(&self) -> Device;

    // `None` once the host is stopping.
    fn state(&self) -> McpFuture<Option<HostState>>;

    // The thread's events as they stand, streaming text included. `None` for a thread the host
    // doesn't have, or once it's stopping.
    fn thread(&self, thread_id: ThreadId) -> McpFuture<Option<ThreadState>>;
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

#[cfg(test)]
mod tests;
