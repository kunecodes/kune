# sidebar

The left sidebar: every host's projects (from each [`Client`](client.md#hosts)'s `HostStore`) as collapsible groups of their threads. There are no device headers: the same repository on several devices is one project (`Hosts::project_groups`, see [client](client.md#project-groups)), its threads from every device together, and another device's thread names its device. This device's projects come first. Opening a thread goes through the [`Workspace`](workspace.md); everything else through the project's or thread's `Client` (`Client::for_project` / `for_thread`).

```
┌──────────────────────────────┐
│ +  New thread         Ctrl+N │  nav items from AppShell
│ ⌕  Search       Ctrl+Shift+P │
│ ▣  Add project        Ctrl+O │
│                              │
│ ◆ kune                   [+] │  ◆ project icon, ▾ on hover
│     ◌ Fix the reconnect   2m │
│     ● Add tab bar         1h │
│     ✻ Settings dialog     3d │  ✻ harness mark when idle
│     ◌ Fix CI    Desktop   4d │  another device's thread
│ ◆ website                    │
│ ◆ api                        │  only on another device
├──────────────────────────────┤
│ ● Reconnecting (attempt 2)…  │  only while not connected
└──────────────────────────────┘
```

## API

- `sidebar::init(cx)`: binds the list's keys in the `Sidebar` context. Call once at startup, after `ui::init`.
- `Sidebar::new(nav, cx)`: an entity; `AppShell` creates it after `Workspace::init` (it reads `Workspace::global`) and the `Workbench` renders it. `nav` is the buttons at the top.
- `NavItem::new(label, icon, action)`: a nav button. Clicking dispatches the action from the sidebar; the shortcut shown is `keymap::keys_for(action)`, so it follows rebinds. `AppShell` passes "New thread" (`NewThread`), "Search" (`ToggleCommandPalette`) and "Add project" (`AddProject`); the actions live in `app_shell`, which depends on this crate.
- `.selected_project(cx) -> Option<ProjectId>`: where a new thread goes. The selected row's project (the selection follows the active tab; a project row is its group, so this device's copy when there is one, and a thread's row its own project), or else this device's first project.
- `sidebar::add_project(cx)`: opens the system folder picker (one directory) and calls `Client::create_project` on this device's host. A failure is only logged for now; the project shows up through the `HostStore`. `AppShell`'s `AddProject` action calls it.

## Rows

- The nav buttons: rows like the others (never selected), a muted 16px icon, the label, and the shortcut as muted `XSmall` plain text (`Ctrl+N`, `ui::keys_text`). 10px below them, the projects.
- A project row stands for its group and uses its `id` (this device's copy when there is one, else the first host's), for its name, icon, collapsing and "New thread", which opens a draft on that copy; the composer's device chip moves it ([thread_view](thread_view.md#composer)). A project only on an offline device stays while its host's store keeps its last state.
- Each project is a row with its icon, its name, and a "New thread" button that shows on hover or while it's selected. The icon is the image `Client::project_icon` finds in the project folder (14px, 3px corners; rasterized at exactly the window's device pixels in `project_icon.rs`, SVGs by GPUI's renderer and bitmaps with a premultiplied Lanczos resize, since GPUI otherwise draws an image at its own size and lets the GPU shrink it, which aliases), or else a muted folder icon (also when the image won't decode, and for every project while `settings.show_project_icons` is off, in the hover card too); while the row is hovered, a chevron takes its place. Icons load for every project when a snapshot arrives (each connect, so a newly added favicon shows up after a restart), and when a project is added or updated; a failed load keeps the old icon. Clicking the row collapses or expands it. Archived threads aren't listed; they live in Settings → Archived ([settings_ui](settings_ui.md)).
- Pinned threads come first in their project (most recently pinned on top), always shown and not counted in the five below. There's no separate pinned section.
- Each project shows its five most recently updated active threads. Older threads stay above the toggle if open in the active tab, running or awaiting approval. The compact list also keeps the sidebar selection visible. A muted link aligned with the titles shows the number of hidden threads, such as "Show 3 more". It brightens on hover without an underline. Clicking it restores the full list in date order, with "Show less" at the end. Expanding with the keyboard selects the first newly revealed thread.
- Each thread row has a `ThreadStatusIcon` with the thread's harness (so an idle thread shows its harness's mark), the title (muted unless selected), another device's name for its threads (muted `XSmall`, at most 96px) and how long ago it was updated ("now", "5m", "3h", "2d", "1w", "4mo", "2y"), or a muted pin icon if it's pinned. Clicking shows it in the active tab (or activates the tab already showing it); ctrl-click (cmd on macOS) or middle-click opens it in a new tab. Focus stays in the sidebar.
- Resting the pointer on a thread row for 700ms opens a `ui::HoverCard` to its right (`thread_card.rs`): the title (wrapped) over a muted `XSmall` line with its status when not idle ("Working", "Waiting for you" or "Errored") and "Updated 5 minutes ago"; then icon-led rows: the project's icon (or a folder) and name, a branch icon and the worktree's branch (only with a worktree), and the harness's mark with the model (label · effort · Fast, as `HarnessInfo::fit` resolves the thread's config; the harness's name if there's no model). It reads the `HostStore` every frame it shows, so it stays current. Not while the row is being renamed.
- Rows are 28px with 6px corners. The selected one has the `hover` background; others get it at 60% on hover. Threads are indented 24px.
- Relative times re-render every 30 seconds.
- Collapsed projects and expanded thread lists aren't saved yet.

