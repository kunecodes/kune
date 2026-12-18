use std::{
    convert::Infallible,
    fmt, io,
    net::{Ipv4Addr, TcpListener as StdListener},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::Incoming,
    header::{self, HeaderMap, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use serde_json::Value;

use crate::{Backend, Origin, jsonrpc};

const PATH: &str = "/mcp";
const MAX_BODY: usize = 1024 * 1024;
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

// Binds a port on the loopback. Nothing is served until `Listener::serve` runs.
pub fn bind() -> io::Result<(Server, Listener)> {
    let listener = StdListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let inner = Arc::new(Inner {
        port: listener.local_addr()?.port(),
        grants: Mutex::new(Vec::new()),
    });
    let server = Server {
        inner: inner.clone(),
    };
    Ok((server, Listener { listener, inner }))
}

// Hands out grants; cheap to clone.
#[derive(Clone)]
pub struct Server {
    inner: Arc<Inner>,
}

impl Server {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}{PATH}", self.inner.port)
    }

    pub fn grant(&self, origin: Origin) -> Grant {
        let token = token();
        lock(&self.inner.grants).push((token.clone(), origin));
        Grant {
            endpoint: Endpoint {
                url: self.url(),
                token,
            },
            inner: Arc::downgrade(&self.inner),
        }
    }
}

struct Inner {
    port: u16,
    grants: Mutex<Vec<(String, Origin)>>,
}

impl Inner {
    fn origin(&self, headers: &HeaderMap) -> Option<Origin> {
        let presented = (headers.get(header::AUTHORIZATION)?.to_str().ok())?
            .strip_prefix("Bearer ")?
            .trim();
        (lock(&self.grants).iter())
            .find(|(token, _)| same_token(token, presented))
            .map(|(_, origin)| *origin)
    }
}

// One agent session's way in; dropping it revokes the token.
pub struct Grant {
    endpoint: Endpoint,
    inner: Weak<Inner>,
}

impl Grant {
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            lock(&inner.grants).retain(|(token, _)| *token != self.endpoint.token);
        }
    }
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Grant").field(&self.endpoint).finish()
    }
}

// Sent as `Authorization: Bearer <token>`.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub url: String,
    pub token: String,
}

impl Endpoint {
    pub fn authorization(&self) -> String {
        format!("Bearer {}", self.token)
    }
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

pub struct Listener {
    listener: StdListener,
    inner: Arc<Inner>,
}

impl Listener {
    // Runs until the runtime stops.
    pub async fn serve(self, backend: impl Backend) {
        let Self { listener, inner } = self;
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(listener) => listener,
            Err(error) => {
                tracing::error!(%error, "couldn't serve MCP");
                return;
            }
        };
        tracing::info!(port = inner.port, "serving MCP");
        let backend: Arc<dyn Backend> = Arc::new(backend);
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(error) => {
                    tracing::debug!(%error, "couldn't accept an MCP connection");
                    tokio::time::sleep(ACCEPT_BACKOFF).await;
                    continue;
                }
            };
            let inner = inner.clone();
            let backend = backend.clone();
            let service = service_fn(move |request| {
                let inner = inner.clone();
                let backend = backend.clone();
                async move {
                    let (method, path) =
                        (request.method().clone(), request.uri().path().to_owned());
                    let response = handle(&inner, backend.as_ref(), request).await;
                    tracing::debug!(%method, path, status = %response.status(), "MCP HTTP request");
                    Ok::<_, Infallible>(response)
                }
            });
            tokio::spawn(async move {
                let connection =
                    http1::Builder::new().serve_connection(TokioIo::new(stream), service);
                if let Err(error) = connection.await {
                    tracing::debug!(%error, "MCP connection ended");
                }
            });
        }
    }
}

// Streamable HTTP without the optional parts: one JSON reply per POST, no event stream and no
// session IDs.
async fn handle(
    inner: &Inner,
    backend: &dyn Backend,
    request: Request<Incoming>,
) -> Response<Full<Bytes>> {
    let headers = request.headers();
    // Agents send no `Origin` and our own `Host`; a web page in a browser can't do either, DNS
    // rebinding included.
    if headers.contains_key(header::ORIGIN) || !host_allowed(headers, inner.port) {
        return status(StatusCode::FORBIDDEN);
    }
    if request.uri().path() != PATH {
        return status(StatusCode::NOT_FOUND);
    }
    if request.method() != Method::POST {
        let mut response = status(StatusCode::METHOD_NOT_ALLOWED);
        (response.headers_mut()).insert(header::ALLOW, HeaderValue::from_static("POST"));
        return response;
    }
    let Some(origin) = inner.origin(headers) else {
        return status(StatusCode::UNAUTHORIZED);
    };
    let body = match Limited::new(request.into_body(), MAX_BODY).collect().await {
        Ok(body) => body.to_bytes(),
        Err(_) => return status(StatusCode::PAYLOAD_TOO_LARGE),
    };
    let reply = match serde_json::from_slice::<Value>(&body) {
        Ok(message) => jsonrpc::handle(backend, origin, message).await,
        Err(error) => Some(jsonrpc::parse_error(&error)),
    };
    match reply {
        Some(reply) => json(&reply),
        None => status(StatusCode::ACCEPTED),
    }
}

fn host_allowed(headers: &HeaderMap, port: u16) -> bool {
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
    else {
        return false;
    };
    let host = host.trim().to_ascii_lowercase();
    ["127.0.0.1", "localhost"]
        .iter()
        .any(|name| host == format!("{name}:{port}"))
}

fn status(status: StatusCode) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::default());
    *response.status_mut() = status;
    response
}

fn json(value: &Value) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(value.to_string())));
    (response.headers_mut()).insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

fn token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random number generator failed");
    hex::encode(bytes)
}

fn same_token(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
