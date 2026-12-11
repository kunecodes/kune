# platform

Per-platform window chrome. The native title bar is hidden on every platform; the app draws its own row and its content extends to the top of the window.

## Modules

- `window_options` — `WindowOptions` for a window drawing its own title bar.
- `title_bar` — `TitleBar` element: drag area, double-click, traffic-light inset.
- `window_controls` — minimize/maximize/close for Windows and Linux (crate-private, used by `TitleBar`).
- `resize_handles` — Linux resize edges.

## API

- `platform::window_options() -> WindowOptions` — chrome options for a window using `TitleBar`. Spread it: `WindowOptions { window_bounds, ..platform::window_options() }`.
- `TitleBar::new().child(...)` — the top row (`platform::TITLE_BAR_HEIGHT`, 40px). Drags the window; children fill the space between the traffic lights / window controls.
- `platform::resize_handles(window) -> Option<impl IntoElement>` — Linux resize edges. Render last, as a child of a `relative()` root.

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
- [`theme`](theme.md)
- [`ui`](ui.md)
