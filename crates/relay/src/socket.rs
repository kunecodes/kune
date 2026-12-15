use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use futures::{SinkExt as _, StreamExt as _};
use protocol::{
    DeviceId,
    relay::{
        HEADER_LEN, LOGIN_NONCE_LEN, LoginMessage, NOISE_MAX_MESSAGE, RelayFrame, login_payload,
    },
};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use url::Url;

use crate::{LinkError, xeddsa};

pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(10);

const MAX_WS_MESSAGE: usize = HEADER_LEN + NOISE_MAX_MESSAGE;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub struct Socket {
    ws: Ws,
}

impl Socket {
    pub async fn connect(
        relay_url: &str,
        device: DeviceId,
        private_key: &[u8; 32],
    ) -> Result<Self, LinkError> {
        let url = parse_url(relay_url)?;
        tokio::time::timeout(LOGIN_TIMEOUT, async {
            let config = WebSocketConfig::default()
                .max_message_size(Some(MAX_WS_MESSAGE))
                .max_frame_size(Some(MAX_WS_MESSAGE));
            let (mut ws, _) = tokio_tungstenite::connect_async_tls_with_config(
                url.as_str(),
                Some(config),
                true,
                Some(Connector::Rustls(tls_config()?)),
            )
            .await?;
            login(&mut ws, device, private_key).await?;
            Ok(Self { ws })
        })
        .await
        .map_err(|_| LinkError::Timeout)?
    }

    pub async fn send(&mut self, frame: &RelayFrame) -> Result<(), LinkError> {
        self.ws.send(Message::binary(frame.encode()?)).await?;
        Ok(())
    }

    /// Cancel-safe.
    pub async fn recv(&mut self) -> Result<Option<RelayFrame>, LinkError> {
        while let Some(message) = self.ws.next().await {
            match message? {
                Message::Binary(bytes) => return Ok(Some(RelayFrame::decode(&bytes)?)),
                Message::Close(_) => return Ok(None),
                _ => {}
            }
        }
        Ok(None)
    }

    pub async fn close(mut self) {
        let _ = self.ws.close(None).await;
    }
}

async fn login(ws: &mut Ws, device: DeviceId, private_key: &[u8; 32]) -> Result<(), LinkError> {
    let LoginMessage::Challenge { nonce } = next_login_message(ws).await? else {
        return Err(LinkError::Login("expected a challenge".into()));
    };
    let nonce: [u8; LOGIN_NONCE_LEN] = hex::decode(&nonce)
        .ok()
        .and_then(|nonce| nonce.try_into().ok())
        .ok_or_else(|| LinkError::Login("malformed challenge".into()))?;
    let signature = xeddsa::sign(private_key, &login_payload(&nonce, device));
    let login = LoginMessage::Login {
        device_id: device,
        public_key: xeddsa::public_key(private_key),
        signature: hex::encode(signature),
    };
    let text = serde_json::to_string(&login).expect("login messages serialize");
    ws.send(Message::text(text)).await?;
    match next_login_message(ws).await? {
        LoginMessage::Welcome => Ok(()),
        _ => Err(LinkError::Login("expected a welcome".into())),
    }
}

async fn next_login_message(ws: &mut Ws) -> Result<LoginMessage, LinkError> {
    while let Some(message) = ws.next().await {
        match message? {
            Message::Text(text) => {
                return serde_json::from_str(&text)
                    .map_err(|_| LinkError::Login("malformed login message".into()));
            }
            Message::Close(frame) => {
                let reason = frame
                    .map(|frame| frame.reason.to_string())
                    .unwrap_or_default();
                return Err(LinkError::LoginRefused(reason));
            }
            _ => {}
        }
    }
    Err(LinkError::RelayClosed)
}

fn parse_url(relay_url: &str) -> Result<Url, LinkError> {
    let invalid = |reason: String| LinkError::InvalidUrl {
        url: relay_url.to_owned(),
        reason,
    };
    let url = Url::parse(relay_url).map_err(|error| invalid(error.to_string()))?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(invalid("expected ws:// or wss://".into()));
    }
    Ok(url)
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, LinkError> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(config.clone());
    }
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(CONFIG.get_or_init(|| Arc::new(config)).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_websocket_urls() {
        assert!(parse_url("wss://kune.codes/relay").is_ok());
        assert!(parse_url("ws://127.0.0.1:8787/relay").is_ok());
        assert!(matches!(
            parse_url("https://kune.codes/relay"),
            Err(LinkError::InvalidUrl { .. })
        ));
        assert!(matches!(
            parse_url("nope"),
            Err(LinkError::InvalidUrl { .. })
        ));
    }
}
