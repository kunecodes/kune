# kune

The desktop app binary. Entry point: `crates/kune/src/main.rs`.

## Responsibilities

- Boots the GPUI application via `gpui_platform::application()` with `assets::Assets` as the asset source.
- Calls each crate's `init(cx)` before opening windows (`theme::init`, `ui::init`).
- Opens the main window (1200×800, centered, min 800×500) with `title_bar::window_options()` and activates the app.
- Quits when the last window closes (`QuitMode::LastWindowClosed`).

## Notes

- Release builds on Windows use `windows_subsystem = "windows"` to hide the console; debug builds keep it for logs and panics.
- The root view is a placeholder (`HelloWorld`): a `TitleBar` on top, content below, and `title_bar::resize_handles` overlaid for Linux.

## Dependencies

- `gpui`, `gpui_platform`
- [`assets`](assets.md), [`theme`](theme.md), [`title_bar`](title_bar.md), [`ui`](ui.md)

## Run

```sh
cargo run -p kune
```

Dev loop: `bun scripts/dev.ts` rebuilds and relaunches on changes under `crates/` or `assets/`. It runs a copy (`target/debug/kune-dev`) so Windows can rebuild while the app is open; a failed build keeps the previous app running. Theme JSON edits skip the restart and reload live.
