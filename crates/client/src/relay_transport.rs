use std::{io, sync::Arc};

use futures::{FutureExt as _, future::BoxFuture};
use relay::{HostTarget, LocalDevice};
use tokio::runtime::Runtime;

use crate::{Connection, Keepalive, Transport, TransportError};

// GPUI's executor has no tokio reactor, so the socket runs on a runtime of its own.
pub struct RelayTransport {
    runtime: Arc<Runtime>,
    local: LocalDevice,
    target: HostTarget,
}

impl RelayTransport {
    pub fn new(local: LocalDevice, target: HostTarget) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("kune-relay")
            .enable_all()
            .build()?;
        Ok(Self {
            runtime: Arc::new(runtime),
            local,
            target,
        })
    }
}

impl Transport for RelayTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let (local, target) = (self.local.clone(), self.target.clone());
        let task = self
            .runtime
            .spawn(async move { relay::connect_to_host(&local, &target).await });
        async move {
            let link = task.await.map_err(io::Error::other)??;
            Ok(Connection {
                tx: link.tx,
                rx: link.rx,
            })
        }
        .boxed()
    }

    fn keepalive(&self) -> Option<Keepalive> {
        Some(Keepalive::DEFAULT)
    }
}

#[cfg(test)]
mod tests {
    use protocol::{DeviceId, PublicKey};
    use relay::LinkError;

    use super::*;

    #[test]
    fn connects_from_outside_tokio() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let relay_url = format!("ws://{}/relay", listener.local_addr().unwrap());
        drop(listener);
        let transport = RelayTransport::new(
            LocalDevice::new(DeviceId::generate(), [1; 32]),
            HostTarget {
                relay_url,
                host_id: DeviceId::generate(),
                host_key: PublicKey::from_bytes([2; 32]),
            },
        )
        .unwrap();
        let result = futures::executor::block_on(transport.connect());
        assert!(matches!(
            result,
            Err(TransportError::Relay(LinkError::Socket(_)))
        ));
    }
}
