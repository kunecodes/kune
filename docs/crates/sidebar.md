# sidebar

Every host's active threads in one list: pinned, the user's own sections, new threads' drafts, then the rest by status, by project or ungrouped, and hidden ones last. Opening threads goes through [`Workspace`](workspace.md), the rest through the row's host's `Client`.

- Clicks keep focus in the sidebar so its keys work, except on a draft; enter opens a thread and focuses its composer.
- The selection follows the active tab; only keys select other rows. `selected_project` decides where a new thread goes.
- `model.rs` decides which rows show and what a move does, `list.rs` animates them and finds drop targets, `row.rs` draws them from plain data. Only `sidebar.rs` touches hosts and settings.
- A thread shows in one place: hidden beats pinned beats section. Busy, unread, open or drafted ones show even past a group's limit.
- Pins live on the host; their order, the projects' order and sections are synced settings, and may name threads of hosts that aren't here, so keep those.
- Row heights are fixed per kind (`RowView::height`) because drop targets and animations are worked out without measuring.
- An unread thread keeps its place while it's open after reading, or it would move from under the click.
- A drag shows its result in the list right away but saves only on drop.
- An offline host's rows stay readable, but what needs the host is disabled.
- `add_project` uses the system picker on this device; other devices use the folder browser, which joins paths in the host's style.
- "Copy session ID" is the harness's own ID (for `claude --resume`), not Kune's.
- Archived threads live in Settings, not here. Failures are only logged.
