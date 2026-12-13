use std::{sync::Arc, sync::mpsc, thread, time::Duration};

use anyhow::Context as _;
use client::{ClientInfo, Connection, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use gpui::{App, Global};
use host::{Host, HostConfig};
use identity::Identity;
use settings::Settings;

/// GPUI only waits 200 ms for quit handlers; a session can take seconds to stop. Anything still
/// open past this is ended as `Stopped` on the next start.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// The host this app runs in-process.
pub struct LocalHost(pub Arc<Host>);

impl Global for LocalHost {}

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

/// Starts the host, connects the client to it, and stops it on quit. Call after
/// `settings::init`.
pub fn init(identity: Identity, cx: &mut App) -> anyhow::Result<()> {
    let info = ClientInfo {
        device_id: identity.id(),
        name: "kune".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let mut config = HostConfig::new(identity);
    config.claude_path = cx.device_settings().claude_path.clone();
    let host = Arc::new(Host::start(config).context("failed to start the host")?);
    cx.set_global(LocalHost(host.clone()));
    client::init(InProcessTransport(host), info, cx);
    cx.on_app_quit(|cx| {
        shutdown(cx.global::<LocalHost>().0.clone());
        async {}
    })
    .detach();
    Ok(())
}

/// Blocks quitting until the host has stopped, or `SHUTDOWN_TIMEOUT` passes.
fn shutdown(host: Arc<Host>) {
    let (done_tx, done_rx) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("kune-host-shutdown".into())
        .spawn(move || {
            futures::executor::block_on(host.shutdown());
            let _ = done_tx.send(());
        });
    if let Err(err) = spawned {
        tracing::error!("couldn't stop the host: {err}");
        return;
    }
    if done_rx.recv_timeout(SHUTDOWN_TIMEOUT).is_err() {
        tracing::warn!("host didn't stop within {SHUTDOWN_TIMEOUT:?}; quitting anyway");
    }
}
