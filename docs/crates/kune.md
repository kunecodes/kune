# kune

The app binary: startup, single instance, the in-process host, the main window. Everything visible is in [`app_shell`](app_shell.md).

## Map

- `src/main.rs`: `main`, the whole startup sequence and the window options.
- `src/local_host.rs`: the only place that knows both [`host`](host.md) and [`client`](client.md). `init` starts the `Host` and calls `client::init` over `InProcessTransport`; `remote_callers` lets paired devices into it; `harnesses` registers the agents; `worktrees`, `auto_compact`, `compact_idle` and `shell` turn settings into host config; `start_second_host`, `shutdown`.
- `src/single_instance.rs`: `acquire`, `Primary::serve`, `Message`, `handle`.
- `src/app_identity.rs`: the name, ID and icon system notifications come from.
- `build.rs`: renders the app icons from `assets/logo/` (`logo.dev.svg` in debug builds).

## Startup order

In `main`, before GPUI:

1. `paths::ensure_dirs`: everything below writes there.
2. `logging::init`. Its guard has to live as long as `main`, or file logs are lost.
3. `single_instance::acquire`, before anything opens the identity or the database. `None` means another process took the message, so exit.
4. `Identity::load_or_create`. It panics on a corrupt or incomplete identity rather than replacing it with a new one.

Then inside `run`:

1. `app_identity::set`, before any window opens, then `Primary::serve`, which keeps the lock in a global.
2. `settings::init`, first of the `init`s: the host config, `theme` and `keymap` read settings.
3. `local_host::init`, which sets the `Hosts` global that views and `devices` use. If it fails, the app quits.
4. `theme`, `ui`, `link_preview`, then `command_palette` and `sidebar`, which bind keys. The palette's bindings must come after `ui::init`'s: at the same depth the later one wins.
5. `keymap::init`, then `account::init`, then `devices::init`, which needs `Account`, `Hosts` and `remote_callers`. If `devices::init` fails, the app runs without remote access, so use `Devices::try_global`.
6. `app_shell::init` and `thread_view::init`, which register their commands with [`keymap`](keymap.md). `thread_view::init_drafts` must run before the window opens: `Drafts::global` otherwise makes a store that's never saved.
7. `open_window`, with `AppShell::new` as the root view.

## Environment variables

- `KUNE_HOME`: the data folder (default `~/.kune`, `~/.kune.dev` in debug builds). It has its own lock, so a second copy can run beside the first.
- `KUNE_LOG`: the log filter, in `tracing`'s `EnvFilter` syntax.
- `KUNE_SERVER_URL`: the account server and relay (default `http://localhost:8787` in debug builds, else `https://api.kune.codes`).
- `KUNE_DEBUG_SECOND_HOST`: any value, debug builds only. Adds a second in-process host standing in for another device, kept in `debug-second-host/` under the home. It doesn't follow later settings changes.

## Scripts

- `bun scripts/dev.ts`: rebuilds and relaunches on changes in `crates/` and `assets/`, except `assets/themes/`, which debug builds reload live. It runs a copy of the binary so Windows can rebuild while the app is open. A failed build keeps the old app running.
- `bun scripts/bundle.ts [--dev]`: the macOS app bundle. `dev.ts` uses its `cargoBuild` and, on macOS, its `writeBundle`.
- `cargo run -p kune` works without the scripts, but not while `dev.ts` has the app open: the new process only activates that one and exits.

## Changing things

- A new crate with an `init`: call it in `main`, placed by the order above.
- A setting the host must follow: add it to the config in `local_host::init`, and to one of the `observe_global` closures there that pass changes on to the `Host`.
- A new harness: `harnesses`, plus what [`host`](host.md) says.
- Something a later launch should tell the running app: a `Message` variant and its arm in `handle`.

## Gotchas

- GPUI waits only 200 ms for quit futures, so the quit handler blocks on `Host::shutdown` instead, up to `SHUTDOWN_TIMEOUT` per host. Past that nothing is lost: open sessions are ended at the next start.
- The lock decides who is primary, not the socket: a leftover socket file is stale and gets overwritten. If listening fails the app still runs, but later launches can't reach it.
- The IDs in `app_identity.rs` and `scripts/bundle.ts` must match.
- macOS: `gpui_platform` needs `font-kit`, or no text renders. `runtime_shaders` avoids needing Xcode's Metal Toolchain. `bundle.ts` signs ad hoc; distribution still needs a Developer ID and notarization.
- Windows: without the app identity (AppUserModelID), notifications have no name or icon. GPUI loads the window icon from resource 1, which `build.rs` embeds.
- Linux: no app icon yet (needs a `.desktop` file).

## Tests

None here; the crates it wires together have their own.
