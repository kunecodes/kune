# sidebar

Every host's projects as collapsible groups of active threads, with a header per host once there are several. Opening threads goes through [`Workspace`](workspace.md), the rest through the row's host's `Client`.

- Clicks keep focus in the sidebar so its keys work; enter opens a thread and focuses its composer.
- The selection follows the active tab; only keys select other rows. `selected_project` decides where a new thread goes.
- Threads that are selected, running, waiting or pinned show even past the five-thread limit.
- An offline host's rows stay readable, but what needs the host is disabled.
- `add_project` uses the system picker on this device; other devices use the folder browser, which joins paths in the host's style.
- "Copy session ID" is the harness's own ID (for `claude --resume`), not Kune's.
- Archived threads live in Settings, not here. Failures are only logged.
