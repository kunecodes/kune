#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use anyhow::Context as _;
use app_shell::AppShell;
use assets::Assets;
use gpui::{App, AppContext, QuitMode, Task, TaskExt, WindowHandle, WindowOptions, px, size};
use gpui_platform::application;
use identity::Identity;
use settings::Settings;
use updater::{Predecessor, Stand};

mod app_identity;
mod installed;
mod local_host;
mod native;
mod restart;
mod single_instance;
mod startup_error;

fn main() {
    let dirs = paths::ensure_dirs().context("failed to create Kune's folders");
    let _log_guard = logging::init("kune");
    installed::announce();
    // Started by an update: the lock is the old version's until its window is ours.
    let predecessor = Predecessor::connect();
    let instance = match &predecessor {
        Some(_) => Ok(None),
        None => match single_instance::acquire(single_instance::Message::Activate) {
            Ok(None) => {
                tracing::info!("Kune is already running; activated it");
                return;
            }
            acquired => acquired,
        },
    };
    let (instance, identity) = match dirs.and(instance) {
        Ok(instance) => (
            instance,
            Identity::load_or_create().context("failed to load the device identity"),
        ),
        Err(err) => (None, Err(err)),
    };

    application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            if let Err(err) = Assets.load_fonts(cx) {
                tracing::error!("failed to load fonts: {err:#}");
            }
            app_identity::set(cx);
            if let Some(instance) = instance {
                instance.serve(cx);
            }
            settings::init(updater::build_channel(env!("CARGO_PKG_VERSION")), cx);
            theme::init(cx);
            let started = identity.and_then(|identity| start_host(identity, cx));
            ui::init(cx);
            let (device, this_device) = match started {
                Ok(started) => started,
                Err(err) => {
                    tracing::error!("couldn't start: {err:#}");
                    match predecessor {
                        // It goes back to its own version and says so itself.
                        Some(_) => cx.quit(),
                        None => startup_error::show(&err, cx),
                    }
                    return;
                }
            };
            link_preview::init(cx);
            html_page::init(cx);
            command_palette::init(cx);
            sidebar::init(cx);
            keymap::init(cx);
            account::init(device, cx);
            if let Err(err) = devices::init(this_device, local_host::remote_callers(cx), cx) {
                tracing::error!("couldn't load remote access trust: {err:#}");
            }
            updater::init(env!("CARGO_PKG_VERSION"), cx);
            voice::init(cx);
            app_shell::init(cx);
            thread_view::init(cx);
            thread_view::init_drafts(cx);
            file_view::init_unsaved(cx);
            match predecessor {
                Some(predecessor) => restart::take_over(predecessor, cx),
                None => {
                    open_window(None, cx).detach_and_log_err(cx);
                    cx.activate(true);
                    cx.spawn(async move |cx| restart::clean_up(cx).await)
                        .detach();
                }
            }
        });
}

fn start_host(
    identity: Identity,
    cx: &mut App,
) -> anyhow::Result<(account::DeviceInfo, devices::ThisDevice)> {
    tracing::info!(device_id = %identity.id(), name = identity.name(), "loaded device identity");
    let device = account::DeviceInfo {
        id: identity.id(),
        name: identity.name().to_owned(),
        public_key: identity.public_key(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let this_device = devices::ThisDevice::new(&identity);
    local_host::init(identity, cx)?;
    Ok((device, this_device))
}

// `stand`: the window of the version before, to open this one over.
fn open_window(
    stand: Option<&Stand>,
    cx: &mut App,
) -> Task<anyhow::Result<WindowHandle<AppShell>>> {
    let state = match stand {
        Some(stand) => stand.window.clone(),
        None => cx.device_settings().window.clone(),
    };
    let (window_bounds, display_id) =
        platform::restore_window_bounds(state, size(px(1200.0), px(800.0)), cx);
    let active = stand.is_none_or(|stand| stand.active);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(window_bounds),
            display_id,
            window_min_size: Some(size(px(800.0), px(500.0))),
            focus: active,
            // On Windows it's shown by `native::show_over`, without the system's animation.
            show: stand.is_none() || !active || !cfg!(windows),
            ..platform::window_options()
        },
        |window, cx| {
            cx.new(|cx| {
                platform::persist_window_state(window, cx);
                AppShell::new(window, cx)
            })
        },
    );
    cx.spawn(async move |cx| {
        let window = opened.await?;
        cx.update(|cx| restart::init(window, cx));
        Ok(window)
    })
}
