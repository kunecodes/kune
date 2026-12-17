// The relay's routing and control messages as `server/src/relay` has them, in process.
// `real_relay.rs` runs the same scenarios against the real one, so the two can't drift.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use futures::{SinkExt, StreamExt};
use protocol::{
    DeviceId, PublicKey, Timestamp,
    relay::{
        DirectoryDevice, RELAY_SUBPROTOCOL, RelayControl, RelayFrame, RevokedKey,
        UndeliverableReason,
    },
};
use tokio::{net::TcpListener, sync::mpsc};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{ErrorResponse, Request, Response},
        http::{HeaderValue, StatusCode, header},
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};
use uuid::Uuid;

#[derive(Clone)]
pub struct FakeRelay {
    pub url: String,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    tokens: HashMap<String, (Uuid, DeviceId)>,
    devices: HashMap<Uuid, Vec<DirectoryDevice>>,
    revoked: HashMap<Uuid, Vec<RevokedKey>>,
    sockets: HashMap<(Uuid, DeviceId), Socket>,
    epoch: u64,
}

struct Socket {
    tx: mpsc::UnboundedSender<Message>,
    epoch: u64,
}

impl State {
    fn send(&self, account: Uuid, device: DeviceId, message: &RelayControl) {
        if let Some(socket) = self.sockets.get(&(account, device)) {
            let _ = socket
                .tx
                .send(Message::text(serde_json::to_string(message).unwrap()));
        }
    }

    fn broadcast(&self, account: Uuid, except: Option<DeviceId>, message: &RelayControl) {
        for (key, _) in self.sockets.iter().filter(|(key, _)| key.0 == account) {
            if Some(key.1) != except {
                self.send(account, key.1, message);
            }
        }
    }

    fn directory(&self, account: Uuid) -> Vec<DirectoryDevice> {
        let mut devices = self.devices.get(&account).cloned().unwrap_or_default();
        for device in &mut devices {
            device.online = self.sockets.contains_key(&(account, device.id));
        }
        devices
    }
}

