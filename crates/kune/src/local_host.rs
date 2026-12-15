use std::{collections::HashMap, sync::Arc, sync::mpsc, thread, time::Duration};

use anyhow::Context as _;
use client::{
    ClientInfo, Connection, HostSpec, HostTarget, Hosts, LocalDevice, RelayTransport, Transport,
    TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{App, AsyncApp, Entity, Global};
use host::{ClaudeCode, FakeHarness, Host, HostConfig, RelayConfig, RelayListener};
use identity::Identity;
use protocol::{DeviceId, PairedDevice};
use settings::Settings as _;

/// GPUI only waits 200 ms for quit handlers; stopping the host can take longer.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

pub struct LocalHost {
    pub host: Arc<Host>,
    _relay: Option<RelayListener>,
}

impl Global for LocalHost {}

struct InProcessTransport(Arc<Host>);

impl Transport for InProcessTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

/// Call after `settings::init`.
pub fn init(identity: Identity, cx: &mut App) -> anyhow::Result<()> {
    let info = ClientInfo {
        device_id: identity.id(),
        name: "kune".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let local = HostSpec {
        id: identity.id(),
        name: identity.name().to_owned(),
        local: true,
    };
    let device = LocalDevice::new(identity.id(), identity.private_key().to_bytes());
    let claude_path = cx.device_settings().claude_path.clone();
    let mut config = HostConfig::new(identity, paths::host_db_file())
        .harness(ClaudeCode::new(claude_path.as_deref()));
    if cfg!(debug_assertions) {
        config = config.harness(FakeHarness::new());
    }
    let host = Arc::new(Host::start(config).context("failed to start the host")?);
    let relay_url = cx.device_settings().relay_url.clone();
    let relay = (relay_url.clone()).map(|url| host.listen_on_relay(RelayConfig::new(url)));
    cx.set_global(LocalHost {
        host: host.clone(),
        _relay: relay,
    });

    let hosts = client::init(cx);
    hosts.update(cx, |hosts, cx| {
        hosts.add(local, InProcessTransport(host.clone()), info.clone(), cx)
    });
    if let Some(relay_url) = relay_url {
        let remotes = RemoteHosts {
            hosts,
            relay_url,
            device,
            info,
        };
        let paired = host.paired_devices().subscribe();
        cx.spawn(async move |cx| remotes.follow(paired, cx).await)
            .detach();
    }

    cx.on_app_quit(|cx| {
        shutdown(cx.global::<LocalHost>().host.clone());
        async {}
    })
    .detach();
    Ok(())
}

// Every paired device runs a host of its own, reached through the relay.
struct RemoteHosts {
    hosts: Entity<Hosts>,
    relay_url: String,
    device: LocalDevice,
    info: ClientInfo,
}

impl RemoteHosts {
    async fn follow(
        self,
        mut paired: tokio::sync::watch::Receiver<HashMap<DeviceId, PairedDevice>>,
        cx: &mut AsyncApp,
    ) {
        loop {
            let devices = paired.borrow_and_update().clone();
            cx.update(|cx| self.sync(devices, cx));
            if paired.changed().await.is_err() {
                return;
            }
        }
    }

    fn sync(&self, devices: HashMap<DeviceId, PairedDevice>, cx: &mut App) {
        self.hosts.update(cx, |hosts, cx| {
            let stale: Vec<DeviceId> = (hosts.clients())
                .filter(|client| !client.is_local() && !devices.contains_key(&client.host_id()))
                .map(|client| client.host_id())
                .collect();
            for id in stale {
                hosts.remove(id, cx);
            }
            for device in devices.into_values() {
                if hosts.get(device.id).is_some() {
                    continue;
                }
                let target = HostTarget {
                    relay_url: self.relay_url.clone(),
                    host_id: device.id,
                    host_key: device.public_key,
                };
                let transport = match RelayTransport::new(self.device.clone(), target) {
                    Ok(transport) => transport,
                    Err(err) => {
                        tracing::error!(device = %device.id, "couldn't start a relay transport: {err}");
                        continue;
                    }
                };
                let spec = HostSpec {
                    id: device.id,
                    name: device.name,
                    local: false,
                };
                hosts.add(spec, transport, self.info.clone(), cx);
            }
        });
    }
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
