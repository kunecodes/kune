// Restarting into an update. The old process keeps its window up until the new one has drawn
// the same frame over it; docs/crates/kune.md has the whole exchange.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use app_shell::AppShell;
use futures::{FutureExt as _, future::Either, pin_mut};
use gpui::{App, AppContext as _, AsyncApp, Window, WindowHandle};
use host::Host;
use updater::{Baton, Predecessor, Stand, Successor, Swapped, Updater, UpdaterEvent};

use crate::{installed, local_host::LocalHost, native, single_instance};

// Debug and slow machines included; the mark keeps moving meanwhile.
const START_TIMEOUT: Duration = Duration::from_secs(30);
const SHOW_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(8);
// For the new window's frame to reach the screen before the old one leaves.
const OVERLAP: Duration = Duration::from_millis(120);

pub fn init(window: WindowHandle<AppShell>, cx: &mut App) {
    cx.subscribe(&Updater::global(cx), move |updater, event, cx| {
        if *event != UpdaterEvent::Restart {
            return;
        }
        let Some(swapped) = updater.update(cx, |updater, _| updater.take_swapped()) else {
            return;
        };
        cx.spawn(async move |cx| hand_over(window, swapped, cx).await)
            .detach();
    })
    .detach();
}

async fn hand_over(window: WindowHandle<AppShell>, swapped: Swapped, cx: &mut AsyncApp) {
    let version = cx.update(|cx| Updater::global(cx).read(cx).current().to_string());
    window
        .update(cx, |shell, window, cx| shell.fold(window, cx))
        .ok();
    cx.background_executor().timer(app_shell::COVERED).await;
    let host = cx.update(|cx| {
        settings::flush(cx);
        thread_view::flush_drafts(cx);
        file_view::flush_unsaved(cx);
        if let Some(devices) = devices::Devices::try_global(cx) {
            devices.update(cx, |devices, cx| devices.close(cx));
        }
        cx.global::<LocalHost>().0.clone()
    });
    let stopped = stop(host, cx).await;
    let database = Database::new(paths::host_db_file());
    let kept = database.clone();
    cx.background_spawn(async move { kept.keep() }).await;

    let executable = swapped.executable();
    let mut baton = Baton {
        from: version,
        stopped,
        failed: None,
    };
    let Err(error) = pass(window, &executable, &baton, cx).await else {
        return;
    };
    let failed = cx.update(|cx| {
        let updater = Updater::global(cx);
        let available = updater.read(cx).available();
        available.map(|release| release.version.to_string())
    });
    tracing::error!(?failed, %error, "the new version didn't start; going back");
    let reverted = cx
        .background_spawn(async move {
            swapped.revert()?;
            database.restore()
        })
        .await;
    if let Err(error) = reverted {
        tracing::error!(%error, "couldn't go back to the version before");
    }
    // This process has stopped its host by now, so this version starts over too.
    baton.failed = Some(failed.unwrap_or_else(|| "The update".into()));
    if let Err(error) = pass(window, &executable, &baton, cx).await {
        tracing::error!(%error, "couldn't start this version again");
        // Without this process in its way.
        if let Err(error) = Command::new(&executable).spawn() {
            tracing::error!(%error, "couldn't start Kune");
        }
        cx.update(|cx| cx.quit());
    }
}

async fn stop(host: Arc<Host>, cx: &AsyncApp) -> usize {
    let stopped = cx.background_spawn(async move {
        let stopped = host.stop_threads_for_update().await;
        host.shutdown().await;
        stopped
    });
    within(STOP_TIMEOUT, stopped, cx).await.unwrap_or_else(|| {
        tracing::warn!("the host didn't stop in time for the update");
        0
    })
}

// Starts Kune again and quits once it has the window.
async fn pass(
    window: WindowHandle<AppShell>,
    executable: &Path,
    baton: &Baton,
    cx: &mut AsyncApp,
) -> io::Result<()> {
    let (path, baton) = (executable.to_owned(), baton.clone());
    let mut successor = cx
        .background_spawn(async move { Successor::start(&path, &baton, START_TIMEOUT) })
        .await?;
    let taken = take_window(window, &mut successor, cx).await;
    if taken.is_err() {
        cx.background_spawn(async move { successor.kill() }).await;
        return taken;
    }
    cx.background_executor().timer(OVERLAP).await;
    tracing::info!("the new version has taken over; quitting");
    cx.update(|cx| cx.quit());
    // Its socket closes with this process, which tells the other it's gone.
    std::mem::forget(successor);
    Ok(())
}

async fn take_window(
    window: WindowHandle<AppShell>,
    successor: &mut Successor,
    cx: &mut AsyncApp,
) -> io::Result<()> {
    if within(START_TIMEOUT, successor.ready(), cx).await != Some(true) {
        return Err(io::Error::other("it didn't get ready"));
    }
    let gone = |_| io::Error::other("the window was closed");
    let rest = window
        .update(cx, |shell, _, _| shell.rest())
        .map_err(gone)?;
    cx.background_executor().timer(rest).await;
    // A little longer, so the still frame has been drawn.
    cx.background_executor().timer(OVERLAP).await;
    let process = successor.process_id();
    let stand = window
        .update(cx, |_, window, cx| {
            native::let_go(window, process);
            stand(window, cx)
        })
        .map_err(gone)?;
    successor.show(stand)?;
    match within(SHOW_TIMEOUT, successor.shown(), cx).await {
        Some(true) => Ok(()),
        _ => Err(io::Error::other("it didn't show its window")),
    }
}

