mod attachments;
mod commands;
mod config;
mod connection;
mod error;
mod folders;
mod git;
mod harness;
mod host;
mod pairing;
mod project_icon;
mod relay_listener;
mod shared;
mod store;
mod thread;

pub use config::HostConfig;
pub use connection::Connection;
pub use error::HostError;
pub use harness::{
    ClaudeCode, FakeHarness, GenerateOptions, Generation, Harness, HarnessError, HarnessInput,
    HarnessOutput, HarnessSession, SessionIo, StartOptions,
};
pub use host::Host;
pub use pairing::{PAIRING_CODE_TTL, PairedDevices, PairingError};
pub use relay_listener::{RelayConfig, RelayListener};
pub use store::{Store, StoreError};
