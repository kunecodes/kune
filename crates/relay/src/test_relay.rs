use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use futures::{SinkExt as _, StreamExt as _};
use protocol::{
    DeviceId, PublicKey,
    relay::{LOGIN_NONCE_LEN, LOGIN_REFUSED, LoginMessage, RelayFrame, login_payload},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Notify, mpsc},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};

use crate::xeddsa;

struct Peer {
    connection: u64,
    key: PublicKey,
    tx: mpsc::UnboundedSender<Vec<u8>>,
    stall: Arc<Notify>,
}

type Peers = Arc<Mutex<HashMap<DeviceId, Peer>>>;

static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(0);

// Logs devices in and routes like `server/src/relay.ts`, but drops a replaced connection instead
// of closing it with `LOGIN_REPLACED`, and doesn't ping devices itself (it does answer pings).
#[derive(Clone)]
pub struct TestRelay {
    url: String,
    peers: Peers,
}

impl TestRelay {
    /// Must run inside a tokio runtime, which keeps the relay's tasks. Any key may log in.
    pub async fn start() -> Self {
        Self::start_with(None).await
    }

    pub async fn start_allowing(keys: impl IntoIterator<Item = PublicKey>) -> Self {
        Self::start_with(Some(keys.into_iter().collect())).await
    }

    async fn start_with(allowed: Option<Vec<PublicKey>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/relay", listener.local_addr().unwrap());
        let peers = Peers::default();
        let accept_peers = peers.clone();
        let allowed = Arc::new(allowed);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(connection(stream, accept_peers.clone(), allowed.clone()));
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

    /// Stops reading and writing the device's connection but keeps it open, like a network
    /// that silently went away.
    pub fn stall(&self, device: DeviceId) {
        if let Some(peer) = self.peers.lock().unwrap().get(&device) {
            peer.stall.notify_one();
        }
    }
}

async fn refuse(ws: &mut WebSocketStream<TcpStream>, reason: &str) {
    let close = CloseFrame {
        code: CloseCode::from(LOGIN_REFUSED),
        reason: reason.into(),
    };
    let _ = ws.close(Some(close)).await;
}

async fn connection(stream: TcpStream, peers: Peers, allowed: Arc<Option<Vec<PublicKey>>>) {
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    let (device, key) = match login(&mut ws, &allowed).await {
        Ok(login) => login,
        Err(reason) => return refuse(&mut ws, reason).await,
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    let stall = Arc::new(Notify::new());
    let connection = NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed);
    let taken = {
        let mut peers = peers.lock().unwrap();
        let taken = peers.get(&device).is_some_and(|peer| peer.key != key);
        if !taken {
            // Registered before the welcome, so a logged-in device is always reachable.
            peers.insert(
                device,
                Peer {
                    connection,
                    key,
                    tx,
                    stall: stall.clone(),
                },
            );
        }
        taken
    };
    if taken {
        return refuse(&mut ws, "device ID in use by another key").await;
    }
    let welcome = serde_json::to_string(&LoginMessage::Welcome).unwrap();
    if ws.send(Message::text(welcome)).await.is_err() {
        return;
    }
    let (mut sink, mut stream) = ws.split();
    loop {
        tokio::select! {
            bytes = rx.recv() => {
                let Some(bytes) = bytes else { break };
                if sink.send(Message::binary(bytes)).await.is_err() {
                    break;
                }
            }
            () = stall.notified() => {
                std::future::pending::<()>().await;
            }
            message = stream.next() => {
                let bytes = match message {
                    Some(Ok(Message::Binary(bytes))) => bytes,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => break,
                };
                let Ok(frame) = RelayFrame::decode(&bytes) else { continue };
                if frame.from != device {
                    continue;
                }
                if let Some(peer) = peers.lock().unwrap().get(&frame.to) {
                    let _ = peer.tx.send(bytes.to_vec());
                }
            }
        }
    }
    let mut peers = peers.lock().unwrap();
    if peers
        .get(&device)
        .is_some_and(|peer| peer.connection == connection)
    {
        peers.remove(&device);
    }
}

async fn login(
    ws: &mut WebSocketStream<TcpStream>,
    allowed: &Option<Vec<PublicKey>>,
) -> Result<(DeviceId, PublicKey), &'static str> {
    let mut nonce = [0; LOGIN_NONCE_LEN];
    getrandom::fill(&mut nonce).unwrap();
    let challenge = LoginMessage::Challenge {
        nonce: hex::encode(nonce),
    };
    let text = serde_json::to_string(&challenge).unwrap();
    ws.send(Message::text(text)).await.map_err(|_| "closed")?;
    let text = loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => break text,
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            _ => return Err("expected a login"),
        }
    };
    let Ok(LoginMessage::Login {
        device_id,
        public_key,
        signature,
    }) = serde_json::from_str(&text)
    else {
        return Err("expected a login");
    };
    let signature: [u8; xeddsa::SIGNATURE_LEN] = hex::decode(signature)
        .ok()
        .and_then(|signature| signature.try_into().ok())
        .ok_or("malformed signature")?;
    if let Some(allowed) = allowed
        && !allowed.contains(&public_key)
    {
        return Err("unknown key");
    }
    if !xeddsa::verify(&public_key, &login_payload(&nonce, device_id), &signature) {
        return Err("bad signature");
    }
    Ok((device_id, public_key))
}
