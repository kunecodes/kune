use std::{collections::BTreeSet, sync::Arc, sync::mpsc, thread, time::Duration};

use anyhow::Context as _;
use client::{ClientInfo, Connection, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use gpui::{App, Global};
use host::{ClaudeCode, Codex, FakeHarness, Host, HostConfig};
use identity::Identity;
use protocol::HarnessId;
use settings::{DeviceSettings, Settings as _};

/// GPUI only waits 200 ms for quit handlers; stopping the host can take longer.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

pub struct LocalHost(pub Arc<Host>);

impl Global for LocalHost {}

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

// Each device let in through the relay gets its own connection to this host.
pub fn serve(cx: &App) -> remote::Serve {
    let host = cx.global::<LocalHost>().0.clone();
    Arc::new(move || {
        let host::Connection { tx, rx } = host.connect();
        remote::Connection { tx, rx }
    })
}

/// Call after `settings::init`.
pub fn init(identity: Identity, cx: &mut App) -> anyhow::Result<()> {
    let info = ClientInfo {
        device_id: identity.id(),
        name: "kune".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let device = cx.device_settings();
    let mut config = HostConfig::new(identity, paths::host_db_file())
        .harness(ClaudeCode::new(
            device.harness_path(HarnessId::CLAUDE_CODE.as_str()),
        ))
        .harness(Codex::new(device.harness_path(HarnessId::CODEX.as_str())));
    if cfg!(debug_assertions) {
        config = config.harness(FakeHarness::new());
    }
    let mut applied = device.harness_paths.clone();
    let host = Arc::new(Host::start(config).context("failed to start the host")?);
    cx.set_global(LocalHost(host.clone()));
    cx.observe_global::<DeviceSettings>(move |cx| {
        let paths = &cx.device_settings().harness_paths;
        if *paths == applied {
            return;
        }
        let host = &cx.global::<LocalHost>().0;
        let ids: BTreeSet<&String> = applied.keys().chain(paths.keys()).collect();
        for id in ids {
            if applied.get(id) != paths.get(id) {
                host.set_harness_path(HarnessId::new(id.clone()), paths.get(id).cloned());
            }
        }
        applied = paths.clone();
    })
    .detach();
    client::init(InProcessTransport(host), info, cx);
    cx.on_app_quit(|cx| {
        shutdown(cx.global::<LocalHost>().0.clone());
        async {}
    })
    .detach();
    Ok(())
}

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
