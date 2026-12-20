# platform

Window chrome per platform (the native title bar is hidden everywhere) and the main window's saved position.

- Interactive children of `TitleBar` must call `.occlude()`: on Windows the drag area is a native caption and swallows their clicks.
- Windows handles the window buttons itself (that's what makes snap layouts work), so an `on_click` on them never runs there.
- Linux: render `resize_handles` last, in a `relative()` root. Our buttons show only when the compositor grants client-side decorations.
- Saved bounds are used only if the same display with the same bounds is connected; otherwise the window is centred at its saved size.
- macOS never reports `maximized`.
