# project_icon

The icon found in each project's folder (a favicon, logo or app icon), for the [sidebar](sidebar.md) and the [project picker](project_picker.md).

## API

- `ProjectIcon::new(ProjectRef)` (a `RenderOnce`): the project's icon, or a muted folder: 14px (`SIZE`), 3px corners.
- `ProjectIcons::global(cx) -> Entity<ProjectIcons>`: every host's icons, made on first use (after `client::init`). It notifies as icons come in, so a view that shows them observes it.
- `prepare(window, cx)`: rasterizes the icons for the window's scale. `ProjectIcon` does it itself; a view that uses the two below calls it first in its `render`.
- `image(project, cx) -> Option<ImageSource>`: the icon alone. `None` without one, and for every project while `settings.show_project_icons` is off.
- `mark(Option<ImageSource>) -> AnyElement`: what `ProjectIcon` draws, for an image gotten earlier (a hover card's). The folder also shows when the image won't decode.

## Behavior

- Icons load with `Client::project_icon` for every project when a host's snapshot arrives (each connect, so a newly added favicon shows up after a restart), and when a project is added or updated. A failed load keeps the old icon. A removed project's or host's go.
- `raster.rs` draws them at exactly the window's device pixels, SVGs with GPUI's renderer and bitmaps with a premultiplied Lanczos resize: GPUI otherwise draws an image at its own size and lets the GPU shrink it, which aliases.

## Dependencies

- `gpui`, `image`, `tracing`
- [`client`](client.md), [`protocol`](protocol.md), [`settings`](settings.md), [`ui`](ui.md)
