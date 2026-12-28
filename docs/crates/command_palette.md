# command_palette

One search over chats, projects and the registered [`keymap`](keymap.md) commands. Any query can also be asked: it becomes a new thread's draft, never sent by itself.

## Map

- `src/lib.rs`: `init` (the list's keys) and `CommandPalette`, the element [`app_shell`](app_shell.md) renders. It's controlled like `ui::Modal`: set `open` to `false` in `on_dismiss`.
- `src/view.rs`: `PaletteView`, kept between openings: query, selection, rows; `confirm` runs an entry.
- `src/entries.rs`: what's listed. `sections` gathers and orders `Section`s of `Entry`s, each with a `Target` (what it does) and a `Mark` (its icon).
- `src/matching.rs`: `score`, the text matching.

## How it works

1. On opening, `PaletteView::set_open` clears the query and takes `by_recency`, every host's threads with the latest first, and `recent_files`.
2. `sections` runs again on every render, selection by key, and confirm. Without a query it lists `recent` chats, the recent files (`file_entry`) and the commands. With one it calls `commands`, `chats` and `projects`, puts the section with the best match first (commands on a tie), and adds the "ask" entry last. A query starting with `>` searches only commands.
3. Each source gives its texts to `score` as `Field`s; lower is better. Every word of the query has to match some field. A field's `cost` ranks it below more telling ones, and only `fuzzy` fields match with letters left out. `ranked` sorts and cuts.
4. `confirm` picks the entry by its index across all sections. A command is dispatched from the focused input; anything else calls `Workspace::open_thread`, `open_file`, `new_thread` or `new_thread_with_text`.

## Changing things

- **A new source**: a `Target` variant; a function in `entries.rs` returning its best score and entries, like `projects`; its place in `sections`; its arms in `PaletteView::confirm` and in the key hints in `render`. A new kind of icon is a `Mark` variant.
- **A command**: nothing here. Register it with `keymap::register`, and give it `.keywords(...)` for words people would look for that its label and description lack. A new group gets its icon in `command_entry`.
- **Ranking**: the costs in `entries.rs` and the steps in `word_score`.

## Gotchas

- Commands dispatch from inside the palette, so it has to be rendered inside the views that handle them. Ones without a handler on the focus path, or with `.in_palette(false)`, aren't listed. That leaves out commands only a thread's view handles.
- Threads keep the order they had on opening, or working ones would move rows from under the selection.
- Recent chats leave out the thread on screen, archived and hidden ones; a search finds them all.
- Recent files are kept by [`app_shell`](app_shell.md)'s `RightSidebar`, in `workbench.recent_files` of `device.json`. Those whose project, worktree or device is gone aren't listed; a deleted file still is. A search doesn't look through them.
- `init` has to run after `ui::init`: opening in a new tab is bound as deep as the text input's own binding of the same keys, and the later one wins.

## Tests

`cargo test -p command_palette`: `src/tests.rs` runs the palette in a window with a real host.
