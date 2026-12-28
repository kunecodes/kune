# sidebar

Every host's threads in one list: pinned, the user's own sections, new threads' drafts, then the rest by status, by project or ungrouped, then hidden ones, and last the done (archived) ones. The threads a thread's agent started go under it. Opening goes through [`Workspace`](workspace.md), everything else through the `Client` of the row's host.
## Map

- `src/lib.rs`: `init` (the list's keys).
- `src/model.rs`: which rows show, and what a move does. Pure data: `Model` (hosts, threads, pins, sections, drafts), `View` (what's open, expanded, selected), `Row`, `Group`, `Place`, `Signal`, `Family`, `Fold`; `Model::rows`, `families`, `move_thread`, `move_project`.
- `src/list.rs`: `ListState`. `sync` animates rows coming and going; `thread_target` and `project_target` find where a drag would drop.
- `src/row.rs`: `RowView`, a row as plain data, and how each kind is drawn; `DragPreview`.
- `src/sidebar.rs`: `Sidebar`, which turns hosts and settings into rows: keys, clicks, renaming, dragging, the dialogs, and `render`.
- `src/sidebar/menus.rs`: every context menu. `src/sidebar/tests.rs`: tests in a window.
- `src/sidebar/cleanup.rs`: archiving: `mark_done`, the automatic `clean_up`, and the toast that undoes either.
- `src/thread_card.rs`: the hover card.

## How it works

**From stores to rows.** Each render, `Sidebar::list`:

1. calls `entries`, which builds a `Model`: `saved_model` reads every host's `HostStore`, the `sidebar_*` settings and the `Drafts`; `model` adds a section that's still being named. If a drag has a drop target, it's applied to this copy;
2. calls `Model::rows` with a `View`, for a flat list of `Item`s. Each names its `Row` and the `Place` it sits in;
3. turns each item into a `RowView` with `row_view`, which looks up names, icons and times;
4. passes them to `ListState::sync`, which returns the slots to draw, and draws each with `slot` and `row` (`group_row`, `host_row`, `project_row`, `thread_row`, `draft_row`).

It re-renders when a host's store or status, the drafts, the project icons, the synced settings, the threads being titled or the active tab change, and on a timer for relative times and threads hidden for a while.

**Threads under a thread.** `Model::families` puts each thread with a `parent` under it (`lead_of`), and everything that lists threads lists these families: they're grouped, sorted and counted as one, by whichever of them is most pressing or latest. One stands by itself once it's pinned, in a section, hidden or done on its own. `Family::fold` says whether they show: while one of them `stands_out` (it works, waits, is unread, open or has a draft), or as the user set it with the row's chevron (`set_fold`). That holds until they start or stop working (`on_threads_changed`), so they always fold once they're done. Folded, the row shows their count, latest time and most pressing `Signal`. Their rows have `Item::lead` set and the same `Place` as the thread they're under.

**Opening.** A click on a thread goes through `click` and `press`, enter through `confirm`. Both end in `open_thread`, which unhides the thread and calls `Workspace::open_thread`. Ctrl-click (cmd on macOS) and middle-click open a new tab. Clicks keep focus in the sidebar so its keys work, except on a draft; enter also focuses the composer.

**Selection** follows `WorkspaceEvent::ActiveTabChanged`; only the keys select group, host, project and "Show more" rows. `selected_project` decides where a new thread goes.

**Titles.** A thread in `Titling` ([`thread_view`](thread_view.md)) shimmers, and its new title wipes over the old one (`ui`'s `Wipe`, in `thread_row`). A name the user gives shows at once: `finish_rename` calls `Titling::stop`.

**Saving a change.** `apply` takes a change to the `Model`, compares before and after, and saves the difference: pins through `Client::pin_thread`, the order and sections through `update_settings`. Pinning and moving to a section, from a menu or a button, go through `move_thread`. `pending_pins` holds what was asked until the host's store agrees, so rows don't jump back.

**A drag.**

1. `draggable` starts it: `start_drag` records a `Drag` and gives the rows for the `DragPreview`.
2. `drag_to` and `retarget` ask `ListState` for a `DropTarget`. Near an edge, `scroll_at_edges` scrolls.
3. `entries` applies the target to its own copy of the model, so the list already shows the result. Nothing is saved yet.
4. `drop_dragged` calls `apply`, and `Settle` animates the row into place. A press that barely moved counts as a click.

Threads drop into the pins, a section or back home (`Target`), with the ones under them (`Entry::moves_with`); one from under another leaves it for a pin or section, and home is back under it. Projects reorder within their host.

**Menus.** `row_menu` picks by row: `thread_menu` (with `sections_menu` and `hide_menu`; "Continue in a new thread" is `Workspace::continue_thread`), `draft_menu`, `project_menu`, `host_menu`, `section_menu`, else `view_menu`, which the empty space has too; its "New thread" goes to `selected_project`, its "Add project…" to this device. `quick_actions` are the buttons on a hovered thread.

**Archiving.** "Mark as done" archives the thread (`mark_done`) and the ones under it that aren't working; `reopen` brings them all back. With `auto_cleanup` on, every tick runs `clean_up`, which archives the threads nothing has happened in for `cleanup_days`. `Model::is_kept` says which stay whatever their age; the one on screen does too, and a thread and the ones under it only go together. Once the host has answered, both show a toast with Undo. An archived thread goes to the Done group, closed until the user opens it, and the [command palette](command_palette.md) still finds it. Opening one only shows it; `reopen`, or a message sent to it (in [`host`](host.md)), brings it back.

**Adding and removing projects.** The work is [`settings_ui`](settings_ui.md)'s, shared with its Projects page. `add_project_on` opens its `FolderBrowser`; `close_folder_browser` is for the shell, before it opens its own. `remove_dialog` confirms a removal, with `removal_note` and `remove_project`.

## Changing things

- **A menu item**: the row's function in `menus.rs`, with the handler wrapped in `act`. Disable it while `offline` if it needs the host. For a change on the host, add a method beside `mute` that calls the `Client` and `warn_on_error`; a new command also needs [`protocol`](protocol.md), [`client`](client.md) and [`host`](host.md).
- **A view option**: a field on `SyncedSettings` (`crates/settings/src/synced.rs`) and an entry in `SHOW` or `ACTIONS` in `menus.rs`; then read it in `thread_view` or `quick_actions`.
- **Something new on a thread's row**: a field on `row.rs`'s `ThreadView`, set in `thread_view` and `draft_view`, drawn in `thread_content`. If it affects grouping or order, it belongs on `ThreadInfo`, set in `saved_model`, and `Family` has to say what it means for several.
- **A group**: a `Group` variant, its rows in `Model::rows`, its title in `row_view`, and `View::is_open` if it starts closed. If threads can be dropped in it: a `Target` variant, `move_thread`, and `thread_target`, which treats other groups as home.
- **A row kind**: a `Row` variant pushed in `Model::rows`; a `RowView` variant with its height and its arm in `still`; its arms in `row_view` and `row`; then `host_of`, `project_at`, `press`, `parent`, `collapse`, `expand` and `row_menu`.
- **A status or its rank**: `Signal` (its order decides what a closed group shows), `ThreadInfo::signal` and `ThreadInfo::group`, and `signal_mark` in `row.rs`.

## Gotchas

- A thread shows in one place: done beats hidden beats pinned beats section. Done ones keep their pin and section for when they're reopened, and show no signal. Busy, unread, open or drafted ones show even past a group's limit (`Rows::threads`).
- Pins live on the host. Their order, the projects' order and the sections are synced settings, which may name threads of hosts that aren't here: keep those.
- A failed thread under another doesn't show on that one's row: its agent was told, and it would stay red for good.
- A row's identity is its `Key`, the place and the row together. A thread changing groups leaves one slot and enters another.
- `RowView::height` has to be exact: drop targets and animations are worked out without measuring.
- An unread thread keeps its place while it's open (`lingering`), or it would move from under the click.
- A new section (`NewSection`) is saved only once it has a name.
- The sidebar is a cached view, so anything new it shows needs an observer in `Sidebar::new` or `sync_hosts`.
- A row's buttons must sit inside `controls`, or the row takes the press as its own.
- `clean_up` only touches this device's threads: drafts and sections are kept per device, so another device's can't be known here.
- Reading or unpinning a thread leaves its `updated_at` alone. `kept_threads` in the device settings notes when `clean_up` last saw a reason to keep each one, and its days count from then, or an old reply would go right after it's read.
- `clean_up` waits for a setting to last a whole tick, so going through the options archives nothing.
- A working thread has no "Mark as done" button, since archiving stops its agent; the menu still offers it.
- An offline host's rows stay readable, but what needs the host is disabled. `online` is always true for this device.
- "Copy session ID" is the harness's own ID (for `claude --resume`), not Kune's.
- Failures are only logged, except in the folder browser.

## Tests

`cargo test -p sidebar`. Grouping and moves are tested in `model.rs`, drop targets in `list.rs`, without a window. `src/sidebar/tests.rs` drives a real sidebar and an in-process host with mouse and keys; a row's debug selector is its `Row` in debug format.
