#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use app_shell::AppShell;
use assets::Assets;
use gpui::{App, AppContext, QuitMode, Task, TaskExt, WindowHandle, WindowOptions, px, size};
use gpui_platform::application;
use settings::Settings;
use updater::{Predecessor, Stand};

mod app_identity;
mod installed;
mod local_host;
mod native;
mod restart;
mod single_instance;

fn main() {
    paths::ensure_dirs().expect("failed to create Kune data directories");
    let _log_guard = logging::init("kune");
    installed::announce();
    // Started by an update: the lock is the old version's until its window is ours.
    let predecessor = Predecessor::connect();
    let instance = match &predecessor {
        Some(_) => None,
        None => match single_instance::acquire(single_instance::Message::Activate) {
            Ok(Some(instance)) => Some(instance),
            Ok(None) => {
                tracing::info!("Kune is already running; activated it");
                return;
            }
            Err(err) => {
                tracing::error!("{err:#}");
                std::process::exit(1);
            }
        },
    };
    let identity = identity::Identity::load_or_create().expect("failed to load device identity");
    tracing::info!(device_id = %identity.id(), name = identity.name(), "loaded device identity");
    let device = account::DeviceInfo {
        id: identity.id(),
        name: identity.name().to_owned(),
        public_key: identity.public_key(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let this_device = devices::ThisDevice::new(&identity);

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
            settings::init(cx);
            if let Err(err) = local_host::init(identity, cx) {
                tracing::error!("{err:#}");
                cx.quit();
                return;
            }
            theme::init(cx);
            ui::init(cx);
            link_preview::init(cx);
            command_palette::init(cx);
            sidebar::init(cx);
            keymap::init(cx);
            account::init(device, cx);
            if let Err(err) = devices::init(this_device, local_host::remote_callers(cx), cx) {
                tracing::error!("couldn't load remote access trust: {err:#}");
            }
            updater::init(env!("CARGO_PKG_VERSION"), cx);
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
