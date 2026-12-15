# workspace

The open tabs, browser style: each tab shows one location (a thread or a new thread's draft) and has its own back / forward history; the tabs and the active one are reopened at launch. `Workspace` renders the active tab in the workbench's center; `TabBar` renders the tabs in the top bar.

## API

- `Workspace::init(window, cx) -> Entity<Workspace>`: creates the workspace and sets it as a GPUI global. `AppShell::new` calls it once, while building the main window's root view. Call after the hosts are added (`local_host::init`). Restores each host's saved tabs once its `HostStore` has its first snapshot (see [Saving](#saving)).
- `Workspace::global(cx) -> Entity<Workspace>`: the global, for any view that opens threads or reads tabs (`Sidebar`, `Workbench`, the top bar). Panics before `init`.
- `Location`: `Thread(HostId, ThreadId)` or `Draft(HostId, ProjectId)`, what a tab shows and on which host; `.host_id()`. A tab's view uses that host's `Client` ([client](client.md#hosts)).
- `Tab`: `.id() -> TabId` (stable for the tab's life, for element IDs and drag and drop), `.view() -> &Entity<ThreadView>`, `.location(cx)`.
- Reading: `tabs()`, `active_index()`, `active_tab()`, `active_location(cx)`, `host_store(host_id)` (while the host is added), `can_go_back()`, `can_go_forward()` (the active tab's history), `can_close(id, cx)`.
- `open_thread(host_id, thread_id, new_tab, window, cx)`: activates the tab already showing the thread; otherwise shows it in the active tab, or in a new tab at the end with `new_tab` (or when there are no tabs).
- `new_thread(host_id, project_id, window, cx)`: shows a draft (`ThreadView::draft`, harness from `settings.default_harness`, `worktree` from `settings.default_worktree`) in the active tab if it's a draft, or else in any draft tab, or else in a new tab; then focuses its composer. Nothing is created on the host until the draft's first message (see [Drafts](#drafts)).
- `activate(ix, window, cx)`, `activate_at(ix)` (the last tab when there are fewer), `activate_last`, `next_tab`, `previous_tab` (both wrap), `go_back`, `go_forward`, `move_tab(id, to, cx)`.
- Closing: `close_tab(id)`, `close_active_tab`, `close_other_tabs(id)`, `close_tabs_to_right(id)`.
- `focus_active(window, cx)`: focuses the active tab (a thread's composer).
- Emits `WorkspaceEvent::ActiveTabChanged` when the active tab or what it shows changes; notifies on every change, and on every change of any host's `HostStore` (tab titles and status).
- `TabBar::new()`: the global workspace's tabs, for the title bar's `tabs` slot. `.close_keybinding(keys)` shows the shortcut in the tab menu; `.end_slot(element)` goes right after the tabs (the shell's "New thread" button).

```rust
Workspace::global(cx).update(cx, |workspace, cx| {
    workspace.open_thread(host_id, thread_id, false, window, cx);
    workspace.focus_active(window, cx);
});
```

## Tabs

- A tab holds the `ThreadView` it shows, which holds the thread's `ThreadStore`. So an open tab is a live subscription to its thread's stream; showing something else or closing the tab drops the view and unsubscribes (see [client](client.md#threadstore)).
- Opening appends the tab at the end.
- There's always a tab while a project exists: closing the last one opens a draft for its project (or the first project of the first host that has one), and the last tab can't close while it's a draft, since that's already the empty state. With no projects there are no tabs and the center shows a hint.
- Closing the active tab activates the tab that slides into its place, or the one before it at the end.
- When the host removes a thread (`ThreadRemoved`, which removing a project sends for each of its threads, or a `Snapshot` without it), the tabs showing it close. Archiving keeps them open. A draft closes when its project goes.
- When a host is removed (`HostsEvent::Removed`: the device was unpaired), its tabs close. A host that's only offline keeps its tabs, showing it disconnected.

## Drafts

- A draft is a `ThreadView` with no thread yet: the composer in the middle of the tab, titled "New thread" in the tab bar.
- Its first message creates the thread, and the same view turns into it (see [thread_view](thread_view.md#drafts)). The view emits `ThreadViewEvent::Created`; the workspace saves and emits `ActiveTabChanged` if it's the active tab, so the sidebar selects the new thread.
- A tab keeps its draft view while it shows something else, so going back to the draft keeps what you typed.

## History

- Showing another location in a tab pushes the old one onto that tab's back history (at most 50) and clears its forward history. Switching tabs records nothing.
- Going back or forward moves the current location onto the other stack, skipping entries that are gone (threads or projects removed) or equal to the current one.
- History isn't saved.

## Focus

- Activating a tab, or showing something else in it, moves focus into it only if focus was in the workspace already, since the old view is leaving the tree. Focus elsewhere (the sidebar) stays, so you can click through threads and keep using the sidebar's keys.
- Clicking a tab and `new_thread` also focus the tab.
- Closing a tab that has focus focuses the next active tab, or the workspace itself when none is left. Otherwise nothing would have focus, and actions would dispatch above `AppShell`'s handlers.

## Saving

- The open tabs (threads and drafts, each with its host's ID) and the active index are saved as `tabs` in `device.json` (see [settings](settings.md)) on every change. Tabs saved without a host ID (before there were remote hosts) belong to the local host.
- At launch each host's tabs come back once that host's `HostStore` has loaded, each in its saved place among the tabs already back. Threads and projects that no longer exist, IDs that don't parse, duplicates and tab kinds from a newer version are skipped. The saved active tab becomes active if it's back before anything else is; otherwise the first tab is once the first host's tabs are back, and a later host's tabs don't take it over. Tabs opened in the meantime stay, after the restored ones.
- Nothing is saved until the first host's tabs are back, so a slow or failed start doesn't wipe the saved tabs. A host that hasn't loaded yet (offline, or slow through the relay) keeps its saved tabs in their places, and the saved active tab if none is active.

## Tab bar

- Each tab is 28px tall, 176px wide shrinking to 96px before the strip scrolls sideways, with 6px corners and no border: a `ThreadStatusIcon` with the thread's harness, so an idle thread shows its mark (a `PenNewSquare` icon for a draft), the title (muted unless active, truncated) and an 18px close button (`border` on hover), hidden when the tab can't close. The active tab is filled with `hover`; others get a lighter `hover` on hover and show the close button only then. A 1px `border` divider sits between tabs, hidden on either side of the active one. The tooltip shows the full title, or "New thread in {project}" for a draft.
- Click activates and focuses; middle-click or the close button closes. Tabs `.occlude()`, so they aren't part of the window drag area, but the strip around them is.
- Drag a tab onto another to move it: the left half of a tab drops before it, the right half after it, and a 2px `accent` line marks that edge. Drops that wouldn't move anything show no line.
- Right-click: "Close tab" (with its shortcut), "Close other tabs", "Close tabs to the right".
- A thread the `HostStore` doesn't know yet (just created) shows as "New thread".

## Tests

`tests/workspace.rs` (`#[gpui::test]`) runs the workspace against real `Host`s with a `FakeHarness`, over an in-process transport, in an empty test window:

- saved tabs across two hosts: the first host's come back while the second is away, the saved file keeping the second's in its place; the second's slotting into its place once it's added, without taking the active tab; and closing when it's removed
- tabs saved without a host ID going to the local host, and saving with it
- opening a thread on another host using that host's `Client`

Dev-dependencies: `futures`, `gpui` (`test-support`), [`host`](host.md), [`identity`](identity.md), [`settings`](settings.md) (`test-support`), `tempfile`.

## Not yet

- Diff and terminal tabs.

## Dependencies

- `gpui`, `tracing`
- [`client`](client.md), [`protocol`](protocol.md), [`settings`](settings.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md)
