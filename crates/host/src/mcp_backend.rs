use std::sync::Arc;

use identity::Identity;
use mcp::{Backend, Device, McpFuture};
use protocol::HostState;

use crate::shared::Shared;

// The host as Kune's MCP tools see it.
pub(crate) struct McpBackend {
    identity: Arc<Identity>,
    core: Shared,
}

impl McpBackend {
    pub fn new(identity: Arc<Identity>, core: Shared) -> Self {
        Self { identity, core }
    }
}

impl Backend for McpBackend {
    fn device(&self) -> Device {
        Device {
            id: self.identity.id(),
            name: self.identity.name().to_owned(),
        }
    }

    fn state(&self) -> McpFuture<Option<HostState>> {
        let core = self.core.clone();
        Box::pin(async move { core.with(|core| core.snapshot()).await.ok() })
    }
}
