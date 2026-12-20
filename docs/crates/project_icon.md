# project_icon

The icon found in each project's folder (the host looks for it), or the first letter of its name.

- Icons are rasterized at the window's device pixels; GPUI would let the GPU shrink them, which aliases.
- A view using `image` / `mark` instead of `ProjectIcon` must call `prepare` first in its `render`, and observe `ProjectIcons`.
- Icons load when a host connects, so a new favicon shows after a restart.
