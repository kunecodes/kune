# workspace

Browser-style tabs. Each shows a `Location` (thread, draft or subagent) and has its own back / forward history. `Workspace` renders the active tab, `TabBar` the strip.

- A tab holds its `ThreadView`, so an open tab is a live subscription.
- There's always a tab while a project exists: closing the last one opens a draft.
- `open_thread` goes to the tab already showing the thread, or uses the active tab unless `new_tab`.
- Going to a subagent keeps the thread's view in the tab, so going back finds what was queued.
- A draft has an ID, so a project can have many. New thread leaves a written one to the sidebar and shows a blank one.
- Reopening a closed tab makes a new view from its place and history, with the draft [`thread_view`](thread_view.md) kept; its queue is gone. Only tabs the user closed come back, not after a restart.
- Tabs close when their thread, project or host goes. Only that host's tabs are checked, and not before its first snapshot.
- Activating a tab moves focus into it only if focus was in the workspace, so the sidebar keeps its keys. Closing the focused tab must focus something, or actions dispatch above `AppShell`.
- Tabs are saved only after the saved ones were restored, so a failed start doesn't wipe them.
- Tabs must not `.occlude()` (the strip does): it would keep the wheel from scrolling. Some space always stays free to drag the window by.
