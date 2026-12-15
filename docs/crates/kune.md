# kune

The desktop app binary. Entry point: `crates/kune/src/main.rs`.

## Responsibilities

- Calls `paths::ensure_dirs()` first, before anything else, and panics if the data directories can't be created.
- Then calls `logging::init("kune")` and holds the returned guard for the life of `main`.
- Then runs the single-instance check (`src/single_instance.rs`), see below.
- Then calls `identity::Identity::load_or_create()` and logs the device ID. It panics if the identity is corrupt or incomplete, rather than generating a new one.
- Boots the GPUI application via `gpui_platform::application()` with `assets::Assets` as the asset source.
- Inside GPUI, first calls `Primary::serve(cx)`, then each crate's `init(cx)` before opening windows, `settings::init` first (`theme::init` reads it), then `local_host::init` (see below; if the host can't start, the error is logged and the app quits), then `theme::init`, `ui::init`, `command_palette::init`, `sidebar::init`, `keymap::init`, then `app_shell::init` and `thread_view::init` (they register their shortcuts).
- Opens the main window (min 800×500) with `platform::window_options()` at its last position from `platform::restore_window_bounds` (first launch: 1200×800, centered), and activates the app. The root view calls `platform::persist_window_state`.
- Quits when the last window closes (`QuitMode::LastWindowClosed`).

## Single instance

Only one app process runs per Kune home directory. Debug and release builds use different homes, so `bun scripts/dev.ts` and an installed release copy don't block each other.

- `single_instance::acquire(Message)` opens `paths::lock_file()` and takes an exclusive `File::try_lock()`.
  - Got the lock: this is the primary. It listens on a local socket ([`interprocess`](https://docs.rs/interprocess)): a Unix socket at `paths::socket_path()`, or on Windows a named pipe whose name is derived from that path. A leftover socket file is stale, because we hold the lock, so it's overwritten. Returns `Some(Primary)`.
  - Lock is taken: connects to the socket, sends the message, and returns `None`; `main` then exits with status 0. Until a 5 s deadline it retries both the connection and the lock, in case the primary isn't listening yet or is shutting down. If the primary still doesn't respond, it logs the error and exits with status 1.
- A failure to listen is logged, not fatal: the app runs, but later launches can't reach it.
- `Primary::serve(cx)` keeps the lock in a GPUI global for the life of the app and handles incoming messages on the main thread. A background thread accepts connections and forwards messages over a channel.
- Protocol: one JSON object per line, `Message` tagged by `type`. Currently there is only `{"type":"activate"}`, which calls `cx.activate(true)` and activates the first window. New messages (such as opening a path) are new `Message` variants.

## Local host

`src/local_host.rs` is the glue between [`host`](host.md) and [`client`](client.md), the only place that knows both.

- `local_host::init(identity, cx)`: checks for a running `kune-host` (below); otherwise builds a `HostConfig` from the identity and `paths::host_db_file()`, with `ClaudeCode` (using the device setting `claude_path`, read once here) and, in debug builds, the `FakeHarness` (harness `fake`), starts the `Host`, keeps it as `Arc<Host>` in the `LocalHost` global, calls `client::init`, and adds the host to `Hosts` (`HostSpec { id: device ID, name: device name, local: true }`) with an `InProcessTransport` and `ClientInfo { device_id, name: "kune", version: CARGO_PKG_VERSION }`.
- With the device setting `relay_url` (read once here), the host also listens on the relay (`host.listen_on_relay`, the `RelayListener` kept in `LocalHost`), and every paired device's host is added as a remote host: a `RelayTransport` from this device's ID and private key to the device's ID and public key, named after the device until its `Welcome`. A task follows `paired_devices().subscribe()` (a tokio `watch`, awaited on GPUI's executor), adding newly paired devices and removing unpaired ones. Without `relay_url` there's only the local host.
- If [`kune-host`](kune_host.md) is running (a `client::LocalTransport` to `paths::host_socket_path()` connects), the app starts no host of its own: the local host is added with that transport instead, and the daemon does the relay listening. With `relay_url`, the paired devices come from the daemon (`Client::list_paired_devices`) each time the local client connects, so devices paired while the app was away show up then; the remote hosts are added as above. If nothing answers but `Host::start` finds the database locked (a `kune-host` still starting), the app uses the daemon too. A daemon that stops while the app runs leaves the local host disconnected until it's back; the app doesn't fall back to a host of its own.
- `InProcessTransport(Arc<Host>)`: `connect()` calls `host.connect()` and moves its `tx`/`rx` into a `client::Connection`.
- Quitting stops only a host the app started; a daemon keeps running.
- Quitting: GPUI only waits 200 ms for `on_app_quit` futures, and `Host::shutdown` can take seconds while sessions stop. So the quit handler blocks instead, running `shutdown` on a thread and waiting at most 3 s. Past that the app quits anyway; nothing is lost, since the next start ends any open sessions as `Stopped`.

## Notes

- Release builds on Windows use `windows_subsystem = "windows"` to hide the console; debug builds keep it for logs and panics.
- App icon: `build.rs` renders `assets/logo/logo.svg`, or `logo.dev.svg` when debug assertions are on (the same switch as `~/.kune.dev`), with `resvg`.
  - Windows: a multi-size `.ico`, embedded with `winresource` as icon resource 1. GPUI loads the window and taskbar icon from that resource.
  - macOS: `kune.icns` in the build script's `OUT_DIR`, inset to Apple's icon grid (824 of 1024 px). `scripts/bundle.ts` copies it into the app bundle.
  - Linux: none yet (needs a `.desktop` file).

## macOS bundle

`bun scripts/bundle.ts` builds `target/release/Kune.app` (`codes.kune.Kune`); `--dev` builds `target/debug/Kune Dev.app` (`codes.kune.Kune-Dev`) instead. It builds with `--message-format=json-render-diagnostics` to find the build script's `OUT_DIR`, writes `Info.plist`, copies the binary and `AppIcon.icns`, and signs ad hoc (`codesign --sign -`). Distribution still needs a Developer ID signature and notarization.

On macOS, `scripts/dev.ts` runs the app from `Kune Dev.app` too, so the dock shows its name and icon.
- On macOS, `gpui_platform` needs the `font-kit` feature or no text renders (it's off by default and only logs a warning).
- On macOS, `gpui_platform` is built with `runtime_shaders`, so Metal shaders compile at app startup instead of at build time. This lets the app build without Xcode's Metal Toolchain, at a small startup cost.
- The root view is [`AppShell`](app_shell.md).

## Dependencies

- `gpui`, `gpui_platform`
- `anyhow`, `futures`, `interprocess`, `serde`, `serde_json`, `tokio` (`sync`), `tracing`
- Build: `resvg`, `winresource`
- [`app_shell`](app_shell.md), [`assets`](assets.md), [`client`](client.md), [`command_palette`](command_palette.md), [`host`](host.md), [`identity`](identity.md), [`keymap`](keymap.md), [`logging`](logging.md), [`paths`](paths.md), [`platform`](platform.md), [`protocol`](protocol.md), [`settings`](settings.md), [`sidebar`](sidebar.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md)

## Run

```sh
cargo run -p kune
```

Dev loop: `bun scripts/dev.ts` rebuilds and relaunches on changes under `crates/` or `assets/`. It runs a copy (`target/debug/kune-dev`, or `Kune Dev.app` on macOS) so Windows can rebuild while the app is open; a failed build keeps the previous app running. Theme JSON edits skip the restart and reload live.
