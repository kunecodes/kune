use std::{io, path::PathBuf, sync::Arc};

use futures::{FutureExt as _, future::BoxFuture};
use protocol::{ClientMessage, HostMessage};
use tokio::runtime::Runtime;

use crate::{Connection, Transport, TransportError};

// A host in another process on this device (`kune-host`), over a local socket. Like
// `RelayTransport`, the socket needs a tokio runtime of its own.
pub struct LocalTransport {
    runtime: Arc<Runtime>,
    path: PathBuf,
}

impl LocalTransport {
    pub fn new(path: impl Into<PathBuf>) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("kune-local-host")
            .enable_all()
            .build()?;
        Ok(Self {
            runtime: Arc::new(runtime),
            path: path.into(),
        })
    }
}

impl Transport for LocalTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let path = self.path.clone();
        let task = self.runtime.spawn(async move {
            local_link::connect_channels::<ClientMessage, HostMessage>(&path).await
        });
        async move {
            let (tx, rx) = task.await.map_err(io::Error::other)??;
            Ok(Connection { tx, rx })
        }
        .boxed()
    }
}
