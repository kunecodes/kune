# sidebar

The left sidebar: every project from the `HostStore` as a collapsible group of its threads. Opening a thread goes through the [`Workspace`](workspace.md); everything else through the `Client`.

```
┌──────────────────────────────┐
│ PROJECTS                 [+] │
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
- `Sidebar::new(cx)`: an entity; `AppShell` creates it after `Workspace::init` (it reads `Workspace::global`) and the `Workbench` renders it.
- `.selected_project(cx) -> Option<ProjectId>`: where a new thread goes. The selected row's project (the selection follows the active tab), or else the first project.
- `sidebar::add_project(cx)`: opens the system folder picker (one directory) and calls `Client::create_project`. A failure is only logged for now; the project shows up through the `HostStore`. `AppShell`'s `AddProject` action calls it.

## Rows

- A 36px header: "Projects" and an add-project button.
- Each project is a row with its icon, its name, and a "New thread" button that shows on hover or while it's selected. The icon is the image `Client::project_icon` finds in the project folder (14px, 3px corners), or else a muted folder icon (also when the image won't decode); while the row is hovered, a chevron takes its place. Icons load for every project when a snapshot arrives (each connect, so a newly added favicon shows up after a restart), and when a project is added or updated; a failed load keeps the old icon. Clicking the row collapses or expands it. Under it, its active threads, most recently updated first, then an "Archived" row with a count, collapsed by default, and under that the archived threads.
- Each thread row has a `ThreadStatusIcon` with the thread's harness (so an idle thread shows its harness's mark), the title (muted unless selected) and how long ago it was updated ("now", "5m", "3h", "2d", "1w", "4mo", "2y"). Clicking shows it in the active tab (or activates the tab already showing it); ctrl-click (cmd on macOS) or middle-click opens it in a new tab. Focus stays in the sidebar.
- Rows are 28px with 6px corners. The selected one has the `hover` background; others get it at 60% on hover. Threads are indented 24px, archived threads 40px.
- Relative times re-render every 30 seconds.
- Collapsed projects and open archive groups aren't saved yet.

## Empty states

- Before the first snapshot: "Loading…".
- No projects: "No projects yet" and an "Add project" button.
- While not connected, a footer shows a dot (amber connecting or reconnecting, red disconnected) and the status or error.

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
| enter | Opens a thread and focuses its composer; collapses or expands a project or the archived group |
| left | Collapses a project or the archived group; on a thread, selects its parent row |
| right | Expands a project or the archived group |

The selection follows the active tab; a new thread's draft selects its project. Keys do nothing while renaming.

## Tests

`relative_time` has unit tests. The rest is covered by running the app.

## Dependencies

- `gpui`, `tracing`
- [`client`](client.md), [`protocol`](protocol.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md), [`workspace`](workspace.md)
