mod config;
mod connection;
mod error;
pub mod git;
pub mod harness;
mod host;
mod store;
mod subscription;
#[cfg(test)]
mod test_support;
mod thread;

pub use config::HostConfig;
pub use connection::Connection;
pub use error::HostError;
pub use git::GitError;
pub use harness::{
    ClaudeCode, FakeHarness, FakeStep, Harness, HarnessError, HarnessInput, HarnessOutput,
    HarnessSession, SessionIo, StartOptions,
};
pub use host::Host;
pub use store::{Store, StoreError, StoreHandle};
