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

- `AppShell::new(window, cx)` — the root view. Focuses itself so its actions dispatch. Sets up the global [`Workspace`](workspace.md) (`Workspace::init`), then the [`Sidebar`](sidebar.md) (with its nav: New thread, Search for the command palette, Add project) and the `Workbench`, and re-renders when the workspace changes, for the tabs and back / forward.
  - `.workbench() -> &Entity<Workbench>`
- `Category` — what the rail switches between; decides what the workbench's left sidebar and center show. Only `Threads` (the [`Sidebar`](sidebar.md) and the [`Workspace`](workspace.md)'s tabs) so far.
  - `Category::ALL` (rail order), `.label()`, `.icon()`, `.action()` (the action that shows it), `.id()` / `Category::from_id` (the saved id; don't rename).
  - Adding one: a variant and its arms in `category.rs`, an entry in `ALL`, a `Show…` action registered in `init` and handled in `AppShell`, and its arm in `Workbench::render`.
- `Workbench` — entity for the main area: left sidebar, center, right sidebar.
  - `Workbench::new(sidebar, cx)` restores the category, the sidebars' open state and widths from the device settings.
  - `.category()`, `.set_category(category, cx)`; saves.
  - `.left_sidebar_open()`, `.right_sidebar_open()`, `.toggle_left_sidebar(cx)`, `.toggle_right_sidebar(cx)`; toggles save.
  - `.right_sidebar_maximized()`, `.toggle_right_sidebar_maximized(cx)`: the right sidebar takes the center's place (opening it if closed). Not saved; hiding the right sidebar un-maximizes it.
  - `.left_sidebar_width()`, `.right_sidebar_width()`, `.set_left_sidebar_width(px, cx)`, `.set_right_sidebar_width(px, cx)`; setters clamp and save.
- `app_shell::init(cx)` — registers the actions as [`keymap`](keymap.md) commands, in the `AppShell` key context. Call after `keymap::init`.
- Actions: the top bar's toggles and the rail's settings button dispatch them, and their tooltips show the current shortcut. `AppShell` also renders the [`CommandPalette`](command_palette.md), before the `SettingsModal` so that running Settings from the palette hands focus back in the right order.

| Action | Label | Description | Group | Default |
| --- | --- | --- | --- | --- |
| `ToggleCommandPalette` | Command palette | Searches and runs commands (not listed in the palette) | General | `secondary-shift-p` |
| `ToggleSettings` | Settings | Opens or closes the settings | General | `secondary-,` |
| `ShowThreads` | Threads | Shows your projects and their threads | Workbench | — |
| `ToggleLeftSidebar` | Left sidebar | Shows or hides the left sidebar | Workbench | `secondary-b` |
| `ToggleRightSidebar` | Right sidebar | Shows or hides the right sidebar | Workbench | `secondary-alt-b` |
| `ToggleRightSidebarMaximized` | Maximize right sidebar | Lets the right sidebar fill the center, or puts it back | Workbench | `secondary-alt-shift-b` |
| `AddProject` | Add project… | Adds a folder as a project | Projects | `secondary-o` |
| `NewThread` | New thread | Starts a thread in the selected project | Threads | `secondary-n` |
| `CloseTab` | Close tab | Closes the active tab | Tabs | `secondary-w` |
| `NextTab` | Next tab | Switches to the tab on the right | Tabs | `ctrl-tab` |
| `PreviousTab` | Previous tab | Switches to the tab on the left | Tabs | `ctrl-shift-tab` |
| `ActivateTab1` … `ActivateTab8` | Tab 1 … Tab 8 | Switches to tab N (not listed in the palette) | Tabs | `secondary-1` … `secondary-8` |
| `ActivateLastTab` | Last tab | Switches to the last tab (not listed in the palette) | Tabs | `secondary-9` |
| `GoBack` | Go back | Goes back to what the tab showed before | Tabs | `secondary-[` |
| `GoForward` | Go forward | Goes forward again after going back | Tabs | `secondary-]` |

- `AddProject` calls `sidebar::add_project` (the system folder picker, then `Client::create_project`).
- `NewThread` calls `Workspace::new_thread` with `Sidebar::selected_project`; with no projects it does nothing.
- The tab actions call the matching methods on `Workspace::global`. They're handled here rather than in the workspace so they work wherever focus is (the sidebar, a tab). The mouse back / forward buttons go back / forward too.
- [`thread_view::CycleAccess`](thread_view.md#access) reaching the shell (focus outside the thread view) calls `ThreadView::cycle_access` on the active tab's view.

```rust
cx.open_window(options, |window, cx| cx.new(|cx| AppShell::new(window, cx)))
```

## Layout

- Top bar (`top_bar.rs`): `platform::TitleBar` with the left sidebar toggle and back / forward on the left (disabled while the workspace has nowhere to go; they dispatch `GoBack` / `GoForward`), the workspace's `TabBar` filling the middle with a "New thread" button right after the tabs (dispatches `NewThread`; the space around the tabs is still drag area), and on the right, while the right sidebar is open, a maximize button (`maximize` / `minimize` icon, dispatches `ToggleRightSidebarMaximized`), then the right sidebar toggle. Buttons are ghost, 28px, and `.occlude()` (Windows drag area). Tooltips open below. A sidebar toggle shows its `-filled` icon while that sidebar is open.
- Rail (`rail.rs`): `TITLE_BAR_HEIGHT` wide (40px), no border. The top stack has a ghost button per `Category` (in `ALL` order; the shown one `.selected`), dispatching its action; settings is pinned to the bottom and opens the [`SettingsModal`](settings_ui.md), which `AppShell` renders and closes on dismiss. Tooltips open to the right.
- Workbench (`workbench.rs`): a framed box (1px `border`, 10px radius, `bg`) inset 6px from the window's right and bottom edges; the top bar and rail sit outside it on `surface` with no dividers. Both sidebars are `ui::ResizablePanel`s on the same `bg` as the center, split from it by a border, resized by dragging that border; the center fills the rest. The left sidebar is open by default, the right one closed. The left sidebar holds the [`Sidebar`](sidebar.md); the center renders `Workspace::global` (the active tab, or a muted hint when there are no projects). While the right sidebar is maximized, its content fills the center instead and its resizable panel isn't shown; the left sidebar stays.

| Sidebar | Default | Min | Max |
| --- | --- | --- | --- |
| Left | 256px | 180px | 480px |
| Right | 420px | 320px | 960px |

- The category, open state and widths are saved as `workbench` in `device.json` (see [`settings`](settings.md)) on every toggle and while dragging; the settings crate debounces the write. Missing values fall back to the defaults; out-of-range widths get clamped on load.
- When the traffic lights aren't shown (Windows, Linux, macOS fullscreen), the top bar's left cluster is inset 6px so the sidebar toggle lines up with the rail's buttons.

## Not yet

- Categories besides Threads.
- The right sidebar is a muted placeholder label.
- Nothing stops the two sidebars from squeezing the center to nothing in a narrow window.

## Dependencies

- `gpui`
- `tracing`
- [`command_palette`](command_palette.md), [`keymap`](keymap.md), [`platform`](platform.md), [`settings`](settings.md), [`settings_ui`](settings_ui.md), [`sidebar`](sidebar.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md), [`workspace`](workspace.md)
