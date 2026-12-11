# platform

Per-platform window chrome and window state. The native title bar is hidden on every platform; the app draws its own row and its content extends to the top of the window.

## Modules

- `window_options` — `WindowOptions` for a window drawing its own title bar.
- `title_bar` — `TitleBar` element: drag area, double-click, traffic-light inset.
- `window_controls` — minimize/maximize/close for Windows and Linux (crate-private, used by `TitleBar`).
- `resize_handles` — Linux resize edges.
- `window_state` — saves and restores the main window's position, size and mode.

## API

- `platform::window_options() -> WindowOptions` — chrome options for a window using `TitleBar`. Spread it: `WindowOptions { window_bounds, ..platform::window_options() }`.
- `TitleBar::new().child(...)` — the top row (`platform::TITLE_BAR_HEIGHT`, 40px). Drags the window; children fill the space between the traffic lights / window controls.
- `platform::resize_handles(window) -> Option<impl IntoElement>` — Linux resize edges. Render last, as a child of a `relative()` root.
- `platform::init(cx)` — call once at startup, before opening windows.
- `platform::restore_window_bounds(default_size, cx) -> (WindowBounds, Option<DisplayId>)` — where to open the main window. Pass both into `WindowOptions`.
- `platform::persist_window_state(window, cx: &mut Context<V>)` — call from the root view's constructor; saves the window state to `paths::window_state_file()` whenever it moves or resizes.

```rust
div()
    .relative()
    .size_full()
    .flex()
    .flex_col()
    .child(TitleBar::new())
    .child(content)
    .children(platform::resize_handles(window))
```

```rust
let (window_bounds, display_id) = platform::restore_window_bounds(size(px(1200.), px(800.)), cx);
cx.open_window(
    WindowOptions { window_bounds: Some(window_bounds), display_id, ..platform::window_options() },
    |window, cx| cx.new(|cx| {
        platform::persist_window_state(window, cx);
        Root::new()
    }),
)
```

## Window state

- Saved: mode (`windowed`, `maximized`, `fullscreen`), restore bounds, and the display's UUID and bounds. Written as JSON, 500ms after the last move/resize and on app quit, via a temp file + rename.
- Restore: if the saved display is connected and its bounds are unchanged, the saved bounds are used as-is (they're in the platform's own coordinates, so only valid for the same arrangement). Otherwise the saved size, clamped to the display's visible area, is centered on that display or the primary one. The mode is kept either way.
- No file or an unreadable one: `default_size`, centered on the primary display. Read/write errors are logged, never fatal.
- macOS never reports `maximized`; a zoomed window is saved as `windowed` with its full frame.
- One state for the main window. Multiple windows will need a key per window.

## Per platform

| Platform | Title bar | Controls | Drag / double-click | Resize |
| -------- | --------- | -------- | ------------------- | ------ |
| macOS    | Transparent, native traffic lights centred in the bar; row is inset 84px (not in fullscreen) | Native | `start_window_move` / `titlebar_double_click` (`app_owns_titlebar_drag`) | Native |
| Windows  | Hidden (`appears_transparent`) | Ours, mapped to native caption buttons via `WindowControlArea` (snap layouts work) | Native (`HTCAPTION`) | Native |
| Linux    | Client-side decorations | Ours, with click handlers; only when the compositor grants CSD | `start_window_move` / `zoom_window`; right-click opens the window menu | `resize_handles` |

## Notes

- Interactive children of `TitleBar` must call `.occlude()`. On Windows the drag area is a native caption, and an element that doesn't occlude it loses its clicks to window dragging.
- On Windows the control clicks never reach GPUI; Windows handles them. Don't add `on_click` behavior there that must run.
- Control buttons are 28px rounded squares; close hovers `danger` at 50% opacity.
- Icons: `IconName::Window{Minimize,Maximize,Restore,Close}` via [`ui`](ui.md).

## Dependencies

- `gpui`
- [`paths`](paths.md)
- `serde`, `serde_json`, `tracing`
- [`theme`](theme.md)
- [`ui`](ui.md)
