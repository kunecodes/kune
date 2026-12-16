use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};

use client::{Transport, TransportError};
use futures::{FutureExt as _, future::BoxFuture};
use protocol::DeviceId;
use relay::Node;
use tokio::{
    runtime::Handle,
    task::{JoinError, JoinHandle},
};

// A paired host on another device: each connect waits until it's online and letting clients
// in, then reconnects without pairing again.
pub(crate) struct RelayTransport {
    pub node: Node,
    pub runtime: Handle,
    pub host_id: DeviceId,
}

impl Transport for RelayTransport {
    fn connect(&self) -> BoxFuture<'static, Result<client::Connection, TransportError>> {
        let node = self.node.clone();
        let host_id = self.host_id;
        let dial = AbortOnDrop(self.runtime.spawn(async move {
            node.wait_until_reachable(host_id).await;
            node.reconnect(host_id).await
        }));
        async move {
            match dial.await {
                Ok(Ok(relay::Connection { tx, rx })) => Ok(client::Connection { tx, rx }),
                Ok(Err(error)) => Err(io::Error::other(error.to_string()).into()),
                Err(_) => Err(io::Error::from(io::ErrorKind::Interrupted).into()),
            }
        }
        .boxed()
    }
}

// The client stops waiting when its host is removed; so does the dial.
struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Future for AbortOnDrop<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}
