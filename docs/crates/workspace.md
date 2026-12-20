# workspace

Browser-style tabs. Each shows a `Location` and has its own back / forward history. `Workspace` renders the active tab in the center; `TabBar` draws the strip in the top bar.

## Map

- `src/workspace.rs`: `Workspace` (a global: `Workspace::init`, then `Workspace::global`), `Location`, `Tab`, `ClosedTab`, `WorkspaceEvent`; opening, history, closing, restoring and saving.
- `src/tab_bar.rs`: `TabBar`. `tab_infos` turns tabs into plain `TabInfo`s, `TabBarState` holds what's animated, dragged and scrolled, `tab_element` is one tab with its menu, `tab_list` the menu for when they don't fit.
- `tests/hosts.rs`: the tests.

A tab's content is always a `ThreadView` from [`thread_view`](thread_view.md), which also owns the `Drafts` store. The actions and shortcuts are in [`app_shell`](app_shell.md).

## How it works

**Locations.** `Location` is `Thread`, `Draft` (a project and a `DraftId`) or `Subagent` (a thread and the call that started it), each naming its host. It's never stored on a tab: `location_of` reads it from the view's `target()`, so a view that changes what it shows takes its tab along.

**Opening.** Everything that opens a thread calls `open_thread`:

- the sidebar, through `Sidebar::open_thread`, which first unhides a hidden thread;
- the palette, in `PaletteView::confirm`;
- a notification and an archived thread in the settings, both in `AppShell`;
- the header and bar of a subagent's view, and the first row of a thread that continues another, through `ThreadViewEvent::OpenThread` and `on_view_event`.

It activates the tab already showing the thread, or one showing a subagent of it (which goes back to the thread), else uses the active tab, or a new one with `new_tab`. `open_subagent` (from `ThreadViewEvent::OpenSubagent`) and `open_draft` work alike. Links in messages go to the browser (in [`markdown`](markdown.md)); no URL opens a thread.

Underneath, `open_tab` adds a tab and `navigate` changes the active one: it pushes the old location to `back`, clears `forward` and calls `show`, which swaps the view. `create_view` is the only place views are made and subscribed to.

**A draft becomes a thread.**

1. `new_thread` shows a blank draft, in the active tab if that's a draft, else in any blank one, else in a new tab. `new_thread_with_text` also fills it in. No thread exists on the host yet.
2. The first message makes `ThreadView::try_send` create the thread, then `become_thread` turns the same view into it and emits `ThreadViewEvent::Created`.
3. `on_view_event` calls `changed`, which saves the tabs and, for the active tab, emits `WorkspaceEvent::ActiveTabChanged`, on which the sidebar selects the new row.

`ThreadViewEvent::Moved` (the project picker moved the draft) takes the same path.

**Continuing a thread.** `continue_thread` opens a draft in a new tab and calls `ThreadView::continue_from` on it. It comes from `ThreadViewEvent::Continue` with a turn, or from the sidebar's menu without one, which then loads the thread and takes the last turn that's over.

**History.** `go_back` and `go_forward` call `travel`, which skips locations that no longer exist. A tab keeps two views besides the one shown: `draft`, which may still be sending, and `thread` while it shows one of its subagents, so that going back finds what was typed and queued.

**Closing and reopening.** The user's closes go through `close_tabs`, which records each tab with `remember_closed` and calls `remove_tabs`. `reopen_tab` makes a new view at the old place with the old history. The draft text comes back from `Drafts`; the queue is gone, and so is the list of closed tabs after a restart. `close_missing` (a thread or project is gone) and `sync_hosts` (a host is gone) call `remove_tabs` directly, so those tabs can't be reopened.

**Launch.** `restore` runs once this device's `HostStore` has its first snapshot. It turns the `SavedTab`s in `device.json` into locations, skips what's gone, and puts tabs opened meanwhile after them. `save` runs on every `changed`.

**Tab bar.** Each frame `TabBarState::sync` compares the tabs with the last frame's and returns slots, with closing tabs as `Ghost`s. A drag sets `drag`, `retarget` works out where it would drop, and the drop calls `Workspace::move_tab`. `laid_out` scrolls the active tab into view after layout.

## Changing things

- **A new tab kind**:
  1. a `Location` variant, and its arms in `host`, `location_of`, `create_view`, `exists` and `project_of`;
  2. a `SavedTab` variant in `crates/settings/src/device.rs`, with its arms in `save` and `restore`. Older versions read it as `SavedTab::Unknown` and skip it;
  3. its title and icon in `tab_infos` and `TabIcon`;
  4. `active_row` and `active_project` in `crates/sidebar/src/sidebar.rs`, so the sidebar knows what to select.

  If it isn't a `ThreadView`, `Tab::view` has to become an enum first. Outside this crate, the file tree's `add_to_chat` and `AppShell::cycle_access` use it.
- **A new way to open a thread**: call `open_thread`, then `focus_active` if the user should type next.
- **Something a thread's view asks of the workspace**: a `ThreadViewEvent` variant and its arm in `on_view_event`.
- **A tab menu item**: `tab_element`.

## Gotchas

- An open tab is a live subscription to its thread. Anything that drops a view must `release` it. `ClosedTab` holds no view: it would stay subscribed and keep sending its queue.
- There's always a tab while a project exists: `ensure_tab` opens a draft after the last one closes, and `can_close` refuses a lone draft.
- A draft has an ID because a project can have many. A written one that "New thread" leaves stays in the sidebar.
- `view_for` takes a draft's view from the tab that kept it before making another, so there's one of each.
- `close_missing` checks only the tabs of the host that changed, and `exists` says yes for a host without a snapshot: another host's snapshot says nothing about these tabs.
- Nothing is saved until `restored` is set, so a slow or failed start doesn't wipe the saved tabs.
- `activate` moves focus into the tab only if it was in the workspace already, so the sidebar keeps its keys. Closing the focused tab must focus something, or actions dispatch above `AppShell`.
- `active_thread` is `None` while a tab shows a subagent; use `active_location` if its thread should count.
- Tabs must not `.occlude()` (the strip does): it would keep the wheel from scrolling. Some space after the tabs always stays free to drag the window by.

## Tests

`cargo test -p workspace`: `tests/hosts.rs` runs a window against two real hosts with a `FakeHarness`. It covers drafts, subagents, history, reopening, restoring, hosts that go away, and a strip too narrow for its tabs.
