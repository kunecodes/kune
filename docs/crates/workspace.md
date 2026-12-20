# workspace

The open tabs, browser style: each tab shows one location (a thread, a new thread's draft or a thread's subagent) and has its own back / forward history; the tabs and the active one are reopened at launch. `Workspace` renders the active tab in the workbench's center; `TabBar` renders the tabs in the top bar.

## API

- `Workspace::init(window, cx) -> Entity<Workspace>`: creates the workspace and sets it as a GPUI global. `AppShell::new` calls it once, while building the main window's root view. Restores the saved tabs once this device's `HostStore` has its first snapshot (see [Saving](#saving)).
- `Workspace::global(cx) -> Entity<Workspace>`: the global, for any view that opens threads or reads tabs (`Sidebar`, `Workbench`, the top bar). Panics before `init`.
- `Location`: `Thread(ThreadRef)`, `Draft(ProjectRef)` or `Subagent(ThreadRef, ItemId)` (by the call that started it), what a tab shows, on which host (`.host()`). A tab's `ThreadView` holds that host's `Client`.
- `Tab`: `.id() -> TabId` (stable for the tab's life, for element IDs and drag and drop), `.view() -> &Entity<ThreadView>`, `.location(cx)`.
- `active_files(cx) -> Option<(Client, FileRoot, HostPath)>`: the active tab's files, for the file tree: its host's client, the `FileRoot` (`ThreadView::files`: the thread's worktree when it has one, else its project's folder, as for a draft) and that folder's path on the host.
- Reading: `tabs()`, `active_index()`, `active_tab()`, `active_location(cx)`, `active_thread(cx) -> Option<ThreadRef>` (`None` for a draft or a subagent), `can_go_back()`, `can_go_forward()` (the active tab's history), `can_close(id, cx)`.
- `open_thread(thread: ThreadRef, new_tab, window, cx)`: does nothing for a host `Hosts` doesn't have; otherwise activates the tab already showing the thread, or one showing a subagent of it, which goes back to the thread; otherwise shows it in the active tab, or in a new tab at the end with `new_tab` (or when there are no tabs).
- `open_subagent(thread: ThreadRef, call: ItemId, window, cx)`: activates the tab showing the subagent, or shows it in the active tab, so back leads to its thread. `ThreadViewEvent::OpenSubagent` calls it; `OpenThread`, from a subagent's header or bar, is `open_thread`.
- `new_thread(project: ProjectRef, window, cx)`: shows a draft on that host (`ThreadView::draft`, harness from `settings.default_harness`, `worktree` from `settings.default_worktree`) in the active tab if it's a draft, or else in any draft tab, or else in a new tab; then focuses its composer. Nothing is created on the host until the draft's first message (see [Drafts](#drafts)).
- `activate(ix, window, cx)`, `activate_at(ix)` (the last tab when there are fewer), `activate_last`, `next_tab`, `previous_tab` (both wrap), `go_back`, `go_forward`, `move_tab(id, to, cx)`.
- Closing: `close_tab(id)`, `close_active_tab`, `close_other_tabs(id)`, `close_tabs_to_right(id)`.
- `focus_active(window, cx)`: focuses the active tab (a thread's composer).
- Emits `WorkspaceEvent::ActiveTabChanged` when the active tab or what it shows changes; notifies on every change, and on every host's `HostStore` change (tab titles and status).
- `TabBar::new()`: the global workspace's tabs, for the title bar's `tabs` slot. `.close_keybinding(keys)` shows the shortcut in the tab menu; `.end_slot(element)` goes right after the tabs (the shell's "New thread" button).

```rust
Workspace::global(cx).update(cx, |workspace, cx| {
    workspace.open_thread(client.thread_ref(thread_id), false, window, cx);
    workspace.focus_active(window, cx);
});
```

## Tabs

- A tab holds the `ThreadView` it shows, which holds the thread's `ThreadStore`. So an open tab is a live subscription to its thread's stream; showing something else or closing the tab drops the view and unsubscribes (see [client](client.md#threadstore)).
- Opening appends the tab at the end.
- There's always a tab while a project exists: closing the last one opens a draft for its project (or the first project), and the last tab can't close while it's a draft, since that's already the empty state. With no projects there are no tabs and the center shows a hint.
- Closing the active tab activates the tab that slides into its place, or the one before it at the end.
- When a host removes a thread (`ThreadRemoved`, which removing a project sends for each of its threads, or a `Snapshot` without it), the tabs showing it or a subagent of it close. Archiving keeps them open. A draft closes when its project goes. Only that host's tabs are checked; another host's snapshot says nothing about them, and a host that hasn't sent its first snapshot keeps its tabs.
- When a host leaves `Hosts`, its tabs close.

## Drafts

- A draft is a `ThreadView` with no thread yet: the composer in the middle of the tab, titled "New thread" in the tab bar.
- Its first message creates the thread, and the same view turns into it (see [thread_view](thread_view.md#drafts)). The view emits `ThreadViewEvent::Created`; the workspace saves and emits `ActiveTabChanged` if it's the active tab, so the sidebar selects the new thread.
- The composer's project picker can take a draft to another project, on any host ([thread_view](thread_view.md#drafts)). The tab stays, with what's typed; on `ThreadViewEvent::Moved` the workspace saves and emits the same way.
- A tab keeps its draft view while it shows something else, so going back to the draft keeps what you typed.

## History

- Showing another location in a tab pushes the old one onto that tab's back history (at most 50) and clears its forward history. Switching tabs records nothing.
- Going back or forward moves the current location onto the other stack, skipping entries that are gone (threads or projects removed) or equal to the current one.
- Leaving a thread for one of its subagents keeps the thread's view in the tab (`Tab::thread`), so going back finds what was typed, queued and scrolled to. It goes once the tab shows something else.
- Returning to a thread from its subagent (the bar, the header, the sidebar) is a step back when the thread is the last entry, so forward leads to the subagent again; otherwise it's a new entry.
- History isn't saved.

## Focus

- Activating a tab, or showing something else in it, moves focus into it only if focus was in the workspace already, since the old view is leaving the tree. Focus elsewhere (the sidebar) stays, so you can click through threads and keep using the sidebar's keys.
- Clicking a tab and `new_thread` also focus the tab.
- Closing a tab that has focus focuses the next active tab, or the workspace itself when none is left. Otherwise nothing would have focus, and actions would dispatch above `AppShell`'s handlers.

## Saving

- The open tabs (threads, drafts and subagents, with their host's ID unless it's this device's own) and the active index are saved as `tabs` in `device.json` (see [settings](settings.md)) on every change.
- At launch they come back once this device's `HostStore` has loaded. Threads and projects that no longer exist, tabs of hosts `Hosts` doesn't have, IDs that don't parse, duplicates and tab kinds from a newer version are skipped, and the active index is mapped over them (the first tab if the active one is gone). Tabs opened in the meantime stay, after the restored ones, and keep the active tab.
- Nothing is saved until then, so a slow or failed start doesn't wipe the saved tabs.

## Tab bar

- Each tab is 28px tall, 176px wide shrinking to 96px before the strip scrolls sideways, 5px apart, with 6px corners and no border: a `ThreadStatusIcon` with the thread's harness, so an idle thread shows its mark (a `PenNewSquare` icon for a draft), the title (muted unless active, truncated) and an 18px close button (`border` on hover), hidden when the tab can't close. The active tab is filled with `hover`; others get a lighter `hover` on hover and show the close button only then. A 1px `border` divider sits between tabs, hidden on either side of the active one. The tooltip shows the full title, "New thread in {project}" for a draft, or "{thread} / {subagent}" for a subagent (whose tab has its own title and status, from its view), followed by " · on {host}" for another host's tab, which also shows a small muted `devices` icon after its title.
- Click activates and focuses; middle-click or the close button closes. The strip is as tall as the tabs and `.occlude()`s, so it isn't part of the window drag area, but the space around it is. The tabs themselves don't occlude: that would keep the wheel from scrolling the strip.
- When the tabs don't fit: the wheel scrolls the strip, an edge with more tabs past it fades out (20px), and a chevron button after the end slot (pointing right, down while open) lists every tab in a menu, with the same icon as in the strip: the harness's mark, or its thread's status while it runs or waits. The active tab scrolls into view, clear of the fades, when another tab becomes active or the strip changes size, but not when you scroll it away yourself.
- 80px after the tabs always stay free to drag the window by, 50px of it while the chevron button shows. The button comes out of that space so that showing it doesn't change whether the tabs fit.
- Drag a tab to move it: a copy as wide as the tab follows the mouse, and its place in the strip stays empty and moves to where it would drop, before the first other tab whose middle is right of the mouse; the other tabs slide aside (`ui::Glide`). Dropping anywhere in the tab bar (strip, end slot or the space after) moves it there. Outside the tab bar the place goes back to where the tab was, and a drop there does nothing.
- Motion: a new tab grows in (width, its gap and opacity) over 180ms, a closed one shrinks away over 140ms where it was (ease-out quint); a tab closed while growing shrinks from where it got to. Each takes exactly one gap with it (its own, or the next tab's when it's first), so the rest end exactly where they stay. A slow frame advances them by at most 33ms, so they slow down instead of skipping. The first tabs drawn (restored at launch) just appear. All of it is static with reduce motion on. The state behind it (what was drawn last frame, closing tabs, the drag) is kept with `window.use_keyed_state("tab-bar")`.
- Right-click: "Close tab" (with its shortcut), "Close other tabs", "Close tabs to the right".
- A thread its `HostStore` doesn't know yet (just created) shows as "New thread".

## Tests

`tests/hosts.rs`, `#[gpui::test]`s against two real `Host`s (this device's and another, each with a `FakeHarness` and a project) over in-process transports:

- a draft on the other host sending its first message while another tab opens: the thread is created there and nowhere else, its tab turns into it, and the saved tabs carry the other host's ID only
- a draft moved to the other host from the picker's devices: its text and image go along (the image uploaded there too), the saved tab follows, and its message creates the thread there only
- the picker's side card, with motion on: level with the device's row, then with the project's and as tall as its list, then gone
- removing the other host's project closing only its tabs
- removing the other host from `Hosts` closing its tabs
- more tabs than fit in a narrow window (`TabBar`): the active one scrolled into view, the tab list button, the space to drag the window by, the wheel over a tab
- a subagent's row opening it in the same tab: back and forward, its bar, its header and `open_thread` returning to the thread's own view, saving and restoring it, and the thread's end closing the tab
- the bar stepping through a thread's subagents, with no steps for a single one
- restoring saved tabs: the other host's come back, an unknown host's are dropped, the active index maps over them

Dev-dependencies: `futures`, `gpui` (`test-support`), [`host`](host.md), [`identity`](identity.md), [`settings`](settings.md) (`test-support`), `tempfile`.

## Not yet

- Diff and terminal tabs.

## Dependencies

- `gpui`, `tracing`
- [`client`](client.md), [`protocol`](protocol.md), [`settings`](settings.md), [`theme`](theme.md), [`thread_view`](thread_view.md), [`ui`](ui.md)
