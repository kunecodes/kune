# kune

The desktop app binary. Entry point: `crates/kune/src/main.rs`.

## Responsibilities

- Boots the GPUI application via `gpui_platform::application()`.
- Calls each crate's `init(cx)` before opening windows (currently `theme::init`).
- Opens the main window (500×500, centered) and activates the app.
- Quits when the last window closes (`QuitMode::LastWindowClosed`).

## Notes

- Release builds on Windows use `windows_subsystem = "windows"` to hide the console; debug builds keep it for logs and panics.
- The root view is a placeholder (`HelloWorld`) that reads colors via `cx.theme()`.

## Dependencies

- `gpui`, `gpui_platform`
- [`theme`](theme.md)

## Run

```sh
cargo run -p kune
```
