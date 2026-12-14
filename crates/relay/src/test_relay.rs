use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use futures::{SinkExt as _, StreamExt as _};
use protocol::{DeviceId, relay::RelayFrame};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{Request, Response},
};

type Peers = Arc<Mutex<HashMap<DeviceId, (u64, mpsc::UnboundedSender<Vec<u8>>)>>>;

static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(0);

/// A relay for tests: routes frames by `to` like the real one, and drops any whose `from`
/// isn't the device that connected. A device connecting again replaces its old connection.
#[derive(Clone)]
pub struct TestRelay {
    url: String,
    peers: Peers,
}

impl TestRelay {
    /// Must run inside a tokio runtime, which keeps the relay's tasks.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/relay", listener.local_addr().unwrap());
        let peers = Peers::default();
        let accept_peers = peers.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(connection(stream, accept_peers.clone()));
            }
        });
        Self { url, peers }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn is_connected(&self, device: DeviceId) -> bool {
        self.peers.lock().unwrap().contains_key(&device)
    }

    /// Drops the device's connection without a close handshake, like a network failure.
    pub fn disconnect(&self, device: DeviceId) {
        self.peers.lock().unwrap().remove(&device);
    }
}

async fn connection(stream: TcpStream, peers: Peers) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let connection = NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed);
    let mut device = None;
    let register = |request: &Request, response: Response| {
        let query = request.uri().query().unwrap_or_default();
        let id = query.strip_prefix("device=").unwrap().parse().unwrap();
        // Registered before the upgrade completes, so a connected peer is always reachable.
        peers.lock().unwrap().insert(id, (connection, tx));
        device = Some(id);
        Ok(response)
    };
    let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, register).await else {
        return;
    };
    let device = device.unwrap();
    let (mut sink, mut stream) = ws.split();
    loop {
        tokio::select! {
            bytes = rx.recv() => {
                let Some(bytes) = bytes else { break };
                if sink.send(Message::binary(bytes)).await.is_err() {
                    break;
                }
            }
            message = stream.next() => {
                let Some(Ok(Message::Binary(bytes))) = message else { break };
                let Ok(frame) = RelayFrame::decode(&bytes) else { continue };
                if frame.from != device {
                    continue;
                }
                if let Some((_, peer)) = peers.lock().unwrap().get(&frame.to) {
                    let _ = peer.send(bytes.to_vec());
                }
            }
        }
    }
    let mut peers = peers.lock().unwrap();
    if peers.get(&device).is_some_and(|(id, _)| *id == connection) {
        peers.remove(&device);
    }
}
