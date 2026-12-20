# kune

The app binary: startup, single instance, the in-process host and the main window.

## Startup order

`paths::ensure_dirs`, `logging::init`, single instance, identity (panics rather than making a new one), then GPUI: app identity, `settings::init` first (`theme` reads it), `local_host::init`, the other crates' `init`s. `account` and `devices` need the client.

## Local host

- `local_host.rs` is the only place that knows both [`host`](host.md) and [`client`](client.md).
- GPUI waits only 200 ms for quit futures, so the quit handler blocks on `Host::shutdown` for up to 3 s. Past that nothing is lost: open sessions are ended at the next start.
- `KUNE_DEBUG_SECOND_HOST` (debug builds) adds a second host standing in for another device.

## Single instance

One process per Kune home; debug and release have different homes. The lock holder listens on a socket; later launches send it `activate` and exit. New messages are `Message` variants.

## Per platform

- macOS: `gpui_platform` needs `font-kit`, or no text renders. `runtime_shaders` avoids needing Xcode's Metal Toolchain. `scripts/bundle.ts` signs ad hoc; distribution still needs a Developer ID and notarization.
- Windows: the app identity (AppUserModelID) must be set before any window opens, or notifications have no name or icon.
- Linux: no app icon yet (needs a `.desktop` file).
- `build.rs` renders the icons from `assets/logo/`, the `.dev` one in debug builds.
