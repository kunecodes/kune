# project_icon

A project's icon, or the first letter of its name. The host finds the file (`find` in `crates/host/src/project_icon.rs`); this crate loads, scales and draws it.

## Map

- `src/lib.rs`: `ProjectIcons`, the global cache that follows every host; `ProjectIcon`, the element to use; `image`, `mark` and `prepare` for views that draw it themselves.
- `src/raster.rs`: `Raster`, which scales bitmaps and SVGs to the exact size.

Icons load through `Client::project_icon` each time a host connects and when a project is added or updated. One that fails to load keeps the old icon. So a new favicon shows after a reconnect or restart.

To look for icons in more places, change the host's `find`.

## Gotchas

- Icons are rasterized at the window's device pixels; GPUI would let the GPU shrink them, which aliases.
- A view using `image` / `mark` instead of `ProjectIcon` must call `prepare` first in its `render`, and observe `ProjectIcons`. The sidebar does.
- `image` gives nothing when `show_project_icons` is off.
- The letter is a painted glyph (`centered`): layout rounds text boxes to whole pixels, which shows at this size.

No tests here.
