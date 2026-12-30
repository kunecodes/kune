# kune

The app binary: startup, single instance, the in-process host, the main window. Everything visible is in [`app_shell`](app_shell.md).

## Map

- `src/main.rs`: `main`, the whole startup sequence and the window options.
- `src/local_host.rs`: the only place that knows both [`host`](host.md) and [`client`](client.md). `init` starts the `Host` and calls `client::init` over `InProcessTransport`; `remote_callers` lets paired devices into it; `harnesses` registers the agents; `worktrees`, `harnesses_off`, `auto_compact`, `compact_idle`, `shell` and `computer_use` turn settings into host config; `start_second_host`, `shutdown`.
- `src/startup_error.rs`: `show`, the window that says why Kune couldn't start and opens the logs.
- `src/single_instance.rs`: `acquire`, `Primary::serve`, `Message`, `handle`.
- `src/restart.rs`: restarting into an update: `init` and `hand_over` in the old process, `take_over` in the new one, `Database` (the copy to go back to), `clean_up`.
- `src/native.rs`: what that needs from Windows about two processes' windows.
- `src/installed.rs`: for the Windows installer: `announce`, the mutex that tells it Kune is running, and `record_version`, which keeps the version in Windows' list of apps right after updates. Release builds only.
- `src/app_identity.rs`: the name, ID and icon system notifications come from.
- `build.rs`: renders the app icons from `assets/logo/` (`logo.dev.svg` in debug builds).

## Startup order

In `main`, before GPUI:

1. `paths::ensure_dirs`: everything below writes there. If it fails, that's kept until there's a log and a window to say it in.
2. `logging::init`. Its guard has to live as long as `main`, or file logs are lost.
3. `Predecessor::connect`, which finds the old version when an update started this process. If there's none, `single_instance::acquire`, before anything opens the identity or the database. `None` means another process took the message, so exit.
4. `Identity::load_or_create`. It fails on a corrupt or incomplete identity rather than replacing it with a new one. Skipped if a step before it failed.

An error in any of these is carried into `run`, since only GPUI can show it.

Then inside `run`:

1. `app_identity::set`, before any window opens, then `Primary::serve`, which keeps the lock in a global.
2. `settings::init`, first of the `init`s: the host config, `theme` and `keymap` read settings.
3. `theme`, then `start_host`, for `local_host::init`, which sets the `Hosts` global that views and `devices` use, and takes the agents' cursors' colors from the theme. Skipped if there's an error from before.
4. `ui`. Then, if anything so far failed, `startup_error::show` instead of the rest; in a process started by an update, just quitting, so that `hand_over` goes back to the old version.
5. `link_preview`, then `command_palette` and `sidebar`, which bind keys. The palette's bindings must come after `ui::init`'s: at the same depth the later one wins.
6. `keymap::init`, then `account::init`, then `devices::init`, which needs `Account`, `Hosts` and `remote_callers`. If `devices::init` fails, the app runs without remote access, so use `Devices::try_global`.
7. `updater::init`, before the window: the shell observes it. `voice::init` too: a `ThreadView` made before it has no mic button. `app_shell::init` and `thread_view::init`, which register their commands with [`keymap`](keymap.md). `thread_view::init_drafts` and `file_view::init_unsaved` must run before the window opens: `Drafts::global` and `Unsaved::global` otherwise make a store that's never saved.
8. `open_window`, with `AppShell::new` as the root view, or `restart::take_over`, which opens it when the old version says where.

## Restarting into an update

What the two processes tell each other is in [`updater`](updater.md#how-it-works). At `UpdaterEvent::Restart` the new version is in place on disk, and `hand_over` in the old process:

1. Folds the window, and once its contents have faded, saves settings, drafts and unsaved edits and closes the relay link.
2. `Host::stop_threads_for_update`, which marks the working threads, then `Host::shutdown`: two hosts can't share a database. Copies the database.
3. `pass`: starts the new process, waits for `Ready`, lets the mark finish its lap, tells it where the window is, waits for `Shown`, and quits.

`take_over` in the new process opens its window right over the old one, showing the same frame, says `Shown`, waits for the old process to end, unfolds, takes the lock (`single_instance::take_over`) and deletes what the update left.

If the new version exits, hangs or shows nothing in time, `hand_over` kills it, puts the files and the database back, and does the same `pass` with the version it is itself, whose shell then says what happened. The old process can't just go on: its host is gone.

## Environment variables

- `KUNE_HOME`: the data folder (default `~/.kune`, `~/.kune.dev` in debug builds). It has its own lock, so a second copy can run beside the first.
- `KUNE_LOG`: the log filter, in `tracing`'s `EnvFilter` syntax.
- `KUNE_SERVER_URL`: the account server and relay (default `http://localhost:8787` in debug builds, else `https://api.kune.codes`).
- `KUNE_DEBUG_SECOND_HOST`: any value, debug builds only. Adds a second in-process host standing in for another device, kept in `debug-second-host/` under the home. It doesn't follow later settings changes.

## Scripts

- `bun scripts/dev.ts`: rebuilds and relaunches on changes in `crates/` and `assets/`, except `assets/themes/`, which debug builds reload live. It runs a copy of the binary so Windows can rebuild while the app is open. A failed build keeps the old app running.
- `bun scripts/bundle.ts [--dev]`: the macOS app bundle. `dev.ts` uses its `cargoBuild` and, on macOS, its `writeBundle`.
- `bun scripts/release.ts`: a release's files, the installers included; see [`updater`](updater.md#making-a-release).
- `cargo run -p kune` works without the scripts, but not while `dev.ts` has the app open: the new process only activates that one and exits.

## Changing things

- A new crate with an `init`: call it in `main`, placed by the order above.
- A setting the host must follow: add it to the config in `local_host::init`, and to one of the `observe_global` closures there that pass changes on to the `Host`.
- A new harness: `harnesses`, plus what [`host`](host.md) says.
- Something a later launch should tell the running app: a `Message` variant and its arm in `handle`.

## Gotchas

- The startup error's window has only what runs before it: no `Hosts`, `Account`, `Updater` or keymap. It keeps the lock, so launching Kune again brings it forward.
- GPUI waits only 200 ms for quit futures, so the quit handler blocks on `Host::shutdown` instead, up to `SHUTDOWN_TIMEOUT` per host. Past that nothing is lost: open sessions are ended at the next start.
- After an update there's a moment when the old process has let go of the lock and the new one hasn't taken it.
- Closing the window during a restart quits both processes. The new version is in place for the next start.
- On Windows a window without a frame yet is transparent, so the old one shows through until the new one has drawn. The system's animation for opening windows would show the seam, so `native` turns it off.
- The lock decides who is primary, not the socket: a leftover socket file is stale and gets overwritten. If listening fails the app still runs, but later launches can't reach it.
- The IDs in `app_identity.rs` and `scripts/bundle.ts` must match.
- macOS: `gpui_platform` needs `font-kit`, or no text renders. `runtime_shaders` avoids needing Xcode's Metal Toolchain. `bundle.ts` signs ad hoc; for a release, see [`updater`](updater.md#making-a-release).
- Windows: without the app identity (AppUserModelID), notifications have no name or icon. GPUI loads the window icon from resource 1, which `build.rs` embeds.
- Linux: no app icon yet (needs a `.desktop` file).

## Tests

`cargo test -p kune`: only the database's copy, in `restart.rs`. The crates it wires together have their own.