fn stand(window: &Window, cx: &App) -> Stand {
    Stand {
        window: platform::window_state(window, cx),
        active: window.is_window_active(),
        minimized: native::is_minimized(window),
        handle: native::handle(window),
    }
}

async fn within<T>(limit: Duration, wait: impl Future<Output = T>, cx: &AsyncApp) -> Option<T> {
    let timer = cx.background_executor().timer(limit).fuse();
    pin_mut!(wait, timer);
    match futures::future::select(wait, timer).await {
        Either::Left((value, _)) => Some(value),
        Either::Right(_) => None,
    }
}

// The new process: opens its window over the old one's, and becomes the only one running.
pub fn take_over(mut predecessor: Predecessor, cx: &mut App) {
    cx.spawn(async move |cx| {
        let baton = predecessor.baton.clone();
        tracing::info!(from = baton.from, failed = ?baton.failed, "taking over");
        let stand = match predecessor.ready() {
            Ok(()) => predecessor.show().await,
            Err(_) => None,
        };
        // Closed by the user on the way: the update is in place for the next start.
        let Some(stand) = stand else {
            tracing::info!("the version before is gone; quitting");
            cx.update(|cx| cx.quit());
            return;
        };
        let window = cx.update(|cx| crate::open_window(Some(&stand), cx)).await;
        let window = match window {
            Ok(window) => window,
            Err(error) => {
                tracing::error!("couldn't open the window: {error:#}");
                cx.update(|cx| cx.quit());
                return;
            }
        };
        let (drawn_tx, drawn) = futures::channel::oneshot::channel();
        window
            .update(cx, |shell, window, cx| {
                shell.arrive(&baton, cx);
                native::show_over(window, &stand);
                // The second frame starts once the first is out.
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |_, _| {
                        let _ = drawn_tx.send(());
                    });
                });
                window.refresh();
            })
            .ok();
        // A minimized window doesn't draw.
        within(SHOW_TIMEOUT / 4, drawn, cx).await;
        if let Err(error) = predecessor.shown() {
            tracing::warn!(%error, "the version before left early");
        }
        within(SHOW_TIMEOUT, predecessor.gone(), cx).await;
        window
            .update(cx, |shell, window, cx| {
                native::settled(window);
                shell.unfold(cx);
            })
            .ok();
        settle(cx).await;
    })
    .detach();
}

async fn settle(cx: &mut AsyncApp) {
    let primary = cx
        .background_spawn(async { single_instance::take_over() })
        .await;
    match primary {
        Ok(primary) => cx.update(|cx| primary.serve(cx)),
        Err(error) => tracing::error!("couldn't become the running Kune: {error:#}"),
    }
    clean_up(cx).await;
}

// What an update left, once nothing needs it.
pub async fn clean_up(cx: &mut AsyncApp) {
    let clean_up = cx.update(|cx| Updater::global(cx).read(cx).clean_up());
    cx.background_spawn(async move {
        Database::new(paths::host_db_file()).forget();
        clean_up();
        installed::record_version();
    })
    .await;
}

// A new version can change the database into one the version before refuses to open, so there's
// a copy until the new one is up.
#[derive(Clone)]
struct Database {
    file: PathBuf,
    copy: PathBuf,
}

impl Database {
    fn new(file: &Path) -> Self {
        Self {
            file: file.to_owned(),
            copy: file.with_extension("db.before-update"),
        }
    }

    // SQLite keeps what isn't in the file yet beside it.
    fn parts(&self) -> [(PathBuf, PathBuf); 3] {
        ["", "-wal", "-shm"].map(|suffix| {
            let with = |path: &Path| {
                let mut path = path.as_os_str().to_owned();
                path.push(suffix);
                PathBuf::from(path)
            };
            (with(&self.file), with(&self.copy))
        })
    }

    fn keep(&self) {
        for (file, copy) in self.parts() {
            let kept = match file.exists() {
                true => fs::copy(&file, &copy).map(drop),
                false => remove(&copy),
            };
            if let Err(error) = kept {
                tracing::warn!(%error, file = %file.display(), "couldn't copy the database");
                return self.forget();
            }
        }
    }

    fn restore(&self) -> io::Result<()> {
        if !self.copy.exists() {
            return Ok(());
        }
        for (file, copy) in self.parts() {
            match copy.exists() {
                true => fs::rename(&copy, &file)?,
                false => remove(&file)?,
            }
        }
        Ok(())
    }

    fn forget(&self) {
        for (_, copy) in self.parts() {
            if let Err(error) = remove(&copy) {
                tracing::warn!(%error, "couldn't remove the database's copy");
            }
        }
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_database_goes_back_whole() {
        let dir = std::env::temp_dir().join(format!("kune-restart-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("host.db");
        let wal = dir.join("host.db-wal");
        fs::write(&file, "old").unwrap();
        let database = Database::new(&file);
        database.keep();
        fs::write(&file, "migrated").unwrap();
        fs::write(&wal, "new").unwrap();
        database.restore().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "old");
        assert!(!wal.exists());
        // Nothing to go back to: what's there stays.
        database.restore().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "old");
        fs::remove_dir_all(&dir).unwrap();
    }
}
