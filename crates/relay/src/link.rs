use std::{sync::Arc, time::Duration};

use futures::{SinkExt as _, StreamExt as _};
use protocol::{DeviceId, relay::HEADER_LEN, relay::NOISE_MAX_MESSAGE};
use serde::{Deserialize, Serialize};
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{Instant, interval},
};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream,
    tungstenite::{
        self, Message,
        client::IntoClientRequest as _,
        http::{HeaderValue, header::AUTHORIZATION},
        protocol::WebSocketConfig,
    },
};

use crate::{Presence, RelayError};

const PING_EVERY: Duration = Duration::from_secs(30);
const SILENCE_LIMIT: Duration = Duration::from_secs(75);

pub(crate) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub(crate) enum Inbound {
    Ready { peers: Vec<Peer> },
    Presence(Peer),
    // A frame this device sent didn't reach `device_id`; `channel` is the raw header field.
    Undeliverable { device_id: DeviceId, channel: u32 },
    Frame(Vec<u8>),
}

// `connection` changes each time the device connects to the relay again; whatever channels it
// had are gone then.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Peer {
    pub presence: Presence,
    pub connection: u64,
}

pub(crate) enum Outbound {
    Frame(Vec<u8>),
    Accepting(bool),
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Control {
    Ready {
        peers: Vec<PeerStatus>,
    },
    Presence {
        device_id: DeviceId,
        online: bool,
        accepting: bool,
        #[serde(default)]
        connection: u64,
    },
    Undeliverable {
        device_id: DeviceId,
        channel: u32,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
struct PeerStatus {
    device_id: DeviceId,
    accepting: bool,
    #[serde(default)]
    connection: u64,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Report {
    Status { accepting: bool },
}

// `http(s)://host` → `ws(s)://host/relay`.
pub fn relay_url(server: &str) -> String {
    let server = server.trim_end_matches('/');
    let url = match server.split_once("://") {
        Some(("https", rest)) => format!("wss://{rest}"),
        Some(("http", rest)) => format!("ws://{rest}"),
        _ => server.to_owned(),
    };
    format!("{url}/relay")
}

pub(crate) async fn connect(url: &str, token: &str) -> Result<Socket, RelayError> {
    let mut request = url
        .into_client_request()
        .map_err(|error| RelayError::Connect(error.to_string()))?;
    let authorization = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|error| RelayError::Connect(error.to_string()))?;
    request.headers_mut().insert(AUTHORIZATION, authorization);
    let config = WebSocketConfig::default()
        .max_message_size(Some(HEADER_LEN + NOISE_MAX_MESSAGE + 1024))
        .max_frame_size(Some(HEADER_LEN + NOISE_MAX_MESSAGE + 1024));
    let (socket, _) = tokio_tungstenite::connect_async_tls_with_config(
        request,
        Some(config),
        true,
        Some(Connector::Rustls(tls_config())),
    )
    .await
    .map_err(|error| match error {
        tungstenite::Error::Http(response) if response.status() == 401 => RelayError::Unauthorized,
        error => RelayError::Connect(error.to_string()),
    })?;
    Ok(socket)
}

// Same provider choice as the account crate: ring, since aws-lc-rs needs CMake and NASM to build
// on Windows.
#[allow(deprecated)]
fn tls_config() -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("ring supports the default TLS versions")
    .with_root_certificates(roots)
    .with_no_client_auth();
    Arc::new(config)
}

// Moves messages between the socket and the node until either side ends. `Ok` when the node
// let go of the link.
pub(crate) async fn pump(
    socket: Socket,
    inbound: mpsc::Sender<Inbound>,
    mut outbound: mpsc::Receiver<Outbound>,
) -> Result<(), RelayError> {
    let (mut sink, mut stream) = socket.split();
    let mut ping = interval(PING_EVERY);
    let mut heard = Instant::now();
    let ws = |error: tungstenite::Error| RelayError::Connect(error.to_string());
    loop {
        tokio::select! {
            message = stream.next() => {
                heard = Instant::now();
                let inbound_message = match message {
                    Some(Ok(Message::Binary(bytes))) => Some(Inbound::Frame(bytes.to_vec())),
                    Some(Ok(Message::Text(text))) => control(&text),
                    Some(Ok(Message::Close(frame))) => {
                        let (code, reason) = frame
                            .map(|frame| (u16::from(frame.code), frame.reason.to_string()))
                            .unwrap_or((1005, String::new()));
                        return Err(RelayError::Closed { code, reason });
                    }
                    Some(Ok(_)) => None,
                    Some(Err(error)) => return Err(ws(error)),
                    None => return Err(RelayError::Closed { code: 1006, reason: String::new() }),
                };
                if let Some(message) = inbound_message
                    && inbound.send(message).await.is_err()
                {
                    return Ok(());
                }
            }
            message = outbound.recv() => match message {
                Some(Outbound::Frame(bytes)) => sink.send(Message::Binary(bytes.into())).await.map_err(ws)?,
                Some(Outbound::Accepting(accepting)) => {
                    let report = serde_json::to_string(&Report::Status { accepting }).expect("serializes");
                    sink.send(Message::Text(report.into())).await.map_err(ws)?;
                }
                None => {
                    _ = sink.send(Message::Close(None)).await;
                    return Ok(());
                }
            },
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE_LIMIT {
                    return Err(RelayError::Connect("the relay stopped answering".into()));
                }
                sink.send(Message::Ping(Vec::new().into())).await.map_err(ws)?;
            }
        }
    }
}

fn control(text: &str) -> Option<Inbound> {
    let control = match serde_json::from_str::<Control>(text) {
        Ok(control) => control,
        Err(error) => {
            tracing::debug!(%error, "ignoring a relay message");
            return None;
        }
    };
    Some(match control {
        Control::Ready { peers } => Inbound::Ready {
            peers: peers
                .into_iter()
                .map(|peer| Peer {
                    presence: Presence {
                        device_id: peer.device_id,
                        online: true,
                        accepting: peer.accepting,
                    },
                    connection: peer.connection,
                })
                .collect(),
        },
        Control::Presence {
            device_id,
            online,
            accepting,
            connection,
        } => Inbound::Presence(Peer {
            presence: Presence {
                device_id,
                online,
                accepting,
            },
            connection,
        }),
        Control::Undeliverable { device_id, channel } => {
            Inbound::Undeliverable { device_id, channel }
        }
        Control::Unknown => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_url_follows_the_server() {
        assert_eq!(relay_url("https://kune.codes"), "wss://kune.codes/relay");
        assert_eq!(
            relay_url("http://localhost:8787/"),
            "ws://localhost:8787/relay"
        );
    }

    #[test]
    fn parses_control_messages() {
        let id = "01930000-0000-7000-8000-0000000000c1";
        let ready = control(&format!(
            r#"{{"type":"ready","device_id":"{id}","peers":[{{"device_id":"{id}","accepting":true}}]}}"#
        ));
        assert!(
            matches!(ready, Some(Inbound::Ready { peers }) if peers.len() == 1 && peers[0].presence.accepting)
        );
        let undeliverable = control(&format!(
            r#"{{"type":"undeliverable","device_id":"{id}","channel":2147483655}}"#
        ));
        assert!(matches!(
            undeliverable,
            Some(Inbound::Undeliverable {
                channel: 2147483655,
                ..
            })
        ));
        assert!(control(r#"{"type":"something_new"}"#).is_none());
        assert!(control("nope").is_none());
    }
}
