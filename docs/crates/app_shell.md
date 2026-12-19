# app_shell

The window's layout: the top bar, the rail and the workbench. Named `app_shell` so it isn't confused with terminal shells.

```
┌──────────────────────────────────────────────────────────────┐
│ ●●● [◧] [←] [→]  tabs…                              [◨] [▱] │  top bar (TitleBar, 40px)
│    ╭──────────────┬───────────┬───────────────┬───────────╮ │
│    │ left sidebar │   center  │ right sidebar │ file tree │ │
│    │              │           │               │           │ │
│ ⚙  ╰──────────────┴───────────┴───────────────┴───────────╯ │
└──────────────────────────────────────────────────────────────┘
 rail └──────────────────── workbench ───────────────────────┘
```

## API

- `AppShell::new(window, cx)` — the root view. Focuses itself so its actions dispatch. Sets up the global [`Workspace`](workspace.md) (`Workspace::init`), then the [`Sidebar`](sidebar.md) (with its nav: New thread, Search for the command palette, Add project) and the `Workbench`, and re-renders when the workspace changes, for the tabs and back / forward.
  - `.workbench() -> &Entity<Workbench>`
- `Category` — what the rail switches between; decides what the workbench's left sidebar and center show. Only `Threads` (the [`Sidebar`](sidebar.md) and the [`Workspace`](workspace.md)'s tabs) so far.
  - `Category::ALL` (rail order), `.label()`, `.icon()`, `.action()` (the action that shows it), `.id()` / `Category::from_id` (the saved id; don't rename).
  - Adding one: a variant and its arms in `category.rs`, an entry in `ALL`, a `Show…` action handled in `AppShell`, and its arm in `Workbench::render`. `ShowThreads` isn't a keymap command (no shortcut, not in the palette or the Keyboard page) while Threads is the only category; register the actions as commands once there's more than one.
- `Workbench` — entity for the main area: left sidebar, center, right sidebar, and a separate file tree on the far right.
  - `Workbench::new(sidebar, window, cx)` restores the category, the sidebars' open state and widths from the device settings.
  - `.category()`, `.set_category(category, cx)`; saves.
  - `.left_sidebar_open()`, `.right_sidebar_open()`, `.toggle_left_sidebar(cx)`, `.toggle_right_sidebar(cx)`; toggles save.
  - `.right_sidebar_maximized()`, `.toggle_right_sidebar_maximized(cx)`: the right sidebar takes the center's place (opening it if closed). Not saved; hiding the right sidebar un-maximizes it.
  - `.left_sidebar_width()`, `.right_sidebar_width()`, `.set_left_sidebar_width(px, cx)`, `.set_right_sidebar_width(px, cx)`; setters clamp and save.
  - `.file_tree_open()`, `.toggle_file_tree(window, cx)` control the file tree independently.
  - `.right_sidebar() -> &Entity<RightSidebar>`
- `RightSidebar` — entity for the right sidebar's tabs (see [Right sidebar](#right-sidebar)). `RightSidebar::new(cx)` restores them from the device settings.
  - Reading: `.tabs() -> &[PanelTab]`, `.active_index()`, `.active_tab()`.
  - `.open(kind, cx)`: activates the tab of a one-tab-only kind if there is one, or else appends a new tab and activates it.
  - `.activate(id, cx)`, `.close(id, cx)`, `.close_active(cx)`, `.close_others(id, cx)`, `.close_to_right(id, cx)`, `.move_tab(id, to, cx)`; all save.
- `PanelTab`: `.id() -> PanelTabId` (stable for the tab's life), `.kind()`, `.title()` (the kind's label, then "Terminal 2", "Terminal 3", … for more of the same kind).
- `PanelKind` — what a right sidebar tab shows: `Changes`, `Files`, `Terminal`, `Browser`. `ALL` (menu order), `.label()`, `.icon()`, `.one_tab_only()` (`Changes`, `Files`), `.id()` / `PanelKind::from_id` (the saved id; don't rename).
- `app_shell::init(cx)` — registers the actions as [`keymap`](keymap.md) commands, in the `AppShell` key context. Call after `keymap::init`.
- Actions: the top bar's toggles and the rail's account menu dispatch them, and their tooltips show the current shortcut. `AppShell` also renders the [`CommandPalette`](command_palette.md), before the `SettingsModal` so that running Settings from the palette hands focus back in the right order.
- `settings_ui::ShowDeviceSettings` (the sidebar's host menu; not a registered command, so no shortcut or palette entry) calls `settings_ui::show_devices` and opens the settings, which show Devices.
- The device approval dialog (`approval.rs`), rendered after the settings so it's drawn over them: while [`Devices`](devices.md) has a pairing request, a small `Modal` for the oldest. "Gaming PC wants to control this device", then the platform, that it's on your account, and that it can run agents here that read and change files; the code in 28px semibold Geist Mono, "Make sure Gaming PC shows the same code" under it; Deny and Approve (accent; not focused first). No × and no closing on an overlay click; escape denies. It closes when answered or when the device stops waiting (2 minutes). `AppShell` observes `Devices` for it.

| Action | Label | Description | Group | Default |
| --- | --- | --- | --- | --- |
| `ToggleCommandPalette` | Command palette | Searches and runs commands (not listed in the palette) | General | `secondary-shift-p` |
| `ToggleSettings` | Settings | Opens or closes the settings | General | `secondary-,` |
| `ToggleLeftSidebar` | Left sidebar | Shows or hides the left sidebar | Workbench | `secondary-b` |
| `ToggleFileTree` | File tree | Shows or hides the project file tree | Workbench | `secondary-shift-e` |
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
- The tab actions call the matching methods on `Workspace::global` (except `CloseTab` with focus in the right sidebar, which handles it first). They're handled here rather than in the workspace so they work wherever focus is (the sidebar, a tab). The mouse back / forward buttons go back / forward too.
- [`thread_view::CycleAccess`](thread_view.md#access) reaching the shell (focus outside the thread view) calls `ThreadView::cycle_access` on the active tab's view.

```rust
cx.open_window(options, |window, cx| cx.new(|cx| AppShell::new(window, cx)))
```

## Layout

- The shell mounts [the toast layer](ui.md#toast) at the bottom right so messages stay visible across tab changes.
- Notifications: `AppShell` owns the [`Notifier`](notifications.md). On `NotifierEvent::Activated` it activates the window and, given a thread, closes the settings and the command palette, shows the thread (`Workspace::open_thread`) and focuses it.
- Connection toast (`connection.rs`, `ConnectionToast`): while the active tab is on another device that can't be reached, one persistent toast, updated in place as the client retries: a warning "Can't reach Gaming PC" ("The device is offline. Retrying (attempt 2)…") or "Lost the connection to Gaming PC" ("Reconnecting (attempt 1)…"), or an error "Disconnected from Gaming PC" with the reason. Nothing for the first "Connecting". It goes once the device connects or the active tab is on another host. Closing it keeps it closed for that device until it has connected again. This device's own host has a banner in the [thread view](thread_view.md#states) instead.

- Top bar (`top_bar.rs`): `platform::TitleBar` with the left sidebar toggle and back / forward on the left (disabled while the workspace has nowhere to go; they dispatch `GoBack` / `GoForward`), the workspace's `TabBar` filling the middle with a "New thread" button right after the tabs (dispatches `NewThread`; the space around the tabs is still drag area, and some is always kept free after them), and on the right, while the right sidebar is open, a maximize button (`maximize` / `minimize` icon, dispatches `ToggleRightSidebarMaximized`), then the right sidebar toggle and the file tree toggle with a branching folder icon that fills when open. Buttons are ghost, 28px, and `.occlude()` (Windows drag area). Tooltips open below. A sidebar toggle shows its `-filled` icon while that sidebar is open.
- Rail (`rail.rs`): `TITLE_BAR_HEIGHT` wide (40px), no border. The top stack has a ghost button per `Category` (in `ALL` order; the shown one `.selected`), dispatching its action; the account menu is pinned to the bottom. Tooltips open to the right.
- Account menu (`rail.rs`): a `DropdownMenu` opening to the right, aligned to its bottom, at least 200px wide. The trigger is the user's `Avatar` (20px, in a 28px hover box; tooltip: the email) while signed in, else a ghost `User` icon button. Contents follow [`account`](account.md)'s state (`AppShell` observes it):
  - Signed in: a profile card (32px avatar, name or email, email), Settings (with its shortcut), Sign out.
  - Signing in: a spinner with "Finish signing in in your browser", Cancel sign-in, Settings.
  - Signed out: Sign in, the last sign-in error in red if any, Settings.
  - Settings opens the [`SettingsModal`](settings_ui.md), which `AppShell` renders and closes on dismiss, and on an archived thread's Open (then it shows the thread in the active tab and focuses it); the account items dispatch `account`'s actions and keep the menu open, so it switches in place (Sign in → waiting → profile).
- Workbench (`workbench.rs`): a framed box (1px `border`, 10px radius, `bg`) inset 6px from the window's right and bottom edges; the top bar and rail sit outside it on `surface` with no dividers. All three side panels are `ui::ResizablePanel`s on the same `bg` as the center, split from it by a border, resized by dragging that border; the center fills the rest. The left sidebar is open by default, the right one closed. The left sidebar holds the [`Sidebar`](sidebar.md); the center renders `Workspace::global` (the active tab, or a muted hint when there are no projects). While the right sidebar is maximized, its content fills the center instead and its resizable panel isn't shown; the left sidebar stays.

| Sidebar | Default | Min | Max |
| --- | --- | --- | --- |
| Left | 256px | 180px | 480px |
| Right | 420px | 320px | 960px |
| File tree | 240px | 160px | 480px |

- Caching: `AppShell` mounts `Workbench` cached (`size_full`), and the workbench mounts the sidebar, the center `Workspace`, the right sidebar and the file tree cached the same way, so a notify in one doesn't re-render the others. A cached view re-renders only on its own or a descendant's notify, or on `refresh_windows` (theme and synced settings changes). Device settings aren't read in these views' render paths, so they need no observer. `ThreadView` is not cached: it reads the clock and ticks its arrival motion in render. `FileTree` notifies after syncing with the workspace.
- The category, open state and widths are saved as `workbench` in `device.json` (see [`settings`](settings.md)) on every toggle and while dragging; the settings crate debounces the write. Missing values fall back to the defaults; out-of-range widths get clamped on load.
- When the traffic lights aren't shown (Windows, Linux, macOS fullscreen), the top bar's left cluster is inset 6px so the sidebar toggle lines up with the rail's buttons.

## File tree

`file_tree.rs` shows the active tab's worktree or project root (`Workspace::active_files`), on whichever host the tab is: every read and change goes through that host's `Client` (the file commands on a `FileRoot`, with paths relative to it), for this device's projects too. The panel opens by default and stays to the right of the right sidebar even when that sidebar is maximized. The eye button beside Refresh toggles hidden files and folders in both the tree and its search results without collapsing expanded folders. Dot-prefixed names and entries with the Windows hidden attribute are hidden by default. The panel width, visibility and hidden-file preference are saved in device settings.

File and folder rows show a pointer cursor and a rounded highlight inset 5px from both sides on hover. Only folders respond to clicks. Each folder is listed by the host (`list_directory`: no `.git`, folders first); one it can't list (offline, or a link leading outside the project) shows "Cannot read folder". The list renders visible rows with [Symbols icons](assets.md). Refresh reloads from the root. Switching roots or hiding the panel discards the old listing.

The host watches the root (`Client::watch_files`, see [host](host.md#connections)) and reports changed paths; each open folder that changed (or holds a changed entry) is re-read and swapped in without a loading state. Open folders that disappear are closed. A `rescan` (the host's watcher lost track, or the client reconnected) re-reads every open folder. Search results don't follow changes; Refresh reruns them.

Both context menus include Show Hidden Files and Refresh, the former checked when the eye toggle is on; they have a fixed width so the check doesn't resize them. Hidden files and folders use muted names in the tree and search results.

Context menus (right click):

- Empty space in the list: the root's menu: New File, New Folder, Copy Path (absolute), Refresh (same as the header button).
- A file or folder row, or a search result (a file), keeps the hover background while its menu is open: New File, New Folder (inside a folder, next to a file), Reveal in File Explorer / Finder / File Manager (`cx.reveal_path`), Add to Chat, Copy Path, Copy Relative Path (to the root, `/` between names), Rename, Delete….
- Reveal and Copy Path only show for this device's projects: another host's path means nothing here.

New File / New Folder clear any search, open the folders down to the target, and put an inline name field (bordered, transparent background) at the top of that folder's listing; it's focused once its row exists (after the folder loads) and scrolled into view. Enter or blur creates it (missing parent folders included, so `a/b.rs` works), Escape cancels. Empty names do nothing; names that aren't plain relative paths (`..`, absolute, `.`) are rejected with a log warning. An existing file is never overwritten.

Rename swaps the row's name for the same kind of field, all selected; Enter or blur renames, Escape cancels. One path component only; an existing name is refused (a case-only rename is allowed). A renamed open folder closes. Starting one edit cancels the other.

Delete asks first in a small modal ("Delete “name”?", Cancel / Delete) and then has the host move the entry to its trash, never deleting outright; for another device the dialog says "the trash on Gaming PC".

Add to Chat inserts the path as a mention pill (`ThreadView::mention_path`, `/`-separated, relative to the root) into the active tab's composer and focuses it.

File operations go to the host (`create_entry`, `rename_entry`, `trash_entry`, which refuse anything outside the root), log failures, and re-read the parent folder right away instead of waiting for the watcher.

A medium search field with a standard border and transparent background sits below the project header. Search checks filenames and relative paths across the active root, including collapsed folders. It skips `.git`, respects ignore files, and never reads file contents for matches. Each space-separated term must occur somewhere in the path. Matching ignores case and accepts both slash styles.

The host's `SearchFiles` ([`file_search`](file_search.md)) runs after 140 ms without edits; a failed search shows "Couldn’t search all folders". It shows up to 500 files, ranking exact filenames first. Each result shows its parent folder and has a full relative path tooltip. Clearing the field restores the tree and its scroll position. Escape clears the query. Refresh reruns the query, as does switching roots.

## Right sidebar

`right_sidebar.rs` (`RightSidebar`) and `right_sidebar/panel.rs` (`PanelKind` and its content). The same entity renders in the right panel or, maximized, in the center.

- A 40px tab strip (bottom `border`) over the active tab's content. Tabs look like the workspace's [tab bar](workspace.md#tab-bar) (28px, 6px corners, `hover` fill when active, 1px dividers hidden beside the active tab, close button shown on the active tab and on hover) but fit their title, up to 160px; the kind's icon is muted unless active. The strip scrolls sideways when full.
- A ghost "+" right after the tabs opens a menu of `PanelKind::ALL`, calling `open`.
- Click activates; middle-click, the close button or the right-click menu ("Close tab", "Close other tabs", "Close tabs to the right") close. Every tab can close; with none open the content shows "No open tabs" and a button per kind. Closing the active tab activates the one that slides into its place, or the one before it at the end.
- Drag a tab onto another to move it, as in the workspace's tab bar.
- Focus: it's `Focusable`, in the `RightSidebar` key context. A click anywhere in it focuses it, unless something inside took focus on that click. While focus is in it, `CloseTab` closes its active tab (and with no tabs does nothing) instead of the workspace's; the right-click menu shows that shortcut. A click in the center moves focus from it to the workspace's active tab (not while maximized, where it is the center). Hiding it with focus inside hands focus to the workspace's active tab, or `AppShell` with none.
- Content is a mock for now: the kind's icon, the tab's title and a muted line about what it will show.
- Saved as `right_tabs` (kind ids, in order) and `right_active_tab` in `workbench` on every change. Never saved means the defaults (Changes, Files, Terminal; Changes active); unknown ids and extra tabs of a one-tab-only kind are skipped on load, and the active tab falls back to the first.

## Not yet

- Categories besides Threads.
- Right sidebar tabs show mocks: no diff, file viewer, terminal or browser yet, and of the tab shortcuts only `CloseTab` works there.
- Nothing stops the side panels from squeezing the center to nothing in a narrow window.

## Dependencies

- `gpui`
- [`client`](client.md), [`protocol`](protocol.md)
- `tracing`
- [`assets`](assets.md), [`command_palette`](command_palette.md), [`devices`](devices.md), [`keymap`](keymap.md), [`notifications`](notifications.md), [`platform`](platform.md), [`settings`](settings.md), [`settings_ui`](settings_ui.md), [`sidebar`](sidebar.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md), [`workspace`](workspace.md)
