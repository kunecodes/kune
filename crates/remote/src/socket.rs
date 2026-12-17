use std::{sync::Arc, time::Duration};

use protocol::relay::{MAX_RELAY_FRAME, RELAY_SUBPROTOCOL};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{
        self,
        client::IntoClientRequest,
        http::{HeaderValue, StatusCode, header},
        protocol::WebSocketConfig,
    },
};

pub(crate) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) enum ConnectError {
    Unauthorized,
    Incompatible,
    Failed(String),
}

pub(crate) async fn connect(url: &str, token: &str) -> Result<Socket, ConnectError> {
    let mut request = url
        .into_client_request()
        .map_err(|error| ConnectError::Failed(error.to_string()))?;
    let bearer = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|error| ConnectError::Failed(error.to_string()))?;
    let headers = request.headers_mut();
    headers.insert(header::AUTHORIZATION, bearer);
    headers.insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_static(RELAY_SUBPROTOCOL),
    );
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_RELAY_FRAME))
        .max_frame_size(Some(MAX_RELAY_FRAME));
    let connecting =
        connect_async_tls_with_config(request, Some(config), true, Some(Connector::Rustls(tls())));
    match timeout(CONNECT_TIMEOUT, connecting).await {
        Err(_) => Err(ConnectError::Failed("timed out".into())),
        Ok(Ok((socket, _))) => Ok(socket),
        Ok(Err(tungstenite::Error::Http(response))) => Err(match response.status() {
            StatusCode::UNAUTHORIZED => ConnectError::Unauthorized,
            StatusCode::UPGRADE_REQUIRED => ConnectError::Incompatible,
            status => ConnectError::Failed(format!("HTTP {status}")),
        }),
        Ok(Err(error)) => Err(ConnectError::Failed(error.to_string())),
    }
}

// ring, like `account` and the host's release check: aws-lc-rs needs CMake and NASM on Windows.
#[allow(deprecated)]
fn tls() -> Arc<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("ring supports the default TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}
