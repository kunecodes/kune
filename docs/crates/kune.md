# kune

The desktop app binary. Entry point: `crates/kune/src/main.rs`.

## Responsibilities

- Calls `paths::ensure_dirs()` first, before anything else, and panics if the data directories can't be created.
- Then calls `logging::init("kune")` and holds the returned guard for the life of `main`.
- Boots the GPUI application via `gpui_platform::application()` with `assets::Assets` as the asset source.
- Calls each crate's `init(cx)` before opening windows (`theme::init`, `ui::init`).
- Opens the main window (1200×800, centered, min 800×500) with `title_bar::window_options()` and activates the app.
- Quits when the last window closes (`QuitMode::LastWindowClosed`).

## Notes

- Release builds on Windows use `windows_subsystem = "windows"` to hide the console; debug builds keep it for logs and panics.
- On macOS, `gpui_platform` needs the `font-kit` feature or no text renders (it's off by default and only logs a warning).
- On macOS, `gpui_platform` is built with `runtime_shaders`, so Metal shaders compile at app startup instead of at build time. This lets the app build without Xcode's Metal Toolchain, at a small startup cost.
- The root view is a placeholder (`HelloWorld`): a `TitleBar` on top, content below, and `title_bar::resize_handles` overlaid for Linux.

## Dependencies

- `gpui`, `gpui_platform`
- [`assets`](assets.md), [`logging`](logging.md), [`paths`](paths.md), [`theme`](theme.md), [`title_bar`](title_bar.md), [`ui`](ui.md)

## Run

```sh
cargo run -p kune
```

Dev loop: `bun scripts/dev.ts` rebuilds and relaunches on changes under `crates/` or `assets/`. It runs a copy (`target/debug/kune-dev`) so Windows can rebuild while the app is open; a failed build keeps the previous app running. Theme JSON edits skip the restart and reload live.
