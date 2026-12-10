# title_bar

Custom window title bar. The native title bar is hidden on every platform; the app draws its own row and its content extends to the top of the window.

## API

- `title_bar::window_options() -> WindowOptions` — chrome options for a window using `TitleBar`. Spread it: `WindowOptions { window_bounds, ..title_bar::window_options() }`.
- `TitleBar::new().child(...)` — the top row (`title_bar::HEIGHT`, 40px). Drags the window; children fill the space between the traffic lights / window controls.
- `title_bar::resize_handles(window) -> Option<impl IntoElement>` — Linux resize edges. Render last, as a child of a `relative()` root.

```rust
div()
    .relative()
    .size_full()
    .flex()
    .flex_col()
    .child(TitleBar::new())
    .child(content)
    .children(title_bar::resize_handles(window))
```

## Per platform

| Platform | Title bar | Controls | Drag / double-click | Resize |
| -------- | --------- | -------- | ------------------- | ------ |
| macOS    | Transparent, native traffic lights centred in the bar; row is inset 80px (not in fullscreen) | Native | `start_window_move` / `titlebar_double_click` (`app_owns_titlebar_drag`) | Native |
| Windows  | Hidden (`appears_transparent`) | Ours, mapped to native caption buttons via `WindowControlArea` (snap layouts work) | Native (`HTCAPTION`) | Native |
| Linux    | Client-side decorations | Ours, with click handlers; only when the compositor grants CSD | `start_window_move` / `zoom_window`; right-click opens the window menu | `resize_handles` |

## Notes

- Interactive children of `TitleBar` must call `.occlude()`. On Windows the drag area is a native caption, and an element that doesn't occlude it loses its clicks to window dragging.
- On Windows the control clicks never reach GPUI; Windows handles them. Don't add `on_click` behavior there that must run.
- Control buttons are 28px rounded squares; close hovers `danger` at 50% opacity.
- Icons: `assets/icons/window-{minimize,maximize,restore,close}.svg` (Solar), loaded via [`assets`](assets.md).

## Dependencies

- `gpui`
- [`theme`](theme.md)
