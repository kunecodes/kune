# app_shell

The window's layout: the top bar, the rail and the workbench. Named `app_shell` so it isn't confused with terminal shells.

```
┌──────────────────────────────────────────────────────────────┐
│ ●●● [◧] [←] [→]  tabs…                                  [◨] │  top bar (TitleBar, 40px)
│    ╭──────────────┬───────────────────────┬───────────────╮ │
│    │ left sidebar │ center (conversation) │ right sidebar │ │
│    │              │                       │               │ │
│ ⚙  ╰──────────────┴───────────────────────┴───────────────╯ │
└──────────────────────────────────────────────────────────────┘
 rail └──────────────────── workbench ───────────────────────┘
```

## API

- `AppShell::new(window, cx)` — the root view. Focuses itself so its actions dispatch.
  - `.workbench() -> &Entity<Workbench>`
- `Workbench` — entity for the main area: left sidebar, center, right sidebar.
  - `Workbench::new(cx)` restores the sidebars' open state and widths from the device settings.
  - `.left_sidebar_open()`, `.right_sidebar_open()`, `.toggle_left_sidebar(cx)`, `.toggle_right_sidebar(cx)`; toggles save.
  - `.left_sidebar_width()`, `.right_sidebar_width()`, `.set_left_sidebar_width(px, cx)`, `.set_right_sidebar_width(px, cx)`; setters clamp and save.
- `app_shell::init(cx)` — registers the actions as [`keymap`](keymap.md) commands, in the `AppShell` key context. Call after `keymap::init`.
- Actions: the top bar's toggles and the rail's settings button dispatch them, and their tooltips show the current shortcut. `AppShell` also renders the [`CommandPalette`](command_palette.md), before the `SettingsModal` so that running Settings from the palette hands focus back in the right order.

| Action | Label | Description | Group | Default |
| --- | --- | --- | --- | --- |
| `ToggleCommandPalette` | Command palette | Searches and runs commands (not listed in the palette) | General | `secondary-shift-p` |
| `ToggleSettings` | Settings | Opens or closes the settings | General | `secondary-,` |
| `ToggleLeftSidebar` | Left sidebar | Shows or hides the left sidebar | Workbench | `secondary-b` |
| `ToggleRightSidebar` | Right sidebar | Shows or hides the right sidebar | Workbench | `secondary-alt-b` |
| `AddProject` | Add project… | Adds a folder as a project | Projects | none |

`AddProject` opens the system folder picker (`cx.prompt_for_paths`, one directory) and calls `Client::create_project` with it. A failure is only logged for now; the project shows up through the `HostStore` like any other.

```rust
cx.open_window(options, |window, cx| cx.new(|cx| AppShell::new(window, cx)))
```

## Layout

- Top bar (`top_bar.rs`): `platform::TitleBar` with the left sidebar toggle and back / forward on the left, a `tabs` slot filling the middle (drag area for now), and the right sidebar toggle on the right. Buttons are ghost, 28px, and `.occlude()` (Windows drag area). Tooltips open below. A sidebar toggle shows its `-filled` icon while that sidebar is open.
- Rail (`rail.rs`): `TITLE_BAR_HEIGHT` wide (40px), no border. Category buttons go in the top stack; settings is pinned to the bottom and opens the [`SettingsModal`](settings_ui.md), which `AppShell` renders and closes on dismiss. Tooltips open to the right.
- Workbench (`workbench.rs`): a framed box (1px `border`, 10px radius, `bg`) inset 6px from the window's right and bottom edges; the top bar and rail sit outside it on `surface` with no dividers. Both sidebars are `ui::ResizablePanel`s on the same `bg` as the center, split from it by a border, resized by dragging that border; the center fills the rest. Both sidebars are open by default. The left sidebar holds the temporary `ProjectList` (`project_list.rs`): a connection-status dot (green connected, amber connecting or reconnecting, red disconnected) with the host's name or the error, then each project from the `HostStore` with its active threads and a count of archived ones. The real sidebar replaces it.

| Sidebar | Default | Min | Max |
| --- | --- | --- | --- |
| Left | 256px | 180px | 480px |
| Right | 320px | 280px | 960px |

- Open state and widths are saved as `workbench` in `device.json` (see [`settings`](settings.md)) on every toggle and while dragging; the settings crate debounces the write. Missing values fall back to the defaults; out-of-range widths get clamped on load.
- When the traffic lights aren't shown (Windows, Linux, macOS fullscreen), the top bar's left cluster is inset 6px so the sidebar toggle lines up with the rail's buttons.

## Not yet

- Tabs, back / forward history (buttons are disabled), rail categories.
- The center and right sidebar are muted placeholder labels; the left sidebar's list is temporary.
- Nothing stops the two sidebars from squeezing the center to nothing in a narrow window.

## Dependencies

- `gpui`
- `tracing`
- [`client`](client.md), [`command_palette`](command_palette.md), [`keymap`](keymap.md), [`platform`](platform.md), [`settings`](settings.md), [`settings_ui`](settings_ui.md), [`theme`](theme.md), [`ui`](ui.md)
