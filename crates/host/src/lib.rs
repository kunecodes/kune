mod attachments;
mod branches;
mod changes;
mod checkpoints;
mod commands;
mod computer;
mod config;
mod connection;
mod error;
mod files;
mod handoff;
mod harness;
mod history;
mod host;
mod images;
mod mcp_backend;
mod policy;
mod project_icon;
mod providers;
mod recent_folders;
mod secrets;
mod shared;
mod shell_folder;
mod store;
mod subagent;
mod terminals;
mod thread;
mod usage;
mod warm;
mod worktrees;

pub use computer_use::{KnownApp, Look as CursorLook, SUPPORTED as COMPUTER_USE};
pub use config::{ComputerUse, HostConfig};
pub use connection::Connection;
pub use error::HostError;
pub use harness::{
    AutoCompact, ClaudeCode, CodeSubmitter, Codex, FakeHarness, FakeSessions, GenerateOptions,
    GeneratedImage, Generation, Grok, Harness, HarnessCheck, HarnessError, HarnessFuture,
    HarnessInput, HarnessOutput, HarnessSession, RecentUse, SessionIo, SignIn, StartOptions,
};
pub use host::Host;
pub use policy::Caller;
pub use store::{Store, StoreError};
pub use terminals::Shell;
pub use worktrees::{WorktreeConfig, WorktreeLocation};
