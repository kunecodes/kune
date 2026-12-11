# kune

The desktop app binary. Entry point: `crates/kune/src/main.rs`.

## Responsibilities

- Calls `paths::ensure_dirs()` first, before anything else, and panics if the data directories can't be created.
- Then calls `logging::init("kune")` and holds the returned guard for the life of `main`.
- Then calls `identity::Identity::load_or_create()` and logs the device ID. It panics if the identity is corrupt or incomplete, rather than generating a new one.
- Boots the GPUI application via `gpui_platform::application()` with `assets::Assets` as the asset source.
- Calls each crate's `init(cx)` before opening windows, `settings::init` first (`theme::init` reads it), then `theme::init`, `ui::init`, `keymap::init` and `app_shell::init` (registers its shortcuts).
- Opens the main window (min 800×500) with `platform::window_options()` at its last position from `platform::restore_window_bounds` (first launch: 1200×800, centered), and activates the app. The root view calls `platform::persist_window_state`.
- Quits when the last window closes (`QuitMode::LastWindowClosed`).

## Notes

- Release builds on Windows use `windows_subsystem = "windows"` to hide the console; debug builds keep it for logs and panics.
- On macOS, `gpui_platform` needs the `font-kit` feature or no text renders (it's off by default and only logs a warning).
- On macOS, `gpui_platform` is built with `runtime_shaders`, so Metal shaders compile at app startup instead of at build time. This lets the app build without Xcode's Metal Toolchain, at a small startup cost.
- The root view is [`AppShell`](app_shell.md).

## Dependencies

- `gpui`, `gpui_platform`
- `tracing`
- [`app_shell`](app_shell.md), [`assets`](assets.md), [`identity`](identity.md), [`keymap`](keymap.md), [`logging`](logging.md), [`paths`](paths.md), [`platform`](platform.md), [`settings`](settings.md), [`theme`](theme.md), [`ui`](ui.md)

## Run

```sh
cargo run -p kune
```

Dev loop: `bun scripts/dev.ts` rebuilds and relaunches on changes under `crates/` or `assets/`. It runs a copy (`target/debug/kune-dev`) so Windows can rebuild while the app is open; a failed build keeps the previous app running. Theme JSON edits skip the restart and reload live.
