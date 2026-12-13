# workspace

The open tabs: which one is active, back / forward through the tabs you've been on, and reopening them at launch. `Workspace` renders the active tab in the workbench's center; `TabBar` renders the tabs in the top bar.

## API

- `Workspace::init(window, cx) -> Entity<Workspace>`: creates the workspace and sets it as a GPUI global. `AppShell::new` calls it once, while building the main window's root view. Restores the saved tabs once the `HostStore` has its first snapshot (see [Saving](#saving)).
- `Workspace::global(cx) -> Entity<Workspace>`: the global, for any view that opens threads or reads tabs (`Sidebar`, `Workbench`, the top bar). Panics before `init`.
- `Tab`: `enum Tab { Thread(Entity<ThreadView>) }`. Diff and terminal tabs get added later. `.id(cx) -> TabId`.
- `TabId`: `Thread(ThreadId)`. What a tab shows; one thread never gets two tabs.
- Reading: `tabs()`, `active_index()`, `active_tab()`, `active_tab_id(cx)`, `active_thread_id(cx)`, `can_go_back()`, `can_go_forward()`.
- `open_thread(thread_id, window, cx) -> Entity<ThreadView>`: activates the thread's tab, or opens one at the end.
- `new_thread(project_id, window, cx)`: `Client::create_thread` with the harness from `settings.default_harness` and `worktree` from `settings.default_worktree`, then opens the thread with its composer focused. A failure is only logged for now.
- `activate(ix, window, cx)`, `next_tab`, `previous_tab` (both wrap), `go_back`, `go_forward`, `close_tab(ix, window, cx)`, `close_active_tab`.
- `focus_active(window, cx)`: focuses the active tab (a thread's composer).
- Emits `WorkspaceEvent::ActiveTabChanged`; notifies on every change, and on every `HostStore` change (tab titles and status).
- `TabBar::new()`: the global workspace's tabs, for the title bar's `tabs` slot.

```rust
Workspace::global(cx).update(cx, |workspace, cx| {
    workspace.open_thread(thread_id, window, cx);
    workspace.focus_active(window, cx);
});
```

## Tabs

- A tab holds its `ThreadView`, which holds the thread's `ThreadStore`. So an open tab is a live subscription to the thread's stream, and closing it drops the view and unsubscribes (see [client](client.md#threadstore)).
- Opening appends the tab at the end.
- Closing the active tab goes back to the tab you were on before it (the top of the back history), or else to the tab that took its place, or the one before it.
- When the host removes a thread (`ThreadRemoved`, which removing a project sends for each of its threads, or a `Snapshot` without it), its tab closes. Archiving keeps the tab open.

## Focus

- Activating a tab moves focus into it only if focus was in the workspace already, since the old tab is leaving the tree. Focus elsewhere (the sidebar) stays, so you can click through threads and keep using the sidebar's keys.
- Clicking a tab and creating a thread also focus the tab.
- Closing a tab that has focus focuses the next active tab, or the workspace itself when none is left. Otherwise nothing would have focus, and actions would dispatch above `AppShell`'s handlers.

## History

- Activating a different tab pushes the old one onto the back history (at most 100) and clears forward. Going back or forward moves the current tab onto the other stack, without recording.
- Closing a tab removes it from both stacks. Entries equal to the active tab are dropped from the top of each, so back and forward always go somewhere else.

## Saving

- The open tabs and the active index are saved as `tabs` in `device.json` (see [settings](settings.md)) on every change.
- At launch they come back once the `HostStore` has loaded. Threads that no longer exist, IDs that don't parse, duplicates and tab kinds from a newer version are skipped, and the active index is mapped over them (the first tab if the active one is gone). Tabs opened in the meantime stay, after the restored ones, and keep the active tab.
- Nothing is saved until then, so a slow or failed start doesn't wipe the saved tabs.

## Tab bar

- Each tab is 28px tall, 96 to 200px wide (they shrink before the strip scrolls sideways), with 6px corners: a `ThreadStatusIcon`, the title (muted unless active, truncated) and an `XSmall` ghost close button. The active tab is `raised` with a `border`; others get `hover` on hover and show the close button only then.
- Click activates and focuses; middle-click or the close button closes. Tabs `.occlude()`, so they aren't part of the window drag area, but the strip around them is.
- A thread the `HostStore` doesn't know yet (just created) shows as "New thread".

## Tests

`tests/workspace.rs` sets the workspace up through `Workspace::init` in a test window's root view, like the app, and runs against a real `Host` with a `FakeHarness` over an in-process transport, in a temporary git repo, with in-memory settings (`settings::init_in_memory`):

- one tab per thread, back / forward, next / previous wrapping, closing going back to the tab before with focus following, and what gets saved
- restoring saved tabs, skipping missing threads, bad IDs, unknown kinds and duplicates
- `new_thread` using the default harness and worktree settings, and removing the project closing the tab

## Not yet

- Reordering tabs by dragging, a tab context menu, closing other tabs.
- Diff and terminal tabs.

## Dependencies

- `gpui`, `tracing`
- [`client`](client.md), [`protocol`](protocol.md), [`settings`](settings.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md)
- dev: `futures`, `gpui` with `test-support`, [`host`](host.md), [`identity`](identity.md), [`settings`](settings.md) with `test-support`, `tempfile`
