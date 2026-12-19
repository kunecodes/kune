# kune

The desktop app binary. Entry point: `crates/kune/src/main.rs`.

## Responsibilities

- Calls `paths::ensure_dirs()` first, before anything else, and panics if the data directories can't be created.
- Then calls `logging::init("kune")` and holds the returned guard for the life of `main`.
- Then runs the single-instance check (`src/single_instance.rs`), see below.
- Then calls `identity::Identity::load_or_create()` and logs the device ID. It panics if the identity is corrupt or incomplete, rather than generating a new one. Its ID, name and public key, with the app version, become the `account::DeviceInfo`.
- Boots the GPUI application via `gpui_platform::application()` with `assets::Assets` as the asset source.
- Inside GPUI, first calls `app_identity::set(cx)` (see below) and `Primary::serve(cx)`, then each crate's `init(cx)` before opening windows, `settings::init` first (`theme::init` reads it), then `local_host::init` (see below; if the host can't start, the error is logged and the app quits), then `theme::init`, `ui::init`, `command_palette::init`, `sidebar::init`, `keymap::init`, then `account::init`, `devices::init` (with `local_host::remote_callers`; a trust file it can't read is logged, and remote access stays off), `app_shell::init` and `thread_view::init` (they register their shortcuts).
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

## App identity

`src/app_identity.rs` sets who system notifications come from, before any window opens: `codes.kune.Kune` ("Kune"), or `codes.kune.Kune-Dev` ("Kune Dev") in debug builds, the same IDs as the macOS bundles. On Windows it's the process's AppUserModelID; GPUI registers its name under `HKCU\Software\Classes\AppUserModelId`, and we add the icon (`IconUri`): a PNG that `build.rs` renders, written to `paths::app_icon_file()`.

## Local host

`src/local_host.rs` is the glue between [`host`](host.md) and [`client`](client.md), the only place that knows both.

- `local_host::init(identity, cx)`: builds a `HostConfig` from the identity and `paths::host_db_file()`, with `ClaudeCode` and `Codex` (each using its entry in the device setting `harness_paths`; later changes to any harness's entry, from the settings' Providers page, go to `Host::set_harness_path` through an `observe_global::<DeviceSettings>`) and, in debug builds, the `FakeHarness` (harness `fake`), starts the `Host`, keeps it as `Arc<Host>` in the `LocalHost` global, and calls `client::init` with `HostInfo { id, name: identity's name, local: true }`, an `InProcessTransport` and `ClientInfo { device_id, name: "kune", version: CARGO_PKG_VERSION }`.
- `InProcessTransport(Arc<Host>)`: `connect()` calls `host.connect()` and moves its `tx`/`rx` into a `client::Connection`.
- `remote_callers(cx) -> devices::ConnectHost`: how [`devices`](devices.md) connects a device it let in: `host.connect_as(Caller::Remote { device_id })`, moved into a `remote::Connection`. Remote callers can't sign harnesses in (`host`'s caller policy).
- Second host (debug builds, with `KUNE_DEBUG_SECOND_HOST` set): another in-process `Host` with its own identity and database in `debug-second-host/` under the Kune home, the same harnesses, added to `client::Hosts` as "Second host" (`local: false`). It stands in for another device until the relay exists, so the multi-host UI (sidebar host headers, tabs on two hosts) can be worked on. It ignores later `harness_paths` changes, and a failure to start it is only logged.
- Quitting: GPUI only waits 200 ms for `on_app_quit` futures, and `Host::shutdown` can take seconds while sessions stop. So the quit handler blocks instead, running `shutdown` on a thread and waiting at most 3 s (per host, with the second host). Past that the app quits anyway; nothing is lost, since the next start ends any open sessions as `Stopped`.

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
- `anyhow`, `futures`, `interprocess`, `serde`, `serde_json`, `tracing`; `windows-registry` on Windows
- Build: `resvg`, `winresource`
- [`app_shell`](app_shell.md), [`assets`](assets.md), [`client`](client.md), [`command_palette`](command_palette.md), [`devices`](devices.md), [`host`](host.md), [`identity`](identity.md), [`keymap`](keymap.md), [`logging`](logging.md), [`paths`](paths.md), [`platform`](platform.md), [`protocol`](protocol.md), [`remote`](remote.md), [`settings`](settings.md), [`sidebar`](sidebar.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md)

## Run

```sh
cargo run -p kune
```

Dev loop: `bun scripts/dev.ts` rebuilds and relaunches on changes under `crates/` or `assets/`. It runs a copy (`target/debug/kune-dev`, or `Kune Dev.app` on macOS) so Windows can rebuild while the app is open; a failed build keeps the previous app running. Theme JSON edits skip the restart and reload live.
