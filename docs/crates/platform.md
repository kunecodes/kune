# platform

Window chrome per platform, since the native title bar is hidden everywhere, and the main window's saved position.

## Map

- `src/title_bar.rs`: `TitleBar`, the drag area with room for the traffic lights or our buttons, and `TITLE_BAR_HEIGHT`. Filled by `crates/app_shell/src/top_bar.rs`.
- `src/window_controls.rs`: minimize, maximize and close on Windows and Linux.
- `src/resize_handles.rs`: `resize_handles`, the window's edges on Linux. The last child in `AppShell::render`.
- `src/window_options.rs`: `window_options`, what `crates/kune/src/main.rs` opens the window with.
- `src/window_state.rs`: `restore_window_bounds` before opening, `persist_window_state` after. Saved as `window` in `device.json`; after an update the bounds come from the old process's `window_state`.

## Gotchas

- Interactive children of `TitleBar` must call `.occlude()`: on Windows the drag area is a native caption and swallows their clicks. For menus see [`ui`](ui.md).
- Windows handles dragging, double click, the system menu and the window buttons itself (that's what makes snap layouts work), so an `on_click` on the buttons never runs there. On Linux we do it.
- Linux: render `resize_handles` last, in a `relative()` root. Our buttons show only when the compositor grants client-side decorations. `window_options` asks for them, else KDE puts its own title bar above ours.
- macOS: `window_options` tells AppKit that we own dragging, else it drags the window from anywhere in the top strip, tabs included.
- Saved bounds are used only if the same display with the same bounds is connected; otherwise the window is centred at its saved size, limited to the display.
- macOS never reports `maximized`, so there the window comes back at its size only.
- There's one saved state, for the one main window. A second window would need its own.

No tests; check changes on each platform.
