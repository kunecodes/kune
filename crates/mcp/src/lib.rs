mod computer;
mod jsonrpc;
mod server;
mod tools;

use std::{collections::HashSet, future::Future, path::PathBuf, pin::Pin, time::Duration};

use computer_use::{Action, Open, Opened, Report, Screenshot, Window};
use protocol::{
    ActionRequest, Attachment, DeviceId, Effort, HarnessId, HostState, SessionId, Thread, ThreadId,
    ThreadState,
};
use serde_json::{Value, json};

pub use server::{Endpoint, Grant, Listener, Server, bind};

// What the agents' MCP config calls the server, so its tools are `mcp__kune__whoami` and so on.
pub const NAME: &str = "kune";

// How long one of Kune's tools may take: `wait_thread` can wait out a whole turn. The agents' MCP
// config raises their own tool timeouts to it.
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

pub type McpFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

// What the tools ask of the host they run on. Errors are `String`s the agent reads.
pub trait Backend: Send + Sync + 'static {
    fn device(&self) -> Device;

    // `None` once the host is stopping.
    fn state(&self) -> McpFuture<Option<HostState>>;

    // The harnesses the user turned off: not offered for new threads.
    fn harnesses_off(&self) -> McpFuture<HashSet<HarnessId>>;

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

    // Asks a thread `origin`'s agent started to stop its turn, without the user's approval; any
    // other thread is refused. `false` when it wasn't working. `settle` waits for it to stop.
    fn stop_thread(&self, origin: Origin, thread_id: ThreadId) -> McpFuture<Result<bool, String>>;

    // Keeps a copy of an image for the clients to show, without the user's approval. `path` is
    // absolute or relative to the folder the caller's thread runs in, and must be inside it.
    fn show_image(&self, origin: Origin, path: String) -> McpFuture<Result<ShownImage, String>>;

    // Asks the user for a key, token or password, whatever the thread's access. Resolves with
    // the private file the host wrote it to; the value itself never comes this way.
    fn request_secret(
        &self,
        origin: Origin,
        secret: SecretAsk,
    ) -> McpFuture<Result<PathBuf, String>>;

    // Asks the user before the agent does something, whatever the thread's access.
    fn request_approval(&self, origin: Origin, ask: ApprovalAsk) -> McpFuture<Result<(), String>>;

    // Whether agents may use this device's apps at all; the tools for it are hidden otherwise.
    fn uses_computer(&self) -> bool;

    // Topmost first.
    fn list_windows(&self, origin: Origin) -> McpFuture<Result<Vec<Window>, String>>;

    // Asks like `read_window` does.
    fn open_app(&self, origin: Origin, what: Open) -> McpFuture<Result<Opened, String>>;

    // The window's outline. Like `screenshot_window`, asks the user the first time a thread
    // wants to use an app, whatever its access.
    fn read_window(
        &self,
        origin: Origin,
        window: u32,
    ) -> McpFuture<Result<(Window, String), String>>;

    fn screenshot_window(
        &self,
        origin: Origin,
        window: u32,
    ) -> McpFuture<Result<(Window, Screenshot), String>>;

    fn use_window(&self, origin: Origin, actions: Vec<Action>)
    -> McpFuture<Result<Report, String>>;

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

// What a `request_secret` call asks for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SecretAsk {
    pub label: String,
    pub reason: String,
    pub placeholder: Option<String>,
}

// What a `request_approval` call asks for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ApprovalAsk {
    pub title: String,
    pub reason: String,
    pub action: ActionRequest,
}

// The copy a `show_image` call made, and the image's own size in pixels.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ShownImage {
    pub attachment: Attachment,
    pub width: u32,
    pub height: u32,
}

impl ShownImage {
    // What `show_image` answers, which the timeline shows the image from.
    pub fn answer(&self, caption: Option<&str>) -> Value {
        json!({
            "image": {
                "name": self.attachment.name,
                "path": self.attachment.path,
                "mediaType": self.attachment.media_type,
                "size": self.attachment.size,
                "width": self.width,
                "height": self.height,
            },
            "caption": caption,
        })
    }
}

// What `start_thread` asks for; `harness` is one the host has, `model` one of its models,
// `effort` one of that model's.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NewThread {
    pub harness: HarnessId,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub title: Option<String>,
    pub prompt: String,
    pub worktree: bool,
}

#[cfg(test)]
mod tests;