## Empty states

- Before this device's host's first snapshot: "Loading…".
- No projects on any host: "No projects yet" (the nav's "Add project" is right above).
- While not connected to this device's host, a footer shows a dot (amber connecting or reconnecting, red disconnected) and the status or error.

## Menus

Right-click (`ui::ContextMenu`):

- Project: "New thread", then "Remove project…" (destructive), which asks first in a `Small` `Modal`: its threads are deleted along with their worktrees, and the project folder isn't touched. Remove calls `Client::remove_project`. A project on several devices has "Remove from {device}…" per copy instead; the dialog names the device and says the project stays on the others.
- Thread, in groups: "Open in new tab"; "Rename" and "Generate new title"; "Copy session ID"; "Pin" or "Unpin" (`Client::pin_thread`) and "Archive" (`Client::archive_thread`). An archived thread keeps its pin.
- "Generate new title" calls `thread_view::generate_title`; the title shimmers (`ui::Shimmer`) until it's done, and asking again meanwhile does nothing.
- "Copy session ID" loads the thread (`Client::load_thread`) and copies its latest session's harness session ID (what `claude --resume` or Codex's resume takes). Nothing is copied if no session has one yet.
- Rename swaps the title for an `XSmall` `TextInput` with the title selected. Enter or clicking away saves (`Client::rename_thread`, skipped if empty or unchanged), escape cancels; either way focus comes back to the sidebar.
- Failures are only logged for now.

## Keys

The sidebar takes focus on a left mouse down anywhere in it (except in the rename input). Then:

| Key | Does |
| --- | --- |
| up / down | Moves the selection through the visible rows (stops at the ends) and scrolls it into view |
| enter | Opens a thread and focuses its composer; collapses or expands a project or older threads |
| left | Collapses a project or older threads; on a thread, selects its parent row |
| right | Expands a project or older threads |

The selection follows the active tab; a new thread's draft selects its project. Clicking a project or "Show more" toggles it and puts the selection back on the active tab's row, so only keys select those rows. Keys do nothing while renaming.

## Tests

The compact and expanded thread lists have unit tests. The rest is covered by running the app.

## Dependencies

- `gpui`, `tracing`
- [`client`](client.md), [`keymap`](keymap.md), [`model_picker`](model_picker.md) (`effort_label`, `harness_mark`), [`protocol`](protocol.md), [`settings`](settings.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md), [`workspace`](workspace.md)
