# sidebar

The left sidebar: every host's projects (from each host's `HostStore`) as collapsible groups of their threads. Opening a thread goes through the [`Workspace`](workspace.md); everything else through that host's `Client` ([client](client.md#hosts)).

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
│   ▸ Archived               4 │
│ ◆ website                    │
├──────────────────────────────┤
│ ● Reconnecting (attempt 2)…  │  only while not connected
└──────────────────────────────┘
```

## API

- `sidebar::init(cx)`: binds the list's keys in the `Sidebar` context. Call once at startup, after `ui::init`.
- `Sidebar::new(nav, cx)`: an entity; `AppShell` creates it after `Workspace::init` (it reads `Workspace::global`) and the `Workbench` renders it. `nav` is the buttons at the top.
- `NavItem::new(label, icon, action)`: a nav button. Clicking dispatches the action from the sidebar; the shortcut shown is `keymap::keys_for(action)`, so it follows rebinds. `AppShell` passes "New thread" (`NewThread`), "Search" (`ToggleCommandPalette`) and "Add project" (`AddProject`); the actions live in `app_shell`, which depends on this crate.
- `.selected_project(cx) -> Option<(HostId, ProjectId)>`: where a new thread goes. The selected row's project (the selection follows the active tab), or else the first project of the selected row's host, or of the first host with one.
- `.selected_host(cx) -> Option<HostId>`: the selected row's host, else the first host.
- `.add_project(window, cx)`: adds a project on the selected row's host (see [Adding a project](#adding-a-project)). `AppShell`'s `AddProject` action calls it.

## Adding a project

- On this device's host: the system folder picker (one directory), then `Client::create_project`. A failure is only logged for now; the project shows up through the `HostStore`.
- On another host, whose folders the system picker can't see: a `Medium` `Modal`, "Add project on {host}", with a `FolderPicker` (`folder_picker.rs`). It opens on the host's home folder (`Client::list_folders(None)`) with the path in a `Small` `TextInput` (focused), and below it a 280px scrolling list: ".." for the parent, then the folders; clicking one lists it. Typing a path and pressing enter lists it too (`~` and `..` work; the host resolves them). A `Spinner` shows next to the path while a request is out, and errors (an offline host, a missing folder) show in red under it.
- "Add project" (accent, disabled while busy) lists the path in the input first, so the host resolves it, then calls `create_project` with it; the dialog closes once that succeeds, and an error keeps it open. Cancel, escape or clicking outside close it.
- Folder names are joined with the host's separator (`\` when its paths have only those, else `/`), not this device's.
- The host heading has an "Add project" button (`AddFolder`, on hover or while selected) that does the same for that host.

## Rows

- The nav buttons: rows like the others (never selected), a muted 16px icon, the label, and the shortcut as muted `XSmall` plain text (`Ctrl+N`, `ui::keys_text`). 10px below them, the projects.
- Each project is a row with its icon, its name, and a "New thread" button that shows on hover or while it's selected. The icon is the image `Client::project_icon` finds in the project folder (14px, 3px corners), or else a muted folder icon (also when the image won't decode); while the row is hovered, a chevron takes its place. Icons load for every project when a snapshot arrives (each connect, so a newly added favicon shows up after a restart), and when a project is added or updated; a failed load keeps the old icon. Clicking the row collapses or expands it. Under it, its active threads, most recently updated first, then an "Archived" row with a count, collapsed by default, and under that the archived threads.
- Each thread row has a `ThreadStatusIcon` with the thread's harness (so an idle thread shows its harness's mark), the title (muted unless selected) and how long ago it was updated ("now", "5m", "3h", "2d", "1w", "4mo", "2y"). Clicking shows it in the active tab (or activates the tab already showing it); ctrl-click (cmd on macOS) or middle-click opens it in a new tab. Focus stays in the sidebar.
- Rows are 28px with 6px corners. The selected one has the `hover` background; others get it at 60% on hover. Threads are indented 24px, archived threads 40px.
- Relative times re-render every 30 seconds.
- With more than one host, each host's projects sit under a heading row: a chevron, the host's name (muted `XSmall` medium, `Client::name`), and on the right its connection status with a dot (as in the footer below) or "No projects". Clicking it collapses or expands the host. Hosts come in the order they were added (the local one first). With one host there's no heading, as before.
- Collapsed projects and open archive groups aren't saved yet. Neither are collapsed hosts.

## Empty states

- With one host, before its first snapshot: "Loading…"; with no projects: "No projects yet" (the nav's "Add project" is right above). With several, the list always shows, and an empty host's heading says "No projects".
- With one host, while it's not connected, a footer shows a dot (amber connecting or reconnecting, red disconnected) and the status or error. With several, each heading shows its own.

## Menus

Right-click (`ui::ContextMenu`):

- Project: "New thread", then "Remove project…" (destructive), which asks first in a `Small` `Modal`: its threads are deleted along with their worktrees, and the project folder isn't touched. Remove calls `Client::remove_project`.
- Thread: "Open in new tab", then "Rename" and "Archive" / "Unarchive" (`Client::archive_thread`).
- Rename swaps the title for an `XSmall` `TextInput` with the title selected. Enter or clicking away saves (`Client::rename_thread`, skipped if empty or unchanged), escape cancels; either way focus comes back to the sidebar.
- Failures are only logged for now.

## Keys

The sidebar takes focus on a left mouse down anywhere in it (except in the rename input). Then:

| Key | Does |
| --- | --- |
| up / down | Moves the selection through the visible rows (stops at the ends) and scrolls it into view |
| enter | Opens a thread and focuses its composer; collapses or expands a host, a project or the archived group |
| left | Collapses a host, a project or the archived group; on a collapsed project, selects its host; on a thread, selects its parent row |
| right | Expands a host, a project or the archived group |

The selection follows the active tab; a new thread's draft selects its project. Keys do nothing while renaming.

## Tests

`relative_time` has unit tests, and `folder_picker` tests joining with the host's separator. A `#[gpui::test]` runs the `FolderPicker` against a real `Host` in a test window: home listed first, a folder listed with its path in the input, a typed path with `..` added as a project at its resolved root (emitting `Added`), and a path that isn't absolute showing an error. The rest is covered by running the app.

## Dependencies

- `gpui`, `tracing`
- [`client`](client.md), [`keymap`](keymap.md), [`protocol`](protocol.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md), [`workspace`](workspace.md)
- Dev: `gpui` (`test-support`), `futures`, [`host`](host.md), [`identity`](identity.md), [`settings`](settings.md) (`test-support`), `tempfile`
