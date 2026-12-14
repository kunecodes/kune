use std::sync::{Arc, OnceLock};

use futures::{SinkExt as _, StreamExt as _};
use protocol::{
    DeviceId,
    relay::{HEADER_LEN, NOISE_MAX_MESSAGE, RelayFrame},
};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use url::Url;

use crate::LinkError;

const MAX_WS_MESSAGE: usize = HEADER_LEN + NOISE_MAX_MESSAGE;

/// One device's WebSocket to the relay, carrying `RelayFrame`s as binary messages.
pub struct Socket {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Socket {
    /// `relay_url` is `ws://` or `wss://`; the device announces itself with a `device` query parameter.
    pub async fn connect(relay_url: &str, device: DeviceId) -> Result<Self, LinkError> {
        let url = relay_url_for(relay_url, device)?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_WS_MESSAGE))
            .max_frame_size(Some(MAX_WS_MESSAGE));
        let (ws, _) = tokio_tungstenite::connect_async_tls_with_config(
            url.as_str(),
            Some(config),
            true,
            Some(Connector::Rustls(tls_config()?)),
        )
        .await?;
        Ok(Self { ws })
    }

    pub async fn send(&mut self, frame: &RelayFrame) -> Result<(), LinkError> {
        self.ws.send(Message::binary(frame.encode()?)).await?;
        Ok(())
    }

    /// `None` once the relay closes the socket. Cancel-safe.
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

fn relay_url_for(relay_url: &str, device: DeviceId) -> Result<Url, LinkError> {
    let invalid = |reason: String| LinkError::InvalidUrl {
        url: relay_url.to_owned(),
        reason,
    };
    let mut url = Url::parse(relay_url).map_err(|error| invalid(error.to_string()))?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(invalid("expected ws:// or wss://".into()));
    }
    url.query_pairs_mut()
        .append_pair("device", &device.to_string());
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
    use uuid::Uuid;

    use super::*;

    #[test]
    fn adds_the_device_to_the_url() {
        let device = DeviceId::from_uuid(Uuid::from_u128(1));
        let url = relay_url_for("wss://kune.codes/relay?v=1", device).unwrap();
        assert_eq!(
            url.as_str(),
            "wss://kune.codes/relay?v=1&device=00000000-0000-0000-0000-000000000001"
        );
        assert!(matches!(
            relay_url_for("https://kune.codes/relay", device),
            Err(LinkError::InvalidUrl { .. })
        ));
        assert!(matches!(
            relay_url_for("nope", device),
            Err(LinkError::InvalidUrl { .. })
        ));
    }
}