impl FakeRelay {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/relay/v1", listener.local_addr().unwrap());
        let relay = Self {
            url,
            state: Arc::default(),
        };
        let accepting = relay.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(accepting.clone().serve(stream));
            }
        });
        relay
    }

    // Signs a device in: it's in the directory with `key` and connects with the token.
    pub fn add_device(&self, account: Uuid, id: DeviceId, key: PublicKey) -> String {
        let token = format!("token-{}", Uuid::now_v7());
        let mut state = self.state.lock().unwrap();
        state.tokens.insert(token.clone(), (account, id));
        let devices = state.devices.entry(account).or_default();
        devices.retain(|device| device.id != id);
        devices.push(DirectoryDevice {
            id,
            name: format!("Device {id}"),
            platform: "windows".into(),
            version: "0.1.0".into(),
            public_key: key,
            created_at: Timestamp::now(),
            last_seen_at: Timestamp::now(),
            accepts_remote: true,
            online: false,
        });
        if let Some(device) = state.directory(account).into_iter().find(|d| d.id == id) {
            state.broadcast(account, None, &RelayControl::DeviceUpdated(device));
        }
        token
    }

    pub fn forget_token(&self, token: &str) {
        self.state.lock().unwrap().tokens.remove(token);
    }

    // Like the server closing a device's socket: signed out, removed, restarting.
    pub fn close(&self, account: Uuid, device: DeviceId, code: u16) {
        let state = self.state.lock().unwrap();
        if let Some(socket) = state.sockets.get(&(account, device)) {
            let _ = socket.tx.send(Message::Close(Some(CloseFrame {
                code: CloseCode::from(code),
                reason: "".into(),
            })));
        }
    }

    pub fn revoke(&self, account: Uuid, device: DeviceId, key: PublicKey) {
        let mut state = self.state.lock().unwrap();
        let revoked = RevokedKey {
            device_id: device,
            public_key: key,
            revoked_at: Timestamp::now(),
        };
        state.revoked.entry(account).or_default().push(revoked);
        if let Some(devices) = state.devices.get_mut(&account) {
            devices.retain(|d| d.id != device || d.public_key != key);
        }
        state.broadcast(account, Some(device), &RelayControl::DeviceRevoked(revoked));
    }

    async fn serve(self, stream: tokio::net::TcpStream) {
        let mut signed_in = None;
        let check =
            |request: &Request, mut response: Response| -> Result<Response, ErrorResponse> {
                let refuse = |status| {
                    let mut response = ErrorResponse::new(None);
                    *response.status_mut() = status;
                    Err(response)
                };
                let protocols = request
                    .headers()
                    .get(header::SEC_WEBSOCKET_PROTOCOL)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                if !protocols.split(',').any(|p| p.trim() == RELAY_SUBPROTOCOL) {
                    return refuse(StatusCode::UPGRADE_REQUIRED);
                }
                let token = request
                    .headers()
                    .get(header::AUTHORIZATION)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.strip_prefix("Bearer "));
                let Some(found) =
                    token.and_then(|token| self.state.lock().unwrap().tokens.get(token).copied())
                else {
                    return refuse(StatusCode::UNAUTHORIZED);
                };
                signed_in = Some(found);
                response.headers_mut().insert(
                    header::SEC_WEBSOCKET_PROTOCOL,
                    HeaderValue::from_static(RELAY_SUBPROTOCOL),
                );
                Ok(response)
            };
        let Ok(socket) = accept_hdr_async(stream, check).await else {
            return;
        };
        let (account, device) = signed_in.unwrap();
        let (mut sink, mut stream) = socket.split();
        let (tx, mut rx) = mpsc::unbounded_channel();

        let epoch = {
            let mut state = self.state.lock().unwrap();
            state.epoch += 1;
            let epoch = state.epoch;
            if let Some(old) = state
                .sockets
                .insert((account, device), Socket { tx, epoch })
            {
                let _ = old.tx.send(Message::Close(Some(CloseFrame {
                    code: CloseCode::from(4409),
                    reason: "superseded".into(),
                })));
            }
            let ready = RelayControl::Ready {
                device_id: device,
                epoch,
                devices: state.directory(account),
                revoked_keys: state.revoked.get(&account).cloned().unwrap_or_default(),
            };
            state.send(account, device, &ready);
            state.broadcast(account, Some(device), &presence(device, true, epoch));
            epoch
        };

        tokio::spawn(async move {
            while let Some(message) = rx.recv().await {
                let closing = matches!(message, Message::Close(_));
                if sink.send(message).await.is_err() || closing {
                    break;
                }
            }
        });

        while let Some(Ok(message)) = stream.next().await {
            let Message::Binary(bytes) = message else {
                continue;
            };
            let Ok(mut frame) = RelayFrame::decode(&bytes) else {
                self.close(account, device, 4413);
                break;
            };
            let state = self.state.lock().unwrap();
            if state.sockets.get(&(account, device)).map(|s| s.epoch) != Some(epoch) {
                continue;
            }
            let target = frame.peer;
            let in_account = state
                .devices
                .get(&account)
                .is_some_and(|devices| devices.iter().any(|d| d.id == target));
            match state.sockets.get(&(account, target)) {
                Some(socket) if target != device => {
                    frame.peer = device;
                    let _ = socket.tx.send(Message::binary(frame.encode().unwrap()));
                }
                _ => {
                    let reason = if in_account && target != device {
                        UndeliverableReason::Offline
                    } else {
                        UndeliverableReason::UnknownDevice
                    };
                    let undeliverable = RelayControl::Undeliverable {
                        peer: target,
                        channel: frame.channel,
                        reason,
                    };
                    state.send(account, device, &undeliverable);
                }
            }
        }

        let mut state = self.state.lock().unwrap();
        if state.sockets.get(&(account, device)).map(|s| s.epoch) == Some(epoch) {
            state.sockets.remove(&(account, device));
            state.broadcast(account, None, &presence(device, false, epoch));
        }
    }
}

fn presence(device: DeviceId, online: bool, epoch: u64) -> RelayControl {
    RelayControl::Presence {
        device_id: device,
        online,
        epoch,
        accepts_remote: true,
    }
}
