use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    sync::mpsc,
    thread,
    time::Duration,
};

use anyhow::Context as _;
use client::{ClientInfo, Connection, HostInfo, Hosts, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use gpui::{App, Global, Hsla, Rgba};
use host::{
    AutoCompact, Caller, ClaudeCode, Codex, ComputerUse, CursorLook, FakeHarness, Grok, Host,
    HostConfig, HostError, KnownApp, Shell, WorktreeConfig, WorktreeLocation,
};
use identity::Identity;
use protocol::{HarnessId, WorktreeBase, WorktreeOptions};
use settings::{
    DeviceSettings, IdleCompact, Settings as _, SyncedSettings, TerminalShell, WorktreeStart,
};
use theme::{ActiveTheme as _, Theme};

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

/// Call after `settings::init` and `theme::init`.
pub fn init(identity: Identity, cx: &mut App) -> anyhow::Result<()> {
    let info = ClientInfo {
        device_id: identity.id(),
        name: "kune".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let host_info = HostInfo {
        id: identity.id(),
        name: identity.name().to_string(),
        local: true,
    };
    let device = cx.device_settings();
    let config = harnesses(HostConfig::new(identity, paths::host_db_file()), cx)
        .worktrees(worktrees(cx))
        .harnesses_off(harnesses_off(cx))
        .auto_compact(auto_compact(cx))
        .compact_idle(compact_idle(cx))
        .shell(shell(cx))
        .computer_use(computer_use(cx))
        .watch_usage(true);
    let mut applied = device.harness_paths.clone();
    let host = Host::start(config).map_err(|err| {
        let what = match &err {
            HostError::Store(_) => {
                format!(
                    "failed to open the database {}",
                    paths::host_db_file().display()
                )
            }
            _ => "failed to start the host".into(),
        };
        anyhow::Error::new(err).context(what)
    })?;
    let host = Arc::new(host);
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
    let mut applied = shell(cx);
    cx.observe_global::<DeviceSettings>(move |cx| {
        let wanted = shell(cx);
        if applied != wanted {
            cx.global::<LocalHost>().0.set_shell(wanted.clone());
            applied = wanted;
        }
    })
    .detach();
    let applied = Rc::new(RefCell::new(computer_use(cx)));
    let sync = move |cx: &mut App| {
        let wanted = computer_use(cx);
        if *applied.borrow() != wanted {
            (cx.global::<LocalHost>().0).set_computer_use(wanted.clone());
            applied.replace(wanted);
        }
    };
    cx.observe_global::<DeviceSettings>(sync.clone()).detach();
    cx.observe_global::<Theme>(sync).detach();
    let applied = Rc::new(RefCell::new(worktrees(cx)));
    let sync = move |cx: &mut App| {
        let config = worktrees(cx);
        if *applied.borrow() != config {
            cx.global::<LocalHost>().0.set_worktrees(config.clone());
            applied.replace(config);
        }
    };
    cx.observe_global::<DeviceSettings>(sync.clone()).detach();
    cx.observe_global::<SyncedSettings>(sync).detach();
    let mut applied = (auto_compact(cx), compact_idle(cx), harnesses_off(cx));
    cx.observe_global::<SyncedSettings>(move |cx| {
        let wanted = (auto_compact(cx), compact_idle(cx), harnesses_off(cx));
        if applied != wanted {
            let host = &cx.global::<LocalHost>().0;
            host.set_auto_compact(wanted.0.clone());
            host.set_compact_idle(wanted.1);
            host.set_harnesses_off(wanted.2.clone());
            applied = wanted;
        }
    })
    .detach();
    client::init(host_info, InProcessTransport(host), info, cx);
    let second = if cfg!(debug_assertions) && std::env::var_os("KUNE_DEBUG_SECOND_HOST").is_some() {
        start_second_host(cx)
            .inspect_err(|err| tracing::error!("couldn't start the second host: {err:#}"))
            .ok()
    } else {
        None
    };
    cx.on_app_quit(move |cx| {
        let mut hosts = vec![cx.global::<LocalHost>().0.clone()];
        hosts.extend(second.clone());
        for host in hosts {
            shutdown(host);
        }
        async {}
    })
    .detach();
    Ok(())
}

// Connects devices this one let in to the local host, as remote callers.
pub fn remote_callers(cx: &App) -> devices::ConnectHost {
    let host = cx.global::<LocalHost>().0.clone();
    Arc::new(move |device_id| {
        let host::Connection { tx, rx } = host.connect_as(Caller::Remote { device_id });
        remote::Connection { tx, rx }
    })
}

fn worktrees(cx: &App) -> WorktreeConfig {
    let settings = cx.settings();
    WorktreeConfig {
        location: match &cx.device_settings().worktree_location {
            settings::WorktreeLocation::DataFolder => {
                WorktreeLocation::Folder(paths::worktrees_dir().to_owned())
            }
            settings::WorktreeLocation::BesideProject => WorktreeLocation::BesideProject,
            settings::WorktreeLocation::Folder { path } => WorktreeLocation::Folder(path.clone()),
        },
        options: WorktreeOptions {
            prefix: settings.branch_prefix(),
            name: None,
            base: match settings.worktree_base {
                WorktreeStart::CurrentBranch => WorktreeBase::Current,
                WorktreeStart::DefaultBranch => WorktreeBase::Default,
            },
            copy: settings.worktree_files(),
        },
    }
}

fn harnesses_off(cx: &App) -> HashSet<HarnessId> {
    (cx.settings().harnesses_off())
        .map(|id| HarnessId::new(id.to_owned()))
        .collect()
}

fn auto_compact(cx: &App) -> HashMap<HarnessId, AutoCompact> {
    (cx.settings().auto_compact.iter())
        .map(|(id, auto_compact)| {
            let auto_compact = match *auto_compact {
                settings::AutoCompact::At(tokens) => AutoCompact::At(tokens),
                settings::AutoCompact::Never => AutoCompact::Never,
            };
            (HarnessId::new(id.clone()), auto_compact)
        })
        .collect()
}

fn shell(cx: &App) -> Option<Shell> {
    match &cx.device_settings().terminal_shell {
        TerminalShell::Automatic => None,
        TerminalShell::Program { path } => Some(Shell::Program(path.clone())),
        TerminalShell::Wsl { distribution } => Some(Shell::Wsl(distribution.clone())),
    }
}

// While agents may use this device's apps.
fn computer_use(cx: &App) -> Option<ComputerUse> {
    let device = cx.device_settings();
    if !(host::COMPUTER_USE && device.computer_use) {
        return None;
    }
    let blocked = (device.blocked_apps.iter().cloned())
        .map(|app| KnownApp {
            name: app.name,
            ids: app.ids,
            programs: app.programs,
        })
        .collect();
    Some(ComputerUse {
        look: cursor_look(cx),
        ask: device.computer_use_asks,
        typing: device.computer_use_types,
        blocked,
    })
}

fn cursor_look(cx: &App) -> CursorLook {
    let theme = cx.theme();
    let colors = &theme.colors;
    CursorLook {
        pointer: rgb(colors.text),
        edge: rgb(colors.bg),
        card: rgb(match theme.is_light() {
            true => colors.bg,
            false => colors.raised,
        }),
        border: rgb(colors.border),
        text: rgb(colors.text),
        muted: rgb(colors.muted),
    }
}

fn rgb(color: Hsla) -> [u8; 3] {
    let Rgba { r, g, b, .. } = color.into();
    [r, g, b].map(|part| (part * 255.).round() as u8)
}

fn compact_idle(cx: &App) -> bool {
    cx.settings().idle_compact == IdleCompact::BeforeCacheExpires
}

fn harnesses(mut config: HostConfig, cx: &App) -> HostConfig {
    let device = cx.device_settings();
    let claude = ClaudeCode::new(device.harness_path(HarnessId::CLAUDE_CODE.as_str()));
    let ollama_host = std::env::var("OLLAMA_HOST").ok();
    config = config
        .harness(claude.ollama(ollama_host.as_deref()))
        .harness(claude)
        .harness(Codex::new(device.harness_path(HarnessId::CODEX.as_str())))
        .harness(Grok::new(
            device.harness_path(HarnessId::GROK.as_str()),
            paths::data_dir().join("grok"),
        ));
    if cfg!(debug_assertions) {
        config = config.harness(FakeHarness::new());
    }
    config
}

// A second in-process host with its own identity and database, to work on
// multi-host UI without a relay. Debug builds only, behind KUNE_DEBUG_SECOND_HOST.
fn start_second_host(cx: &mut App) -> anyhow::Result<Arc<Host>> {
    let dir = paths::home_dir().join("debug-second-host");
    std::fs::create_dir_all(&dir).context("failed to create the second host's folder")?;
    let identity = Identity::load_or_create_in(&dir).context("failed to load its identity")?;
    let host_info = HostInfo {
        id: identity.id(),
        name: "Second host".into(),
        local: false,
    };
    let config = harnesses(HostConfig::new(identity, dir.join("host.db")), cx);
    let host = Arc::new(Host::start(config).context("failed to start it")?);
    Hosts::global(cx).update(cx, |hosts, cx| {
        hosts.add(host_info, InProcessTransport(host.clone()), cx);
    });
    Ok(host)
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
